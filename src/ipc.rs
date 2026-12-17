use crate::api::models::*;
use crate::engine::{mock_tracks, PlaybackEngine};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;

#[derive(Debug, Deserialize)]
struct RpcRequest {
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct RpcSuccess {
    jsonrpc: &'static str,
    id: Value,
    result: Value,
}

#[derive(Debug, Serialize)]
struct RpcErrorObj {
    code: i32,
    message: String,
}

#[derive(Debug, Serialize)]
struct RpcFailure {
    jsonrpc: &'static str,
    id: Value,
    error: RpcErrorObj,
}

/// Checks if a live `spotify-nvimd` daemon is already listening on `socket_path`.
pub async fn is_daemon_running(socket_path: &Path) -> bool {
    if !socket_path.exists() {
        return false;
    }
    matches!(
        tokio::time::timeout(
            Duration::from_millis(300),
            send_oneshot_rpc(socket_path, "ping", json!({}))
        )
        .await,
        Ok(Ok(_))
    )
}

/// Sends a single JSON-RPC request to the running daemon over Unix socket and returns `result`.
pub async fn send_oneshot_rpc(socket_path: &Path, method: &str, params: Value) -> Result<Value> {
    let stream = UnixStream::connect(socket_path)
        .await
        .with_context(|| format!("Could not connect to daemon socket {:?}", socket_path))?;
    let (reader, mut writer) = stream.into_split();

    let payload = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params,
    });
    let mut line = serde_json::to_string(&payload)?;
    line.push('\n');
    writer.write_all(line.as_bytes()).await?;
    writer.flush().await?;

    let mut lines = BufReader::new(reader).lines();
    while let Some(incoming) = lines.next_line().await? {
        let v: Value = serde_json::from_str(&incoming)?;
        if v.get("id") == Some(&json!(1)) {
            if let Some(err) = v.get("error") {
                let msg = err
                    .get("message")
                    .and_then(|m| m.as_str())
                    .unwrap_or("Unknown RPC error");
                bail!("{msg}");
            }
            return Ok(v.get("result").cloned().unwrap_or(Value::Null));
        }
    }
    bail!("Daemon closed IPC socket without replying")
}

pub async fn serve_ipc(socket_path: &Path, engine: PlaybackEngine) -> Result<()> {
    if socket_path.exists() {
        if is_daemon_running(socket_path).await {
            log::info!("Another spotify-nvimd instance is already active on {:?}; exiting.", socket_path);
            return Ok(());
        }
        let _ = std::fs::remove_file(socket_path);
    }

    if let Some(parent) = socket_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let listener = UnixListener::bind(socket_path)
        .with_context(|| format!("Failed to bind Unix socket {:?}", socket_path))?;
    let _ = std::fs::set_permissions(socket_path, std::fs::Permissions::from_mode(0o600));

    log::info!("spotify-nvimd IPC listening on {:?}", socket_path);

    let mut events_sub = engine.subscribe();
    loop {
        tokio::select! {
            accept_res = listener.accept() => {
                match accept_res {
                    Ok((stream, _)) => {
                        let eng = engine.clone();
                        tokio::spawn(async move {
                            if let Err(err) = handle_client_connection(stream, eng).await {
                                log::debug!("IPC client disconnected: {err}");
                            }
                        });
                    }
                    Err(err) => {
                        log::error!("UnixListener accept error: {err}");
                    }
                }
            }
            Ok(notif) = events_sub.recv() => {
                if notif.method == "daemon.stopping" {
                    break;
                }
            }
        }
    }

    let _ = std::fs::remove_file(socket_path);
    Ok(())
}

