use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;

use crate::core::app_index::{AppEntry, AppSource};

const LOG_DIR: &str = "kalpa-quick-menu";
const LOG_FILE: &str = "app.log";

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
