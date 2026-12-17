use crate::api::models::*;
use crate::auth::AuthManager;
use anyhow::{bail, Context, Result};
use reqwest::{Method, Response, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::time::Duration;
use url::Url;

pub const SPOTIFY_API_BASE: &str = "https://api.spotify.com/v1";
/// Mandatory 2026 Personal Tier search limit cap per page.
pub const PERSONAL_TIER_SEARCH_MAX_LIMIT: u32 = 10;

#[derive(Clone)]
pub struct SpotifyClient {
    http: reqwest::Client,
    auth: AuthManager,
    base_url: String,
}

impl SpotifyClient {
    pub fn new(http: reqwest::Client, auth: AuthManager) -> Self {
        Self {
            http,
            auth,
            base_url: SPOTIFY_API_BASE.to_string(),
        }
    }

    pub fn auth(&self) -> &AuthManager {
        &self.auth
    }

    async fn send_raw(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<Response> {
        let url = format!("{}{}", self.base_url, path);

        for attempt in 0..3u8 {
            let token = self.auth.valid_access_token().await?;
            let mut req = self
                .http
                .request(method.clone(), &url)
                .bearer_auth(&token);

            if !query.is_empty() {
                req = req.query(query);
            }
            if let Some(ref b) = body {
                req = req.json(b);
            } else if matches!(method, Method::PUT | Method::POST) {
                // Spotify player endpoints (play/pause/next/prev) expect Content-Length: 0 when bodyless
                req = req.header(reqwest::header::CONTENT_LENGTH, 0);
            }

            let resp = req
                .send()
                .await
                .with_context(|| format!("HTTP error calling Spotify {method} {path}"))?;

            match resp.status() {
                StatusCode::UNAUTHORIZED if attempt == 0 => {
                    log::warn!("Received 401 from Spotify on {path}; forcing token refresh...");
                    let _ = self.auth.force_refresh().await?;
                    continue;
                }
                StatusCode::TOO_MANY_REQUESTS if attempt < 2 => {
                    let retry_secs = resp
                        .headers()
                        .get("retry-after")
                        .and_then(|h| h.to_str().ok())
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(2)
                        .min(15);
                    log::warn!(
                        "Spotify rate limit (429) on {path}; backing off for {retry_secs}s..."
                    );
                    tokio::time::sleep(Duration::from_secs(retry_secs)).await;
                    continue;
                }
                status if status.is_success() => return Ok(resp),
                status => {
                    let err_body = resp.text().await.unwrap_or_default();
                    bail!("Spotify API {method} {path} failed ({status}): {err_body}");
                }
            }
        }

        bail!("Spotify API request {method} {path} exhausted retries")
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T> {
        let resp = self.send_raw(Method::GET, path, query, None).await?;
        resp.json::<T>()
            .await
            .with_context(|| format!("Failed to parse JSON from Spotify GET {path}"))
    }

    async fn get_optional_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Option<T>> {
        let resp = self.send_raw(Method::GET, path, query, None).await?;
        if resp.status() == StatusCode::NO_CONTENT {
            return Ok(None);
        }
        let bytes = resp.bytes().await?;
        if bytes.is_empty() {
            return Ok(None);
        }
        let parsed = serde_json::from_slice::<T>(&bytes)
            .with_context(|| format!("Failed to parse optional JSON from GET {path}"))?;
        Ok(Some(parsed))
    }

    // -------------------------------------------------------------------------
    // User Profile
    // -------------------------------------------------------------------------

    pub async fn get_current_user(&self) -> Result<UserProfile> {
        self.get_json("/me", &[]).await
    }

    // -------------------------------------------------------------------------
    // Player & Spotify Connect
    // -------------------------------------------------------------------------

    pub async fn get_playback_state(&self) -> Result<Option<RawPlaybackState>> {
        self.get_optional_json(
            "/me/player",
            &[("additional_types", "track,episode".to_string())],
        )
        .await
    }

    pub async fn get_devices(&self) -> Result<Vec<DeviceInfo>> {
        let env: DevicesEnvelope = self.get_json("/me/player/devices", &[]).await?;
        Ok(env.devices)
    }

    pub async fn transfer_playback(&self, device_id: &str, play: bool) -> Result<()> {
        let body = json!({
            "device_ids": [device_id],
            "play": play,
        });
        let _ = self.send_raw(Method::PUT, "/me/player", &[], Some(body)).await?;
        Ok(())
    }

    pub async fn play(&self, cmd: &PlayCommand) -> Result<()> {
        let mut query = Vec::new();
        if let Some(ref dev) = cmd.device_id {
            if !dev.is_empty() {
                query.push(("device_id", dev.clone()));
            }
        }

        let mut payload = serde_json::Map::new();
        if let Some(ref ctx) = cmd.context_uri {
            payload.insert("context_uri".into(), Value::String(ctx.clone()));
        }
        if let Some(ref uris) = cmd.uris {
            payload.insert(
                "uris".into(),
                Value::Array(uris.iter().cloned().map(Value::String).collect()),
            );
        }
        if let Some(ref off_uri) = cmd.offset_uri {
            payload.insert("offset".into(), json!({ "uri": off_uri }));
        } else if let Some(off_pos) = cmd.offset_position {
            payload.insert("offset".into(), json!({ "position": off_pos }));
        }
        if let Some(pos_ms) = cmd.position_ms {
            payload.insert("position_ms".into(), json!(pos_ms));
        }

        let body = if payload.is_empty() {
            None
        } else {
            Some(Value::Object(payload))
        };

        let _ = self
            .send_raw(Method::PUT, "/me/player/play", &query, body)
            .await?;
        Ok(())
    }

    pub async fn pause(&self, device_id: Option<&str>) -> Result<()> {
        let query = device_query(device_id);
        let _ = self
            .send_raw(Method::PUT, "/me/player/pause", &query, None)
            .await?;
        Ok(())
    }

    pub async fn next_track(&self, device_id: Option<&str>) -> Result<()> {
        let query = device_query(device_id);
        let _ = self
            .send_raw(Method::POST, "/me/player/next", &query, None)
            .await?;
        Ok(())
    }

    pub async fn previous_track(&self, device_id: Option<&str>) -> Result<()> {
        let query = device_query(device_id);
        let _ = self
            .send_raw(Method::POST, "/me/player/previous", &query, None)
            .await?;
        Ok(())
    }

    pub async fn seek(&self, position_ms: u64, device_id: Option<&str>) -> Result<()> {
        let mut query = vec![("position_ms", position_ms.to_string())];
        if let Some(dev) = device_id.filter(|s| !s.is_empty()) {
            query.push(("device_id", dev.to_string()));
        }
        let _ = self
            .send_raw(Method::PUT, "/me/player/seek", &query, None)
            .await?;
        Ok(())
    }

    pub async fn set_volume(&self, volume_percent: u8, device_id: Option<&str>) -> Result<()> {
        let clamped = volume_percent.min(100);
        let mut query = vec![("volume_percent", clamped.to_string())];
        if let Some(dev) = device_id.filter(|s| !s.is_empty()) {
            query.push(("device_id", dev.to_string()));
        }
        let _ = self
            .send_raw(Method::PUT, "/me/player/volume", &query, None)
            .await?;
        Ok(())
    }

    pub async fn set_shuffle(&self, state: bool, device_id: Option<&str>) -> Result<()> {
        let mut query = vec![("state", state.to_string())];
        if let Some(dev) = device_id.filter(|s| !s.is_empty()) {
            query.push(("device_id", dev.to_string()));
        }
        let _ = self
            .send_raw(Method::PUT, "/me/player/shuffle", &query, None)
            .await?;
        Ok(())
    }

    pub async fn set_repeat(&self, state: &str, device_id: Option<&str>) -> Result<()> {
        let valid = match state {
            "off" | "context" | "track" => state,
            _ => bail!("Invalid repeat state '{}'; expected off|context|track", state),
        };
        let mut query = vec![("state", valid.to_string())];
        if let Some(dev) = device_id.filter(|s| !s.is_empty()) {
            query.push(("device_id", dev.to_string()));
        }
        let _ = self
            .send_raw(Method::PUT, "/me/player/repeat", &query, None)
            .await?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Queue
    // -------------------------------------------------------------------------

    pub async fn get_queue(&self) -> Result<QueueSnapshot> {
        let raw: RawQueueResponse = self.get_json("/me/player/queue", &[]).await?;
        Ok(QueueSnapshot {
            currently_playing: raw.currently_playing.map(|t| t.into_track_info()),
            queue: raw
                .queue
                .into_iter()
                .map(|t| t.into_track_info())
                .collect(),
        })
    }

    pub async fn add_to_queue(&self, uri: &str, device_id: Option<&str>) -> Result<()> {
        let mut query = vec![("uri", uri.to_string())];
        if let Some(dev) = device_id.filter(|s| !s.is_empty()) {
            query.push(("device_id", dev.to_string()));
        }
        let _ = self
            .send_raw(Method::POST, "/me/player/queue", &query, None)
            .await?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Library (Liked Songs & Saved Albums)
    // -------------------------------------------------------------------------

    pub async fn check_is_track_saved(&self, track_id: &str) -> Result<bool> {
        if track_id.trim().is_empty() {
            return Ok(false);
        }
        let res: Vec<bool> = self
            .get_json("/me/tracks/contains", &[("ids", track_id.to_string())])
            .await?;
        Ok(res.into_iter().next().unwrap_or(false))
    }

    pub async fn save_track(&self, track_id: &str) -> Result<()> {
        let body = json!({ "ids": [track_id] });
        let _ = self
            .send_raw(Method::PUT, "/me/tracks", &[], Some(body))
            .await?;
        Ok(())
    }

    pub async fn remove_saved_track(&self, track_id: &str) -> Result<()> {
        let body = json!({ "ids": [track_id] });
        let _ = self
            .send_raw(Method::DELETE, "/me/tracks", &[], Some(body))
            .await?;
        Ok(())
    }

    pub async fn get_saved_tracks(&self, limit: u32, offset: u32) -> Result<Vec<TrackInfo>> {
        let clamped = limit.clamp(1, 50);
        let page: PagingObject<RawSavedTrackItem> = self
            .get_json(
                "/me/tracks",
                &[
                    ("limit", clamped.to_string()),
                    ("offset", offset.to_string()),
                ],
            )
            .await?;
        Ok(page
            .items
            .into_iter()
            .filter_map(|it| it.track)
            .map(|t| t.into_track_info())
            .collect())
    }

    pub async fn get_saved_albums(&self, limit: u32, offset: u32) -> Result<Vec<AlbumInfo>> {
        let clamped = limit.clamp(1, 50);
        let page: PagingObject<RawSavedAlbumItem> = self
            .get_json(
                "/me/albums",
                &[
                    ("limit", clamped.to_string()),
                    ("offset", offset.to_string()),
                ],
            )
            .await?;
        Ok(page
            .items
            .into_iter()
            .filter_map(|it| it.album)
            .map(|a| a.into_info())
            .collect())
    }

    // -------------------------------------------------------------------------
    // Playlists (2026 Personal Tier compliant: uses `/me/playlists` & `/playlists/{id}/items`)
    // -------------------------------------------------------------------------

    pub async fn get_user_playlists(&self, limit: u32, offset: u32) -> Result<Vec<PlaylistInfo>> {
        let clamped = limit.clamp(1, 50);
        let page: PagingObject<RawPlaylistSimplified> = self
            .get_json(
                "/me/playlists",
                &[
                    ("limit", clamped.to_string()),
                    ("offset", offset.to_string()),
                ],
            )
            .await?;
        Ok(page.items.into_iter().map(|p| p.into_info()).collect())
    }

    pub async fn get_playlist_tracks(
        &self,
        playlist_id: &str,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<TrackInfo>> {
        let clamped = limit.clamp(1, 50);
        let encoded_id = encode_segment(playlist_id);
        let query = [
            ("limit", clamped.to_string()),
            ("offset", offset.to_string()),
            ("additional_types", "track,episode".to_string()),
        ];

        // Feb 2026 official endpoint `/playlists/{id}/items` with automatic fallback to `/tracks`
        let items_path = format!("/playlists/{encoded_id}/items");
        let page: PagingObject<RawPlaylistTrackItem> =
            match self.get_json(&items_path, &query).await {
                Ok(p) => p,
                Err(_) => {
                    let legacy_path = format!("/playlists/{encoded_id}/tracks");
                    self.get_json(&legacy_path, &query).await?
                }
            };

        Ok(page
            .items
            .into_iter()
            .filter_map(|it| it.track.or(it.item))
            .map(|t| t.into_track_info())
            .filter(|t| !t.uri.is_empty())
            .collect())
    }

    pub async fn create_playlist(
        &self,
        name: &str,
        description: &str,
        public: bool,
    ) -> Result<PlaylistInfo> {
        let body = json!({
            "name": name,
            "description": description,
            "public": public,
        });
        let resp = self
            .send_raw(Method::POST, "/me/playlists", &[], Some(body))
            .await?;
        let raw: RawPlaylistSimplified = resp.json().await?;
        Ok(raw.into_info())
    }

    pub async fn add_to_playlist(&self, playlist_id: &str, uris: &[String]) -> Result<()> {
        let encoded_id = encode_segment(playlist_id);
        let items_path = format!("/playlists/{encoded_id}/items");
        let body = json!({ "uris": uris });
        if self
            .send_raw(Method::POST, &items_path, &[], Some(body.clone()))
            .await
            .is_err()
        {
            let legacy_path = format!("/playlists/{encoded_id}/tracks");
            let _ = self
                .send_raw(Method::POST, &legacy_path, &[], Some(body))
                .await?;
        }
        Ok(())
    }

    pub async fn remove_from_playlist(&self, playlist_id: &str, uris: &[String]) -> Result<()> {
        let encoded_id = encode_segment(playlist_id);
        let entries: Vec<Value> = uris.iter().map(|u| json!({ "uri": u })).collect();

        // Feb 2026 schema uses `{ "items": [{ "uri": ... }] }` on `/playlists/{id}/items`
        let items_path = format!("/playlists/{encoded_id}/items");
        let body_2026 = json!({ "items": entries });
        if self
            .send_raw(Method::DELETE, &items_path, &[], Some(body_2026))
            .await
            .is_err()
        {
            let legacy_path = format!("/playlists/{encoded_id}/tracks");
            let body_legacy = json!({ "tracks": entries });
            let _ = self
                .send_raw(Method::DELETE, &legacy_path, &[], Some(body_legacy))
                .await?;
        }
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Top Tracks / Top Artists / Recently Played
    // -------------------------------------------------------------------------

    pub async fn get_top_tracks(&self, time_range: &str, limit: u32) -> Result<Vec<TrackInfo>> {
        let range = match time_range {
            "short_term" | "medium_term" | "long_term" => time_range,
            _ => "short_term",
        };
        let clamped = limit.clamp(1, 50);
        let page: PagingObject<RawPlayableObject> = self
            .get_json(
                "/me/top/tracks",
                &[
                    ("time_range", range.to_string()),
                    ("limit", clamped.to_string()),
                ],
            )
            .await?;
        Ok(page.items.into_iter().map(|t| t.into_track_info()).collect())
    }

    pub async fn get_top_artists(&self, time_range: &str, limit: u32) -> Result<Vec<ArtistInfo>> {
        let range = match time_range {
            "short_term" | "medium_term" | "long_term" => time_range,
            _ => "medium_term",
        };
        let clamped = limit.clamp(1, 50);
        let page: PagingObject<RawArtistFull> = self
            .get_json(
                "/me/top/artists",
                &[
                    ("time_range", range.to_string()),
                    ("limit", clamped.to_string()),
                ],
            )
            .await?;
        Ok(page.items.into_iter().map(|a| a.into_info()).collect())
    }

    pub async fn get_recently_played(&self, limit: u32) -> Result<Vec<TrackInfo>> {
        let clamped = limit.clamp(1, 50);
        let page: CursorPaging<RawPlayHistoryItem> = self
            .get_json(
                "/me/player/recently-played",
                &[("limit", clamped.to_string())],
            )
            .await?;
        Ok(page
            .items
            .into_iter()
            .filter_map(|it| it.track)
            .map(|t| t.into_track_info())
            .collect())
    }

    // -------------------------------------------------------------------------
    // Search (2026 Personal Tier compliant: clamps limit <= 10 per request)
    // -------------------------------------------------------------------------

    pub async fn search(
        &self,
        query: &str,
        types: &str,
        limit: u32,
        offset: u32,
    ) -> Result<SearchBundle> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(SearchBundle::default());
        }
        let clamped = limit.clamp(1, PERSONAL_TIER_SEARCH_MAX_LIMIT);
        let type_csv = if types.trim().is_empty() {
            "track,album,playlist"
        } else {
            types.trim()
        };

        let raw: RawSearchResponse = self
            .get_json(
                "/search",
                &[
                    ("q", q.to_string()),
                    ("type", type_csv.to_string()),
                    ("limit", clamped.to_string()),
                    ("offset", offset.to_string()),
                ],
            )
            .await?;

        Ok(SearchBundle {
            tracks: raw
                .tracks
                .map(|p| p.items.into_iter().map(|t| t.into_track_info()).collect())
                .unwrap_or_default(),
            albums: raw
                .albums
                .map(|p| p.items.into_iter().map(|a| a.into_info()).collect())
                .unwrap_or_default(),
            artists: raw
                .artists
                .map(|p| p.items.into_iter().map(|a| a.into_info()).collect())
                .unwrap_or_default(),
            playlists: raw
                .playlists
                .map(|p| p.items.into_iter().map(|pl| pl.into_info()).collect())
                .unwrap_or_default(),
            episodes: raw
                .episodes
                .map(|p| p.items.into_iter().map(|ep| ep.into_track_info()).collect())
                .unwrap_or_default(),
        })
    }
}

fn device_query(device_id: Option<&str>) -> Vec<(&'static str, String)> {
    device_id
        .filter(|s| !s.is_empty())
        .map(|d| vec![("device_id", d.to_string())])
        .unwrap_or_default()
}

fn encode_segment(seg: &str) -> String {
    let mut dummy = Url::parse("https://api.spotify.com").unwrap();
    if let Ok(mut segs) = dummy.path_segments_mut() {
        segs.push(seg);
    }
    dummy.path().trim_start_matches('/').to_string()
}