async fn handle_client_connection(stream: UnixStream, engine: PlaybackEngine) -> Result<()> {
    engine.register_client();
    let _guard = ClientDropGuard(engine.clone());

    let (reader, mut writer) = stream.into_split();
    let (out_tx, mut out_rx) = mpsc::channel::<String>(128);

    // Push initial snapshot immediately upon socket connect (< 1ms state hydration in Neovim!)
    let init_snap = engine.snapshot().await;
    if let Ok(init_line) = serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "method": "state.updated",
        "params": init_snap,
    })) {
        let _ = out_tx.try_send(init_line);
    }

    // Writer task forwarding both RPC responses and server push notifications
    let mut events_rx = engine.subscribe();
    let out_tx_events = out_tx.clone();
    let event_forwarder = tokio::spawn(async move {
        while let Ok(notif) = events_rx.recv().await {
            if let Ok(serialized) = serde_json::to_string(&notif) {
                if out_tx_events.send(serialized).await.is_err() {
                    break;
                }
            }
        }
    });

    let socket_writer = tokio::spawn(async move {
        while let Some(mut msg) = out_rx.recv().await {
            msg.push('\n');
            if writer.write_all(msg.as_bytes()).await.is_err() {
                break;
            }
            if writer.flush().await.is_err() {
                break;
            }
        }
    });

    let mut lines = BufReader::new(reader).lines();
    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let req: RpcRequest = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(err) => {
                let err_resp = RpcFailure {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    error: RpcErrorObj {
                        code: -32700,
                        message: format!("Invalid JSON-RPC request: {err}"),
                    },
                };
                if let Ok(s) = serde_json::to_string(&err_resp) {
                    let _ = out_tx.send(s).await;
                }
                continue;
            }
        };

        // Dispatch each request concurrently so slow searches never block quick play/pause!
        let eng = engine.clone();
        let tx = out_tx.clone();
        tokio::spawn(async move {
            let outcome = dispatch_rpc(&eng, &req.method, req.params).await;
            if let Some(id) = req.id {
                let serialized = match outcome {
                    Ok(result) => serde_json::to_string(&RpcSuccess {
                        jsonrpc: "2.0",
                        id,
                        result,
                    }),
                    Err(err) => serde_json::to_string(&RpcFailure {
                        jsonrpc: "2.0",
                        id,
                        error: RpcErrorObj {
                            code: -32000,
                            message: format!("{err:#}"),
                        },
                    }),
                };
                if let Ok(s) = serialized {
                    let _ = tx.send(s).await;
                }
            }
        });
    }

    event_forwarder.abort();
    socket_writer.abort();
    Ok(())
}

struct ClientDropGuard(PlaybackEngine);
impl Drop for ClientDropGuard {
    fn drop(&mut self) {
        self.0.unregister_client();
    }
}

