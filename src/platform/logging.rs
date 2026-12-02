//! Append-only file logging under `%LOCALAPPDATA%\kalpa-quick-menu\app.log`.
//!
//! Two entry points coexist: [`init`] installs the `log` crate backend used by
//! the launcher runtime, while [`log_line`] writes a bare line straight to the
//! log file and stderr. The index scan runs before logging is initialized, so
//! it relies on the direct path.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use crate::core::app_index::{AppEntry, AppSource};

const LOG_DIR: &str = "kalpa-quick-menu";
const LOG_FILE: &str = "app.log";

struct FileLogger {
    file: Mutex<Option<File>>,
}

impl log::Log for FileLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }

        let line = format!(
            "[{}] {}: {}\n",
            record.level(),
            record.target(),
            record.args()
        );
        let mut file = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match file.as_mut() {
            Some(file) => {
                let _ = file.write_all(line.as_bytes());
                let _ = file.flush();
            }
            None => eprint!("{line}"),
        }
    }

    fn flush(&self) {
        if let Ok(mut file) = self.file.lock()
            && let Some(file) = file.as_mut()
        {
            let _ = file.flush();
        }
    }
}

static LOGGER: OnceLock<FileLogger> = OnceLock::new();

pub fn init() {
    let path = log_path();
    let file = path.as_ref().and_then(|path| {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        OpenOptions::new().create(true).append(true).open(path).ok()
    });

    let logger = LOGGER.get_or_init(|| FileLogger {
        file: Mutex::new(file),
    });
    let _ = log::set_logger(logger);
    log::set_max_level(log::LevelFilter::Info);

    match path {
        Some(path) => log::info!("logging to {}", path.display()),
        None => log::warn!("LOCALAPPDATA is unavailable; logging to stderr"),
    }
}

fn log_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("TEMP").map(PathBuf::from))?;
    Some(base.join(LOG_DIR).join(LOG_FILE))
}

/// Appends a line to `%LOCALAPPDATA%\kalpa-quick-menu\app.log` and stderr.
pub fn log_line(message: &str) {
    eprintln!("{message}");

    let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let dir = PathBuf::from(local_app_data).join(LOG_DIR);
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(LOG_FILE))
    else {
        return;
    };
    let _ = writeln!(file, "{message}");
}

/// Logs the index size and sorted boundaries for UI-less verification.
pub fn log_index(entries: &[AppEntry]) {
    let start_menu = entries
        .iter()
        .filter(|entry| entry.source == AppSource::StartMenu)
        .count();
    let uwp = entries
        .iter()
        .filter(|entry| entry.source == AppSource::Uwp)
        .count();
    let first = entries
        .first()
        .map(|entry| entry.display_name.as_str())
        .unwrap_or("-");
    let last = entries
        .last()
        .map(|entry| entry.display_name.as_str())
        .unwrap_or("-");

    log_line(&format!(
        "app index: {} entries (start-menu={start_menu}, uwp={uwp}); first={first:?}; last={last:?}",
        entries.len()
    ));
}
