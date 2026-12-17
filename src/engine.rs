use crate::api::client::SpotifyClient;
use crate::api::models::*;
use crate::art::{CoverArtRenderer, RenderedArt};
use crate::config::AppConfig;
use anyhow::Result;
use rand::seq::SliceRandom;
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, RwLock};

#[derive(Debug, Clone, Serialize)]
pub struct IpcNotification {
    pub jsonrpc: &'static str,
    pub method: String,
    pub params: Value,
}

impl IpcNotification {
    pub fn new(method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            method: method.into(),
            params,
        }
    }
}

#[derive(Debug)]
pub enum EngineSignal {
    ForceSync,
    DelayedSync(u64),
    Shutdown,
}

#[derive(Clone)]
pub struct PlaybackEngine {
    client: SpotifyClient,
    art: CoverArtRenderer,
    config: Arc<RwLock<AppConfig>>,
    snapshot: Arc<RwLock<PlayerSnapshot>>,
    events_tx: broadcast::Sender<IpcNotification>,
    signal_tx: mpsc::Sender<EngineSignal>,
    active_clients: Arc<AtomicUsize>,
    mock_mode: Arc<AtomicBool>,
}

impl PlaybackEngine {
    pub fn new(
        client: SpotifyClient,
        art: CoverArtRenderer,
        config: Arc<RwLock<AppConfig>>,
        mock_mode: bool,
    ) -> (Self, mpsc::Receiver<EngineSignal>) {
        let (events_tx, _) = broadcast::channel(128);
        let (signal_tx, signal_rx) = mpsc::channel(64);

        let initial = if mock_mode {
            build_mock_snapshot()
        } else {
            PlayerSnapshot::default()
        };

        let engine = Self {
            client,
            art,
            config,
            snapshot: Arc::new(RwLock::new(initial)),
            events_tx,
            signal_tx,
            active_clients: Arc::new(AtomicUsize::new(0)),
            mock_mode: Arc::new(AtomicBool::new(mock_mode)),
        };

        (engine, signal_rx)
    }

    pub fn is_mock(&self) -> bool {
        self.mock_mode.load(Ordering::Relaxed)
    }

    pub fn client(&self) -> &SpotifyClient {
        &self.client
    }

    pub fn subscribe(&self) -> broadcast::Receiver<IpcNotification> {
        self.events_tx.subscribe()
    }

    pub fn notify_all(&self, method: impl Into<String>, params: Value) {
        let _ = self.events_tx.send(IpcNotification::new(method, params));
    }

    pub fn register_client(&self) {
        let prev = self.active_clients.fetch_add(1, Ordering::SeqCst);
        if prev == 0 && !self.is_mock() {
            self.trigger_sync();
        }
    }