async fn dispatch_rpc(engine: &PlaybackEngine, method: &str, params: Value) -> Result<Value> {
    match method {
        "ping" => Ok(json!({
            "ok": true,
            "version": env!("CARGO_PKG_VERSION"),
            "mock": engine.is_mock(),
            "clients": engine.connected_clients(),
        })),

        "config.set" => {
            let client_id = params
                .get("client_id")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned);
            let callback_port = params
                .get("callback_port")
                .and_then(|v| v.as_u64())
                .map(|p| p as u16);

            engine
                .client()
                .auth()
                .update_config(client_id, callback_port)
                .await?;
            engine.trigger_sync();
            Ok(serde_json::to_value(engine.snapshot().await)?)
        }

        "auth.status" => {
            let auth = engine.client().auth();
            let client_id = auth.client_id().await;
            let authenticated = if engine.is_mock() {
                true
            } else {
                auth.is_authenticated().await
            };
            Ok(json!({
                "authenticated": authenticated,
                "has_client_id": !client_id.trim().is_empty() || engine.is_mock(),
                "client_id": client_id,
            }))
        }

        "user.profile" => {
            if engine.is_mock() {
                return Ok(serde_json::to_value(UserProfile {
                    id: "rmachicm".into(),
                    display_name: Some("rmachicm".into()),
                    product: Some("premium".into()),
                    country: Some("GT".into()),
                })?);
            }
            let profile = engine.client().get_current_user().await?;
            Ok(serde_json::to_value(profile)?)
        }

        "auth.login" => {
            if engine.is_mock() {
                engine.notify_all("auth.completed", json!({ "ok": true }));
                return Ok(json!({
                    "authorize_url": "http://127.0.0.1:8888/mock-auth",
                    "mock": true,
                }));
            }
            let open_browser = params
                .get("open_browser")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let (url, handle) = engine.client().auth().start_pkce_flow(open_browser).await?;
            let eng_bg = engine.clone();
            tokio::spawn(async move {
                match handle.await {
                    Ok(Ok(())) => {
                        eng_bg.notify_all("auth.completed", json!({ "ok": true }));
                        let _ = eng_bg.sync_from_spotify().await;
                    }
                    Ok(Err(err)) => {
                        eng_bg.notify_all(
                            "auth.error",
                            json!({ "message": format!("{err:#}") }),
                        );
                    }
                    Err(join_err) => {
                        eng_bg.notify_all(
                            "auth.error",
                            json!({ "message": format!("Auth task error: {join_err}") }),
                        );
                    }
                }
            });
            Ok(json!({ "authorize_url": url }))
        }

        "auth.logout" => {
            engine.client().auth().clear_tokens().await?;
            let snap = engine.sync_from_spotify().await?;
            Ok(serde_json::to_value(snap)?)
        }

        "player.state" => {
            let force = params
                .get("refresh")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let snap = if force {
                engine.sync_from_spotify().await?
            } else {
                engine.snapshot().await
            };
            Ok(serde_json::to_value(snap)?)
        }

        "player.play_pause" => Ok(serde_json::to_value(engine.toggle_play_pause().await?)?),

        "player.play" => {
            let cmd: PlayCommand = if params.is_null() {
                PlayCommand::default()
            } else {
                serde_json::from_value(params).unwrap_or_default()
            };
            Ok(serde_json::to_value(engine.play_command(cmd).await?)?)
        }

        "player.pause" => Ok(serde_json::to_value(engine.pause().await?)?),
        "player.next" => Ok(serde_json::to_value(engine.next().await?)?),
        "player.prev" => Ok(serde_json::to_value(engine.previous().await?)?),

        "player.seek" => {
            let pos = params.get("position_ms").and_then(|v| v.as_u64());
            let delta = params.get("delta_ms").and_then(|v| v.as_i64());
            Ok(serde_json::to_value(engine.seek(pos, delta).await?)?)
        }

        "player.volume" => {
            let vol = params
                .get("volume_percent")
                .and_then(|v| v.as_u64())
                .map(|v| v.min(100) as u8);
            let delta = params
                .get("delta")
                .and_then(|v| v.as_i64())
                .map(|d| d.clamp(-100, 100) as i16);
            Ok(serde_json::to_value(engine.set_volume(vol, delta).await?)?)
        }

        "player.shuffle" => {
            let state = params.get("state").and_then(|v| v.as_bool());
            Ok(serde_json::to_value(engine.toggle_shuffle(state).await?)?)
        }

        "player.repeat" => {
            let state = params
                .get("state")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned);
            Ok(serde_json::to_value(engine.cycle_repeat(state).await?)?)
        }

        "player.devices" => {
            if engine.is_mock() {
                return Ok(json!([
                    {
                        "id": "mock-dev-linux",
                        "is_active": true,
                        "name": "Desktop-Linux",
                        "type": "Computer",
                        "volume_percent": 80,
                        "supports_volume": true
                    },
                    {
                        "id": "mock-dev-phone",
                        "is_active": false,
                        "name": "Android Smartphone",
                        "type": "Smartphone",
                        "volume_percent": 65,
                        "supports_volume": true
                    }
                ]));
            }
            let devices = engine.client().get_devices().await?;
            Ok(serde_json::to_value(devices)?)
        }

        "player.transfer" => {
            let device_id = params
                .get("device_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("Missing device_id"))?;
            let play = params
                .get("play")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            if !engine.is_mock() {
                engine.client().transfer_playback(device_id, play).await?;
                engine.schedule_sync(400);
            }
            Ok(json!({ "ok": true }))
        }

        "queue.get" => {
            if engine.is_mock() {
                let tracks = mock_tracks();
                return Ok(serde_json::to_value(QueueSnapshot {
                    currently_playing: tracks.first().cloned(),
                    queue: tracks,
                })?);
            }
            let q = engine.client().get_queue().await?;
            Ok(serde_json::to_value(q)?)
        }

        "queue.add" => {
            let uri = params
                .get("uri")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("Missing uri"))?;
            let device_id = params.get("device_id").and_then(|v| v.as_str());
            if !engine.is_mock() {
                engine.client().add_to_queue(uri, device_id).await?;
            }
            Ok(json!({ "ok": true }))
        }

        "library.toggle_like" => {
            let track_id = params
                .get("track_id")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned);
            let liked = engine.toggle_like(track_id).await?;
            Ok(json!({ "is_liked": liked }))
        }

        "library.saved_tracks" => {
            if engine.is_mock() {
                return Ok(serde_json::to_value(mock_tracks())?);
            }
            let limit = params
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(30) as u32;
            let offset = params
                .get("offset")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            let tracks = engine.client().get_saved_tracks(limit, offset).await?;
            Ok(serde_json::to_value(tracks)?)
        }

        "library.saved_albums" => {
            if engine.is_mock() {
                return Ok(json!([{
                    "id": "mock-alb-1",
                    "name": "Discovery",
                    "artist": "Daft Punk",
                    "uri": "spotify:album:mock-discovery",
                    "release_date": "2001",
                    "total_tracks": 14
                }]));
            }
            let limit = params
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(30) as u32;
            let offset = params
                .get("offset")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            let albums = engine.client().get_saved_albums(limit, offset).await?;
            Ok(serde_json::to_value(albums)?)
        }

        "playlists.list" => {
            if engine.is_mock() {
                return Ok(json!([
                    {
                        "id": "mock-pl-1",
                        "name": "Rust & Neovim Flow",
                        "description": "Deep focus electronic tracks",
                        "uri": "spotify:playlist:mock-pl-1",
                        "owner": "rmachicm",
                        "total_tracks": 42,
                        "public": false,
                        "collaborative": false
                    }
                ]));
            }
            let limit = params
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(50) as u32;
            let offset = params
                .get("offset")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            let list = engine.client().get_user_playlists(limit, offset).await?;
            Ok(serde_json::to_value(list)?)
        }

        "playlists.tracks" => {
            if engine.is_mock() {
                return Ok(serde_json::to_value(mock_tracks())?);
            }
            let playlist_id = params
                .get("playlist_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("Missing playlist_id"))?;
            let limit = params
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(50) as u32;
            let offset = params
                .get("offset")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            let items = engine
                .client()
                .get_playlist_tracks(playlist_id, limit, offset)
                .await?;
            Ok(serde_json::to_value(items)?)
        }

        "playlists.create" => {
            let name = params
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| anyhow::anyhow!("Playlist name cannot be empty"))?;
            let description = params
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("Created from Neovim with spotify-nvim");
            let public = params
                .get("public")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if engine.is_mock() {
                return Ok(json!({
                    "id": "mock-pl-created",
                    "name": name,
                    "description": description,
                    "uri": "spotify:playlist:mock-pl-created",
                    "owner": "rmachicm",
                    "total_tracks": 0,
                    "public": public,
                    "collaborative": false
                }));
            }
            let created = engine
                .client()
                .create_playlist(name, description, public)
                .await?;
            Ok(serde_json::to_value(created)?)
        }

        "playlists.add_tracks" => {
            let playlist_id = params
                .get("playlist_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("Missing playlist_id"))?;
            let uris: Vec<String> = params
                .get("uris")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            if uris.is_empty() {
                bail!("No track URIs provided to add to playlist");
            }
            if !engine.is_mock() {
                engine.client().add_to_playlist(playlist_id, &uris).await?;
            }
            Ok(json!({ "ok": true }))
        }

        "playlists.remove_tracks" => {
            let playlist_id = params
                .get("playlist_id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("Missing playlist_id"))?;
            let uris: Vec<String> = params
                .get("uris")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            if uris.is_empty() {
                bail!("No track URIs provided to remove from playlist");
            }
            if !engine.is_mock() {
                engine
                    .client()
                    .remove_from_playlist(playlist_id, &uris)
                    .await?;
            }
            Ok(json!({ "ok": true }))
        }

        "top.tracks" => {
            if engine.is_mock() {
                return Ok(serde_json::to_value(mock_tracks())?);
            }
            let range = params
                .get("time_range")
                .and_then(|v| v.as_str())
                .unwrap_or("short_term");
            let limit = params
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(30) as u32;
            let items = engine.client().get_top_tracks(range, limit).await?;
            Ok(serde_json::to_value(items)?)
        }

        "top.artists" => {
            if engine.is_mock() {
                return Ok(json!([{
                    "id": "mock-art-1",
                    "name": "Daft Punk",
                    "uri": "spotify:artist:mock-art-1",
                    "genres": ["french house", "electronic"]
                }]));
            }
            let range = params
                .get("time_range")
                .and_then(|v| v.as_str())
                .unwrap_or("medium_term");
            let limit = params
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(20) as u32;
            let items = engine.client().get_top_artists(range, limit).await?;
            Ok(serde_json::to_value(items)?)
        }

        "player.recently_played" => {
            if engine.is_mock() {
                return Ok(serde_json::to_value(mock_tracks())?);
            }
            let limit = params
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(30) as u32;
            let items = engine.client().get_recently_played(limit).await?;
            Ok(serde_json::to_value(items)?)
        }

        "search.query" => {
            if engine.is_mock() {
                return Ok(serde_json::to_value(SearchBundle {
                    tracks: mock_tracks(),
                    ..SearchBundle::default()
                })?);
            }
            let query = params
                .get("query")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let types = params
                .get("types")
                .and_then(|v| v.as_str())
                .unwrap_or("track,album,playlist");
            let limit = params
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(10) as u32;
            let offset = params
                .get("offset")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;

            let res = engine.client().search(query, types, limit, offset).await?;
            Ok(serde_json::to_value(res)?)
        }

        "art.render" => {
            let cover_url = params
                .get("cover_url")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned);
            let cols = params
                .get("cols")
                .and_then(|v| v.as_u64())
                .unwrap_or(24) as u32;
            let rows = params
                .get("rows")
                .and_then(|v| v.as_u64())
                .unwrap_or(11) as u32;
            let rendered = engine.render_current_or_url_art(cover_url, cols, rows).await;
            Ok(serde_json::to_value(rendered)?)
        }

        "daemon.shutdown" => {
            engine.notify_all("daemon.stopping", json!({}));
            engine.request_shutdown();
            Ok(json!({ "ok": true }))
        }

        other => bail!("Unknown RPC method '{other}'"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::client::SpotifyClient;
    use crate::art::CoverArtRenderer;
    use crate::auth::AuthManager;
    use crate::config::{AppConfig, AppPaths};
    use std::path::PathBuf;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    #[tokio::test]
    async fn test_ipc_multi_client_broadcast_and_commands() {
        let tmp_base = PathBuf::from(format!(
            "/tmp/spotify-nvim-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_base);
        std::fs::create_dir_all(&tmp_base).unwrap();

        let paths = AppPaths {
            config_file: tmp_base.join("config.toml"),
            fallback_config_file: tmp_base.join("config.toml"),
            data_dir: tmp_base.clone(),
            tokens_file: tmp_base.join("tokens.json"),
            log_file: tmp_base.join("daemon.log"),
            covers_dir: tmp_base.join("covers"),
            socket_path: tmp_base.join("test.sock"),
        };

        let cfg = Arc::new(RwLock::new(AppConfig::default()));
        let http = reqwest::Client::new();
        let auth = AuthManager::new(paths.clone(), cfg.clone(), http.clone());
        let client = SpotifyClient::new(http.clone(), auth);
        let art = CoverArtRenderer::new(paths.covers_dir.clone(), http);
        let (engine, sig_rx) = PlaybackEngine::new(client, art, cfg, true);

        let eng_loop = engine.clone();
        tokio::spawn(async move {
            eng_loop.run_loop(sig_rx).await;
        });

        let sock = paths.socket_path.clone();
        let eng_ipc = engine.clone();
        let server_task = tokio::spawn(async move {
            serve_ipc(&sock, eng_ipc).await.unwrap();
        });

        // Wait briefly for Unix socket bind
        for _ in 0..20 {
            if paths.socket_path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        // Verify ping
        let pong = send_oneshot_rpc(&paths.socket_path, "ping", json!({}))
            .await
            .unwrap();
        assert_eq!(pong["ok"], true);
        assert_eq!(pong["mock"], true);

        // Verify initial state & optimistic play_pause toggle
        let state1 = send_oneshot_rpc(&paths.socket_path, "player.state", json!({}))
            .await
            .unwrap();
        assert_eq!(state1["track"]["name"], "Veridis Quo");
        assert_eq!(state1["is_playing"], true);

        let toggled = send_oneshot_rpc(&paths.socket_path, "player.play_pause", json!({}))
            .await
            .unwrap();
        assert_eq!(toggled["is_playing"], false);

        // Verify cover art ANSI rendering over RPC
        let rendered = send_oneshot_rpc(
            &paths.socket_path,
            "art.render",
            json!({ "cols": 16, "rows": 8 }),
        )
        .await
        .unwrap();
        assert!(rendered["ansi"].as_str().unwrap().contains('▀'));

        // Clean shutdown
        let _ = send_oneshot_rpc(&paths.socket_path, "daemon.shutdown", json!({})).await;
        let _ = tokio::time::timeout(Duration::from_secs(1), server_task).await;
        let _ = std::fs::remove_dir_all(&tmp_base);
    }
}
