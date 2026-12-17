mod api;
mod art;
mod auth;
mod config;
mod engine;
mod ipc;
mod logger;

use crate::api::client::SpotifyClient;
use crate::art::CoverArtRenderer;
use crate::auth::AuthManager;
use crate::config::{AppConfig, AppPaths};
use crate::engine::PlaybackEngine;
use crate::ipc::{is_daemon_running, send_oneshot_rpc, serve_ipc};
use crate::logger::SimpleLogger;
use anyhow::Result;
use clap::{Parser, Subcommand};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;

#[derive(Parser, Debug)]
#[command(
    name = "spotify-nvimd",
    version,
    about = "Ultra-efficient async Rust Spotify Web API daemon for Neovim & LazyVim"
)]
struct Cli {
    /// Override Spotify Client ID
    #[arg(long, env = "SPOTIFY_CLIENT_ID")]
    client_id: Option<String>,

    /// Run with mock playback data (for automated / headless UI verification)
    #[arg(long, env = "SPOTIFY_NVIM_MOCK", default_value_t = false)]
    mock: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Start the background Unix Domain Socket IPC daemon (default)
    Daemon,
    /// Authenticate with Spotify via OAuth 2.0 PKCE (loopback 127.0.0.1)
    Auth,
    /// Print current playback status from the running daemon
    Status {
        /// Output raw JSON
        #[arg(long)]
        json: bool,
    },
    /// Toggle Play / Pause
    PlayPause,
    /// Skip to next track
    Next,
    /// Skip to previous track
    Prev,
    /// Toggle Like (Saved Track) on the current song
    Like,
    /// Stop the running background daemon
    Stop,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let paths = AppPaths::resolve();
    paths.ensure_dirs()?;

    let cmd = cli.command.unwrap_or(Commands::Daemon);
    let is_daemon_cmd = matches!(cmd, Commands::Daemon);
    SimpleLogger::init(Some(&paths.log_file), !is_daemon_cmd);

    let mut app_cfg = AppConfig::load(&paths);
    if let Some(ref cid) = cli.client_id {
        if !cid.trim().is_empty() {
            app_cfg.client_id = cid.trim().to_string();
            let _ = app_cfg.save(&paths);
        }
    }

    match cmd {
        Commands::Daemon => {
            if is_daemon_running(&paths.socket_path).await {
                return Ok(());
            }

            let http = build_http_client()?;
            let shared_cfg = Arc::new(RwLock::new(app_cfg));
            let auth = AuthManager::new(paths.clone(), shared_cfg.clone(), http.clone());
            let client = SpotifyClient::new(http.clone(), auth);
            let art = CoverArtRenderer::new(paths.covers_dir.clone(), http);
            let (engine, sig_rx) = PlaybackEngine::new(client, art, shared_cfg, cli.mock);

            let eng_loop = engine.clone();
            tokio::spawn(async move {
                eng_loop.run_loop(sig_rx).await;
            });

            let eng_ctrlc = engine.clone();
            tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    eng_ctrlc.notify_all("daemon.stopping", json!({}));
                    eng_ctrlc.request_shutdown();
                }
            });

            serve_ipc(&paths.socket_path, engine).await?;
        }

        Commands::Auth => {
            if is_daemon_running(&paths.socket_path).await {
                if let Some(ref cid) = cli.client_id {
                    let _ = send_oneshot_rpc(
                        &paths.socket_path,
                        "config.set",
                        json!({ "client_id": cid }),
                    )
                    .await;
                }
                let res = send_oneshot_rpc(
                    &paths.socket_path,
                    "auth.login",
                    json!({ "open_browser": true }),
                )
                .await?;
                println!(
                    "Abriendo navegador para autorizar Spotify...\nSi no se abre automáticamente, visita:\n\n  {}\n",
                    res["authorize_url"].as_str().unwrap_or("")
                );
                return Ok(());
            }

            let http = build_http_client()?;
            let shared_cfg = Arc::new(RwLock::new(app_cfg));
            let auth = AuthManager::new(paths, shared_cfg, http);
            let (url, handle) = auth.start_pkce_flow(true).await?;
            println!(
                "Autoriza spotify-nvim en tu navegador:\n\n  {url}\n\nEsperando confirmación en 127.0.0.1..."
            );
            handle.await??;
            println!("¡Autenticación completada y guardada con éxito!");
        }

        Commands::Status { json: as_json } => {
            let state = send_oneshot_rpc(&paths.socket_path, "player.state", json!({})).await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&state)?);
            } else if let Some(trk) = state.get("track").filter(|t| !t.is_null()) {
                let icon = if state["is_playing"].as_bool().unwrap_or(false) {
                    "▶"
                } else {
                    "⏸"
                };
                let heart = if state["is_liked"].as_bool().unwrap_or(false) {
                    " ♥"
                } else {
                    ""
                };
                println!(
                    "{} {}{} — {}",
                    icon,
                    trk["artist"].as_str().unwrap_or(""),
                    heart,
                    trk["name"].as_str().unwrap_or("")
                );
            } else {
                println!("Spotify Idle");
            }
        }

        Commands::PlayPause => {
            let _ = send_oneshot_rpc(&paths.socket_path, "player.play_pause", json!({})).await?;
        }
        Commands::Next => {
            let _ = send_oneshot_rpc(&paths.socket_path, "player.next", json!({})).await?;
        }
        Commands::Prev => {
            let _ = send_oneshot_rpc(&paths.socket_path, "player.prev", json!({})).await?;
        }
        Commands::Like => {
            let res =
                send_oneshot_rpc(&paths.socket_path, "library.toggle_like", json!({})).await?;
            println!("is_liked = {}", res["is_liked"]);
        }
        Commands::Stop => {
            if is_daemon_running(&paths.socket_path).await {
                let _ = send_oneshot_rpc(&paths.socket_path, "daemon.shutdown", json!({})).await?;
                println!("spotify-nvimd detenido.");
            } else {
                println!("spotify-nvimd no estaba en ejecución.");
            }
        }
    }

    Ok(())
}

fn build_http_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("spotify-nvim/", env!("CARGO_PKG_VERSION")))
        .pool_idle_timeout(Duration::from_secs(90))
        .timeout(Duration::from_secs(15))
        .build()?)
}