    pub fn unregister_client(&self) {
        let _ = self
            .active_clients
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| {
                Some(v.saturating_sub(1))
            });
    }

    pub fn connected_clients(&self) -> usize {
        self.active_clients.load(Ordering::Relaxed)
    }

    pub fn trigger_sync(&self) {
        let _ = self.signal_tx.try_send(EngineSignal::ForceSync);
    }

    pub fn schedule_sync(&self, delay_ms: u64) {
        let _ = self.signal_tx.try_send(EngineSignal::DelayedSync(delay_ms));
    }

    pub fn request_shutdown(&self) {
        let _ = self.signal_tx.try_send(EngineSignal::Shutdown);
    }

    pub async fn snapshot(&self) -> PlayerSnapshot {
        let mut snap = self.snapshot.read().await.clone();
        if !self.is_mock() {
            snap.authenticated = self.client.auth().is_authenticated().await;
            snap.has_client_id = !self.client.auth().client_id().await.trim().is_empty();
        }
        snap
    }

    /// Background event loop: coordinates local 1s clock interpolation with adaptive API polling.
    pub async fn run_loop(self, mut signal_rx: mpsc::Receiver<EngineSignal>) {
        if !self.is_mock() {
            let _ = self.sync_from_spotify().await;
        }

        let mut local_tick = tokio::time::interval(Duration::from_secs(1));
        local_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        let mut elapsed_since_poll_secs: u64 = 0;
        let mut delayed_sync: Option<std::pin::Pin<Box<tokio::time::Sleep>>> = None;

        loop {
            tokio::select! {
                Some(sig) = signal_rx.recv() => {
                    match sig {
                        EngineSignal::Shutdown => {
                            log::info!("Engine received shutdown signal.");
                            break;
                        }
                        EngineSignal::ForceSync => {
                            if !self.is_mock() {
                                let _ = self.sync_from_spotify().await;
                                elapsed_since_poll_secs = 0;
                            }
                        }
                        EngineSignal::DelayedSync(ms) => {
                            delayed_sync = Some(Box::pin(tokio::time::sleep(Duration::from_millis(ms))));
                        }
                    }
                }
                _ = async {
                    if let Some(ref mut sleep) = delayed_sync {
                        sleep.as_mut().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    delayed_sync = None;
                    if !self.is_mock() {
                        let _ = self.sync_from_spotify().await;
                        elapsed_since_poll_secs = 0;
                    }
                }
                _ = local_tick.tick() => {
                    let mut reached_track_end = false;
                    {
                        let mut guard = self.snapshot.write().await;
                        if guard.active && guard.is_playing && guard.duration_ms > 0 {
                            guard.progress_ms = (guard.progress_ms + 1000).min(guard.duration_ms);
                            if guard.progress_ms >= guard.duration_ms {
                                reached_track_end = true;
                            }
                            if self.connected_clients() > 0 {
                                self.notify_all("state.tick", json!({
                                    "progress_ms": guard.progress_ms,
                                    "duration_ms": guard.duration_ms,
                                    "is_playing": guard.is_playing,
                                }));
                            }
                        }
                    }

                    if self.is_mock() {
                        if reached_track_end {
                            let mut guard = self.snapshot.write().await;
                            guard.progress_ms = 0;
                        }
                        continue;
                    }

                    // Do not poll Spotify network if no Neovim instance is connected
                    if self.connected_clients() == 0 {
                        continue;
                    }

                    elapsed_since_poll_secs += 1;
                    let poll_target = self.current_poll_interval_secs().await;
                    if reached_track_end || elapsed_since_poll_secs >= poll_target {
                        let _ = self.sync_from_spotify().await;
                        elapsed_since_poll_secs = 0;
                    }
                }
            }
        }
    }

    async fn current_poll_interval_secs(&self) -> u64 {
        let cfg = self.config.read().await.clone();
        let snap = self.snapshot.read().await;
        if !snap.authenticated {
            return cfg.poll_idle_secs;
        }
        if snap.active && snap.is_playing {
            cfg.poll_playing_secs.max(3)
        } else if snap.active {
            cfg.poll_paused_secs.max(5)
        } else {
            cfg.poll_idle_secs.max(15)
        }
    }

    pub async fn sync_from_spotify(&self) -> Result<PlayerSnapshot> {
        if self.is_mock() {
            return Ok(self.snapshot().await);
        }

        let has_client_id = !self.client.auth().client_id().await.trim().is_empty();
        let authenticated = self.client.auth().is_authenticated().await;

        if !authenticated || !has_client_id {
            let mut guard = self.snapshot.write().await;
            let next = PlayerSnapshot {
                authenticated,
                has_client_id,
                ..PlayerSnapshot::default()
            };
            if *guard != next {
                *guard = next.clone();
                self.notify_all("state.updated", serde_json::to_value(&next)?);
            }
            return Ok(next);
        }

        let prev_snap = self.snapshot.read().await.clone();
        let raw_opt = match self.client.get_playback_state().await {
            Ok(s) => s,
            Err(err) => {
                log::warn!("Spotify get_playback_state warning: {err}");
                return Ok(prev_snap);
            }
        };

        let mut next_snap = match raw_opt {
            None => PlayerSnapshot {
                authenticated: true,
                has_client_id: true,
                active: false,
                ..PlayerSnapshot::default()
            },
            Some(raw) => {
                let track = raw.item.map(|it| it.into_track_info());
                let duration_ms = track.as_ref().map(|t| t.duration_ms).unwrap_or(0);
                let volume_percent = raw
                    .device
                    .as_ref()
                    .and_then(|d| d.volume_percent)
                    .unwrap_or(prev_snap.volume_percent);

                let same_track = prev_snap.track.as_ref().and_then(|t| t.id.as_ref())
                    == track.as_ref().and_then(|t| t.id.as_ref())
                    && track.is_some();

                PlayerSnapshot {
                    authenticated: true,
                    has_client_id: true,
                    active: track.is_some() || raw.device.is_some(),
                    is_playing: raw.is_playing,
                    shuffle_state: raw.shuffle_state,
                    smart_shuffle: raw.smart_shuffle,
                    repeat_state: if raw.repeat_state.is_empty() {
                        "off".to_string()
                    } else {
                        raw.repeat_state
                    },
                    progress_ms: raw.progress_ms.unwrap_or(0),
                    duration_ms,
                    volume_percent,
                    is_liked: if same_track { prev_snap.is_liked } else { false },
                    track,
                    device: raw.device,
                    context_uri: raw.context.map(|c| c.uri).filter(|u| !u.is_empty()),
                    cover_png_path: if same_track {
                        prev_snap.cover_png_path.clone()
                    } else {
                        None
                    },
                    disallows: raw.actions.disallows,
                }
            }
        };

        let prev_track_uri = prev_snap.track.as_ref().map(|t| t.uri.as_str());
        let next_track_uri = next_snap.track.as_ref().map(|t| t.uri.as_str());
        let track_changed = next_track_uri.is_some() && next_track_uri != prev_track_uri;

        if track_changed {
            if let Some(ref trk) = next_snap.track {
                if let Some(ref id) = trk.id {
                    if !trk.is_episode && !trk.is_local {
                        if let Ok(saved) = self.client.check_is_track_saved(id).await {
                            next_snap.is_liked = saved;
                        }
                    }
                }
                if let Some(ref url) = trk.cover_url {
                    if let Ok((_, png)) = self.art.fetch_or_load(url).await {
                        next_snap.cover_png_path = png.to_str().map(ToOwned::to_owned);
                    }
                }
            }
        }

        {
            let mut guard = self.snapshot.write().await;
            if *guard != next_snap {
                *guard = next_snap.clone();
                self.notify_all("state.updated", serde_json::to_value(&next_snap)?);
            }
        }

        if track_changed {
            if let Some(ref trk) = next_snap.track {
                self.notify_all("track.changed", serde_json::to_value(trk)?);
            }
        }

        Ok(next_snap)
    }

    // -------------------------------------------------------------------------
    // Optimistic Player Actions
    // -------------------------------------------------------------------------

    pub async fn toggle_play_pause(&self) -> Result<PlayerSnapshot> {
        let was_playing = {
            let mut guard = self.snapshot.write().await;
            guard.is_playing = !guard.is_playing;
            guard.active = true;
            let snap = guard.clone();
            self.notify_all("state.updated", serde_json::to_value(&snap)?);
            !guard.is_playing
        };

        if !self.is_mock() {
            let res = if was_playing {
                self.client.pause(None).await
            } else {
                self.client.play(&PlayCommand::default()).await
            };
            if let Err(err) = res {
                self.trigger_sync();
                return Err(err);
            }
            self.schedule_sync(350);
        }
        Ok(self.snapshot().await)
    }

    pub async fn play_command(&self, cmd: PlayCommand) -> Result<PlayerSnapshot> {
        if self.is_mock() {
            let mut guard = self.snapshot.write().await;
            guard.is_playing = true;
            guard.active = true;
            guard.progress_ms = cmd.position_ms.unwrap_or(0);
            let snap = guard.clone();
            self.notify_all("state.updated", serde_json::to_value(&snap)?);
            return Ok(snap);
        }

        self.client.play(&cmd).await?;
        {
            let mut guard = self.snapshot.write().await;
            guard.is_playing = true;
            guard.active = true;
            let snap = guard.clone();
            self.notify_all("state.updated", serde_json::to_value(&snap)?);
        }
        self.schedule_sync(300);
        Ok(self.snapshot().await)
    }

    pub async fn pause(&self) -> Result<PlayerSnapshot> {
        {
            let mut guard = self.snapshot.write().await;
            guard.is_playing = false;
            let snap = guard.clone();
            self.notify_all("state.updated", serde_json::to_value(&snap)?);
        }
        if !self.is_mock() {
            self.client.pause(None).await?;
            self.schedule_sync(300);
        }
        Ok(self.snapshot().await)
    }

    pub async fn next(&self) -> Result<PlayerSnapshot> {
        if self.is_mock() {
            let mut guard = self.snapshot.write().await;
            guard.progress_ms = 0;
            if let Some(ref mut trk) = guard.track {
                trk.name = "Aerodynamic".to_string();
            }
            let snap = guard.clone();
            self.notify_all("state.updated", serde_json::to_value(&snap)?);
            return Ok(snap);
        }
        self.client.next_track(None).await?;
        self.schedule_sync(250);
        Ok(self.snapshot().await)
    }

    pub async fn previous(&self) -> Result<PlayerSnapshot> {
        if self.is_mock() {
            let mut guard = self.snapshot.write().await;
            guard.progress_ms = 0;
            let snap = guard.clone();
            self.notify_all("state.updated", serde_json::to_value(&snap)?);
            return Ok(snap);
        }
        self.client.previous_track(None).await?;
        self.schedule_sync(250);
        Ok(self.snapshot().await)
    }

    pub async fn seek(&self, position_ms: Option<u64>, delta_ms: Option<i64>) -> Result<PlayerSnapshot> {
        let target_ms = {
            let mut guard = self.snapshot.write().await;
            let next_pos = if let Some(abs) = position_ms {
                abs
            } else if let Some(delta) = delta_ms {
                if delta >= 0 {
                    guard.progress_ms.saturating_add(delta as u64)
                } else {
                    guard.progress_ms.saturating_sub(delta.unsigned_abs())
                }
            } else {
                guard.progress_ms
            };
            let clamped = if guard.duration_ms > 0 {
                next_pos.min(guard.duration_ms)
            } else {
                next_pos
            };
            guard.progress_ms = clamped;
            let snap = guard.clone();
            self.notify_all("state.updated", serde_json::to_value(&snap)?);
            clamped
        };

        if !self.is_mock() {
            self.client.seek(target_ms, None).await?;
            self.schedule_sync(350);
        }
        Ok(self.snapshot().await)
    }

    pub async fn set_volume(&self, volume_percent: Option<u8>, delta: Option<i16>) -> Result<PlayerSnapshot> {
        let target_vol = {
            let mut guard = self.snapshot.write().await;
            let next_vol = if let Some(abs) = volume_percent {
                abs.min(100)
            } else if let Some(d) = delta {
                (guard.volume_percent as i16 + d).clamp(0, 100) as u8
            } else {
                guard.volume_percent
            };
            guard.volume_percent = next_vol;
            if let Some(ref mut dev) = guard.device {
                dev.volume_percent = Some(next_vol);
            }
            let snap = guard.clone();
            self.notify_all("state.updated", serde_json::to_value(&snap)?);
            next_vol
        };

        if !self.is_mock() {
            self.client.set_volume(target_vol, None).await?;
            self.schedule_sync(400);
        }
        Ok(self.snapshot().await)
    }

    async fn active_device_id(&self) -> Option<String> {
        self.snapshot
            .read()
            .await
            .device
            .as_ref()
            .and_then(|d| d.id.clone())
            .filter(|id| !id.is_empty())
    }

    pub async fn toggle_shuffle(&self, explicit: Option<bool>) -> Result<PlayerSnapshot> {
        if self.is_mock() {
            let mut guard = self.snapshot.write().await;
            guard.shuffle_state = explicit.unwrap_or(!guard.shuffle_state);
            let snap = guard.clone();
            self.notify_all("state.updated", serde_json::to_value(&snap)?);
            return Ok(snap);
        }

        // Refresh snapshot first if we have no active session cached yet
        let mut prev_snap = self.snapshot.read().await.clone();
        if !prev_snap.active || prev_snap.device.is_none() {
            if let Ok(fresh) = self.sync_from_spotify().await {
                prev_snap = fresh;
            }
        }

        if !prev_snap.active {
            anyhow::bail!("No hay ningún dispositivo Spotify activo. Inicia reproducción primero.");
        }
        if prev_snap
            .track
            .as_ref()
            .map(|t| t.is_episode)
            .unwrap_or(false)
        {
            anyhow::bail!("Spotify no permite activar Shuffle durante un episodio de podcast.");
        }
        if prev_snap.smart_shuffle {
            anyhow::bail!(
                "Smart Shuffle (✨) está activo en la app de Spotify. La Web API oficial bloquea modificarlo remotamente; cámbialo a Shuffle normal o Apagado en la app de Spotify."
            );
        }

        let dev_id = prev_snap
            .device
            .as_ref()
            .and_then(|d| d.id.clone())
            .filter(|s| !s.is_empty());
        let next_state = explicit.unwrap_or(!prev_snap.shuffle_state);

        {
            let mut guard = self.snapshot.write().await;
            guard.shuffle_state = next_state;
            let snap = guard.clone();
            self.notify_all("state.updated", serde_json::to_value(&snap)?);
        }

        match self.client.set_shuffle(next_state, dev_id.as_deref()).await {
            Ok(()) => {
                self.schedule_sync(350);
                Ok(self.snapshot().await)
            }
            Err(first_err) => {
                let err_msg = format!("{first_err:#}");

                // Auto-recovery when `context == null` (Spotify blocks native `/me/player/shuffle` with 403
                // when playing ad-hoc `uris` lists like Liked Songs / Top Tracks or an isolated track):
                // 1) If turning shuffle ON and there are multiple upcoming tracks in the queue, shuffle the
                //    remaining queue URIs in Rust while keeping the current track playing at exact `progress_ms`!
                // 2) Otherwise, if playing a single isolated track, promote it to its Album `context_uri` and retry!
                if err_msg.contains("Restriction violated") && prev_snap.context_uri.is_none() {
                    if let Some(ref trk) = prev_snap.track {
                        if !trk.uri.is_empty() && !trk.is_local {
                            if next_state {
                                if let Ok(q) = self.client.get_queue().await {
                                    let mut upcoming: Vec<String> = q
                                        .queue
                                        .into_iter()
                                        .map(|t| t.uri)
                                        .filter(|u| !u.is_empty() && u != &trk.uri)
                                        .take(49)
                                        .collect();

                                    if upcoming.len() > 1 {
                                        log::info!(
                                            "Context is null; shuffling {} upcoming queue tracks in Rust...",
                                            upcoming.len()
                                        );
                                        upcoming.shuffle(&mut rand::thread_rng());
                                        let mut uris = Vec::with_capacity(upcoming.len() + 1);
                                        uris.push(trk.uri.clone());
                                        uris.extend(upcoming);

                                        let shuffle_queue_cmd = PlayCommand {
                                            uris: Some(uris),
                                            offset_position: Some(0),
                                            position_ms: Some(prev_snap.progress_ms),
                                            device_id: dev_id.clone(),
                                            ..PlayCommand::default()
                                        };
                                        if self.client.play(&shuffle_queue_cmd).await.is_ok() {
                                            if !prev_snap.is_playing {
                                                let _ = self.client.pause(dev_id.as_deref()).await;
                                            }
                                            self.schedule_sync(350);
                                            return Ok(self.snapshot().await);
                                        }
                                    }
                                }
                            }

                            if let Some(ref album_uri) =
                                trk.album_uri.as_ref().filter(|u| !u.is_empty())
                            {
                                log::info!(
                                    "Promoting contextless track '{}' to album context '{}' so Shuffle is permitted...",
                                    trk.name,
                                    album_uri
                                );
                                let promote_cmd = PlayCommand {
                                    context_uri: Some((*album_uri).clone()),
                                    offset_uri: Some(trk.uri.clone()),
                                    position_ms: Some(prev_snap.progress_ms),
                                    device_id: dev_id.clone(),
                                    ..PlayCommand::default()
                                };
                                if self.client.play(&promote_cmd).await.is_ok() {
                                    tokio::time::sleep(Duration::from_millis(280)).await;
                                    if self
                                        .client
                                        .set_shuffle(next_state, dev_id.as_deref())
                                        .await
                                        .is_ok()
                                    {
                                        if !prev_snap.is_playing {
                                            let _ = self.client.pause(dev_id.as_deref()).await;
                                        }
                                        self.schedule_sync(300);
                                        return Ok(self.snapshot().await);
                                    }
                                }
                            }
                        }
                    }
                }

                // Roll back optimistic state immediately so the UI badge stays accurate
                {
                    let mut guard = self.snapshot.write().await;
                    guard.shuffle_state = prev_snap.shuffle_state;
                    let snap = guard.clone();
                    self.notify_all("state.updated", serde_json::to_value(&snap)?);
                }
                self.trigger_sync();

                // Re-sync and diagnose exact Spotify restriction reason for the user
                if err_msg.contains("Restriction violated") {
                    let latest = self.sync_from_spotify().await.unwrap_or(prev_snap);
                    if latest.smart_shuffle {
                        anyhow::bail!(
                            "Smart Shuffle (✨) está activo en la app de Spotify. Desactívalo en la app oficial para controlar Shuffle vía Web API."
                        );
                    }
                    if latest
                        .device
                        .as_ref()
                        .map(|d| d.is_restricted)
                        .unwrap_or(false)
                    {
                        anyhow::bail!(
                            "El dispositivo actual restringe comandos externos de Shuffle vía Web API."
                        );
                    }
                    if latest.disallows.toggling_shuffle || latest.context_uri.is_none() {
                        anyhow::bail!(
                            "Spotify bloquea Shuffle en este contexto (p. ej. Radio, Autoplay, DJ o cola sin contexto). Reproduce una Playlist o Álbum primero."
                        );
                    }
                }

                Err(first_err)
            }
        }
    }

    pub async fn cycle_repeat(&self, explicit: Option<String>) -> Result<PlayerSnapshot> {
        if self.is_mock() {
            let mut guard = self.snapshot.write().await;
            let s = explicit.unwrap_or_else(|| match guard.repeat_state.as_str() {
                "off" => "context".to_string(),
                "context" => "track".to_string(),
                _ => "off".to_string(),
            });
            guard.repeat_state = s;
            let snap = guard.clone();
            self.notify_all("state.updated", serde_json::to_value(&snap)?);
            return Ok(snap);
        }

        let prev_snap = self.snapshot.read().await.clone();
        let next_state = explicit.unwrap_or_else(|| match prev_snap.repeat_state.as_str() {
            "off" => {
                if prev_snap.disallows.toggling_repeat_context {
                    "track".to_string()
                } else {
                    "context".to_string()
                }
            }
            "context" => {
                if prev_snap.disallows.toggling_repeat_track {
                    "off".to_string()
                } else {
                    "track".to_string()
                }
            }
            _ => "off".to_string(),
        });

        let dev_id = self.active_device_id().await;
        {
            let mut guard = self.snapshot.write().await;
            guard.repeat_state = next_state.clone();
            let snap = guard.clone();
            self.notify_all("state.updated", serde_json::to_value(&snap)?);
        }

        if let Err(err) = self.client.set_repeat(&next_state, dev_id.as_deref()).await {
            {
                let mut guard = self.snapshot.write().await;
                guard.repeat_state = prev_snap.repeat_state;
                let snap = guard.clone();
                self.notify_all("state.updated", serde_json::to_value(&snap)?);
            }
            self.trigger_sync();
            return Err(err);
        }
        self.schedule_sync(350);
        Ok(self.snapshot().await)
    }

    pub async fn toggle_like(&self, explicit_track_id: Option<String>) -> Result<bool> {
        let (target_id, is_current, new_liked) = {
            let mut guard = self.snapshot.write().await;
            let current_id = guard.track.as_ref().and_then(|t| t.id.clone());
            let id = explicit_track_id
                .clone()
                .or_else(|| current_id.clone())
                .ok_or_else(|| anyhow::anyhow!("No active track to Like/Unlike"))?;

            let is_curr = current_id.as_deref() == Some(id.as_str());
            let next_liked = if is_curr {
                guard.is_liked = !guard.is_liked;
                let snap = guard.clone();
                self.notify_all("state.updated", serde_json::to_value(&snap)?);
                guard.is_liked
            } else if self.is_mock() {
                true
            } else {
                !self.client.check_is_track_saved(&id).await.unwrap_or(false)
            };
            (id, is_curr, next_liked)
        };

        if !self.is_mock() {
            let res = if new_liked {
                self.client.save_track(&target_id).await
            } else {
                self.client.remove_saved_track(&target_id).await
            };
            if let Err(err) = res {
                if is_current {
                    self.trigger_sync();
                }
                return Err(err);
            }
        }
        Ok(new_liked)
    }

    pub async fn render_current_or_url_art(
        &self,
        cover_url: Option<String>,
        cols: u32,
        rows: u32,
    ) -> RenderedArt {
        let url = match cover_url {
            Some(u) if !u.is_empty() => Some(u),
            _ => self
                .snapshot
                .read()
                .await
                .track
                .as_ref()
                .and_then(|t| t.cover_url.clone()),
        };
        self.art.render(url.as_deref(), cols, rows).await
    }
}

