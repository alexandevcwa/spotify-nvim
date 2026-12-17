use log::{Level, LevelFilter, Log, Metadata, Record};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct SimpleLogger {
    level: LevelFilter,
    file: Option<Mutex<File>>,
    stderr: bool,
}

impl SimpleLogger {
    pub fn init(log_file: Option<&Path>, stderr: bool) {
        let level = match std::env::var("SPOTIFY_NVIM_LOG")
            .or_else(|_| std::env::var("RUST_LOG"))
            .unwrap_or_else(|_| "info".to_string())
            .to_lowercase()
            .as_str()
        {
            "trace" => LevelFilter::Trace,
            "debug" => LevelFilter::Debug,
            "warn" => LevelFilter::Warn,
            "error" => LevelFilter::Error,
            "off" => LevelFilter::Off,
            _ => LevelFilter::Info,
        };

        let file = log_file.and_then(|path| {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .ok()
                .map(Mutex::new)
        });

        let logger: &'static Self = Box::leak(Box::new(Self {
            level,
            file,
            stderr,
        }));

        if log::set_logger(logger).is_ok() {
            log::set_max_level(level);
        }
    }
}

impl Log for SimpleLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= self.level
            && (metadata.target().starts_with("spotify_nvim") || metadata.level() <= Level::Warn)
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let line = format!(
            "[{}] [{:<5}] {}: {}\n",
            secs,
            record.level(),
            record.target(),
            record.args()
        );

        if self.stderr {
            let _ = std::io::stderr().write_all(line.as_bytes());
        }
        if let Some(lock) = &self.file {
            if let Ok(mut f) = lock.lock() {
                let _ = f.write_all(line.as_bytes());
            }
        }
    }

    fn flush(&self) {
        if let Some(lock) = &self.file {
            if let Ok(mut f) = lock.lock() {
                let _ = f.flush();
            }
        }
    }
}
