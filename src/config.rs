use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub const DEFAULT_CALLBACK_PORT: u16 = 8888;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub client_id: String,
    #[serde(default = "default_callback_port")]
    pub callback_port: u16,
    #[serde(default = "default_poll_playing_secs")]
    pub poll_playing_secs: u64,
    #[serde(default = "default_poll_paused_secs")]
    pub poll_paused_secs: u64,
    #[serde(default = "default_poll_idle_secs")]
    pub poll_idle_secs: u64,
}

fn default_callback_port() -> u16 {
    DEFAULT_CALLBACK_PORT
}

fn default_poll_playing_secs() -> u64 {
    5
}

fn default_poll_paused_secs() -> u64 {
    12
}

fn default_poll_idle_secs() -> u64 {
    30
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            client_id: String::new(),
            callback_port: default_callback_port(),
            poll_playing_secs: default_poll_playing_secs(),
            poll_paused_secs: default_poll_paused_secs(),
            poll_idle_secs: default_poll_idle_secs(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_file: PathBuf,
    pub fallback_config_file: PathBuf,
    pub data_dir: PathBuf,
    pub tokens_file: PathBuf,
    pub log_file: PathBuf,
    pub covers_dir: PathBuf,
    pub socket_path: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Self {
        let data_dir = std::env::var("SPOTIFY_NVIM_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                dirs::data_local_dir()
                    .unwrap_or_else(|| PathBuf::from("/tmp"))
                    .join("spotify-nvim")
            });

        let cache_dir = std::env::var("SPOTIFY_NVIM_CACHE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                dirs::cache_dir()
                    .unwrap_or_else(|| PathBuf::from("/tmp"))
                    .join("spotify-nvim")
            });

        let config_dir = dirs::config_dir()
            .unwrap_or_else(|| data_dir.clone())
            .join("spotify-nvim");

        let socket_path = std::env::var("SPOTIFY_NVIM_SOCKET")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") {
                    PathBuf::from(runtime_dir).join("spotify-nvim.sock")
                } else {
                    let uid = libc_uid();
                    PathBuf::from(format!("/tmp/spotify-nvim-{uid}.sock"))
                }
            });

        Self {
            config_file: config_dir.join("config.toml"),
            fallback_config_file: data_dir.join("config.toml"),
            tokens_file: data_dir.join("tokens.json"),
            log_file: data_dir.join("daemon.log"),
            data_dir,
            covers_dir: cache_dir.join("covers"),
            socket_path,
        }
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        fs::create_dir_all(&self.data_dir)
            .with_context(|| format!("Failed to create data dir {:?}", self.data_dir))?;
        fs::create_dir_all(&self.covers_dir)
            .with_context(|| format!("Failed to create covers dir {:?}", self.covers_dir))?;
        Ok(())
    }
}

fn libc_uid() -> u32 {
    std::env::var("UID")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| {
            fs::metadata("/proc/self")
                .map(|m| std::os::unix::fs::MetadataExt::uid(&m))
                .unwrap_or(1000)
        })
}

impl AppConfig {
    pub fn load(paths: &AppPaths) -> Self {
        let mut cfg = Self::read_toml(&paths.config_file)
            .or_else(|| Self::read_toml(&paths.fallback_config_file))
            .unwrap_or_default();

        if let Ok(env_id) = std::env::var("SPOTIFY_CLIENT_ID") {
            let trimmed = env_id.trim();
            if !trimmed.is_empty() {
                cfg.client_id = trimmed.to_string();
            }
        }
        if let Ok(env_port) = std::env::var("SPOTIFY_REDIRECT_PORT") {
            if let Ok(port) = env_port.parse::<u16>() {
                cfg.callback_port = port;
            }
        }
        cfg
    }

    fn read_toml(path: &Path) -> Option<Self> {
        let raw = fs::read_to_string(path).ok()?;
        toml::from_str(&raw).ok()
    }

    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        let serialized = toml::to_string_pretty(self).context("Failed to serialize config")?;
        // Attempt primary XDG config path first; fallback to data_dir if config_dir isn't writable
        let target = if let Some(parent) = paths.config_file.parent() {
            if fs::create_dir_all(parent).is_ok()
                && write_private_file(&paths.config_file, serialized.as_bytes()).is_ok()
            {
                return Ok(());
            }
            &paths.fallback_config_file
        } else {
            &paths.fallback_config_file
        };

        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        write_private_file(target, serialized.as_bytes())
    }

    /// Strict 2026 Spotify OAuth loopback literal URI (never uses `localhost`).
    pub fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}/callback", self.callback_port)
    }
}

pub fn write_private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    fs::rename(&tmp, path)?;
    Ok(())
}