pub fn build_mock_snapshot() -> PlayerSnapshot {
    PlayerSnapshot {
        authenticated: true,
        has_client_id: true,
        active: true,
        is_playing: true,
        shuffle_state: false,
        smart_shuffle: false,
        repeat_state: "context".to_string(),
        progress_ms: 134_000,
        duration_ms: 345_000,
        volume_percent: 80,
        is_liked: true,
        track: Some(TrackInfo {
            id: Some("mock-trk-1".to_string()),
            name: "Veridis Quo".to_string(),
            artist: "Daft Punk".to_string(),
            album: "Discovery".to_string(),
            album_uri: Some("spotify:album:mock-discovery".to_string()),
            uri: "spotify:track:mock-trk-1".to_string(),
            duration_ms: 345_000,
            cover_url: Some("mock://vinyl".to_string()),
            is_episode: false,
            is_local: false,
        }),
        device: Some(DeviceInfo {
            id: Some("mock-dev-linux".to_string()),
            is_active: true,
            is_private_session: false,
            is_restricted: false,
            name: "Desktop-Linux".to_string(),
            device_type: "Computer".to_string(),
            volume_percent: Some(80),
            supports_volume: true,
        }),
        context_uri: Some("spotify:album:mock-discovery".to_string()),
        cover_png_path: None,
        disallows: PlaybackDisallows::default(),
    }
}

pub fn mock_tracks() -> Vec<TrackInfo> {
    vec![
        TrackInfo {
            id: Some("mock-trk-1".into()),
            name: "Veridis Quo".into(),
            artist: "Daft Punk".into(),
            album: "Discovery".into(),
            album_uri: Some("spotify:album:mock-discovery".into()),
            uri: "spotify:track:mock-trk-1".into(),
            duration_ms: 345_000,
            cover_url: Some("mock://vinyl".into()),
            is_episode: false,
            is_local: false,
        },
        TrackInfo {
            id: Some("mock-trk-2".into()),
            name: "Aerodynamic".into(),
            artist: "Daft Punk".into(),
            album: "Discovery".into(),
            album_uri: Some("spotify:album:mock-discovery".into()),
            uri: "spotify:track:mock-trk-2".into(),
            duration_ms: 207_000,
            cover_url: Some("mock://vinyl".into()),
            is_episode: false,
            is_local: false,
        },
        TrackInfo {
            id: Some("mock-trk-3".into()),
            name: "Digital Love".into(),
            artist: "Daft Punk".into(),
            album: "Discovery".into(),
            album_uri: Some("spotify:album:mock-discovery".into()),
            uri: "spotify:track:mock-trk-3".into(),
            duration_ms: 298_000,
            cover_url: Some("mock://vinyl".into()),
            is_episode: false,
            is_local: false,
        },
    ]
}
