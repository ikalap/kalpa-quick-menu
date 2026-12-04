//! Location and lifecycle of the user's shortcut configuration file.
//!
//! The file lives at `%LOCALAPPDATA%\kalpa-quick-menu\config.json`. On the
//! first start the directory is created and a commented-by-convention sample
//! document is written; later starts never overwrite an existing file.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::core::shortcuts::{self, ActionKind, ParsedShortcuts};

const CONFIG_DIR: &str = "kalpa-quick-menu";
const CONFIG_FILE: &str = "config.json";

/// How often the hotkey thread checks whether `config.json` changed.
pub const WATCH_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// How long the modification time must stay stable after a change before the
/// configuration is reloaded. Editors may save a file through several writes.
pub const WATCH_DEBOUNCE: Duration = Duration::from_millis(750);

/// The fixed configuration path under the current user's local app data.
pub fn config_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty())?;
    Some(PathBuf::from(base).join(CONFIG_DIR).join(CONFIG_FILE))
}

/// Load the shortcut configuration for this start.
///
/// A missing file is created first. Every parse error is logged and dropped;
/// the launcher still starts with whatever valid actions remain.
pub fn load_shortcuts() -> ParsedShortcuts {
    let Some(path) = config_path() else {
        log::warn!("LOCALAPPDATA is unavailable; custom shortcuts are disabled");
        return ParsedShortcuts::default();
    };
    log::info!("shortcut config: {}", path.display());

    match ensure_config(&path) {
        Ok(true) => log::info!("created a sample shortcut config at {}", path.display()),
        Ok(false) => {}
        Err(error) => log::warn!(
            "could not create the shortcut config at {}: {error}",
            path.display()
        ),
    }

    match read_runtime_config(&path, |name| std::env::var(name).ok()) {
        RuntimeConfig::Parsed(parsed) => {
            for error in &parsed.errors {
                log::warn!("shortcut config {}: {}", error.location, error.message);
            }

            let valid = parsed.actions().count();
            let runnable = parsed
                .actions()
                .filter(|action| action.kind == ActionKind::Run)
                .count();
            log::info!(
                "shortcut config: {valid} valid actions ({runnable} run, {} run-toggle); {} rejected entries",
                valid - runnable,
                parsed.errors.len()
            );
            parsed
        }
        RuntimeConfig::Missing => {
            log::warn!(
                "the shortcut config at {} disappeared after it was created",
                path.display()
            );
            ParsedShortcuts::default()
        }
        RuntimeConfig::Unreadable(error) => {
            log::warn!("could not read the shortcut config at {error}");
            ParsedShortcuts::default()
        }
    }
}

/// The result of reading the configuration file during startup or a reload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeConfig {
    /// The file is absent. During a reload this means "no custom hotkeys"; it
    /// is deliberately never recreated at runtime.
    Missing,
    /// The file was read. Per-entry parse errors are part of the result.
    Parsed(ParsedShortcuts),
    /// The file exists but could not be read, so the previous configuration
    /// should stay active.
    Unreadable(String),
}

/// Read and parse the configuration at `path` without creating or rewriting it.
pub fn read_runtime_config(
    path: &Path,
    resolve_env: impl Fn(&str) -> Option<String>,
) -> RuntimeConfig {
    match fs::read_to_string(path) {
        Ok(text) => RuntimeConfig::Parsed(shortcuts::parse(&text, resolve_env)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => RuntimeConfig::Missing,
        Err(error) => RuntimeConfig::Unreadable(format!("{}: {error}", path.display())),
    }
}

/// What a settled configuration read means for the active shortcuts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReloadDecision {
    /// Replace the active configuration with this one.
    Apply(ParsedShortcuts),
    /// Keep the active configuration and its registered hotkeys.
    Keep { reason: ReloadRejected },
}

/// Why a settled read did not replace the active configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReloadRejected {
    /// The file exists but could not be read.
    Unreadable(String),
    /// The document cannot be interpreted as a configuration at all.
    InvalidDocument,
}

/// Decide whether a runtime read should replace the active configuration.
///
/// Deletion applies an empty configuration ("no custom hotkeys"). An unreadable
/// file or an unusable document keeps the previous one. Per-entry errors do
/// not block replacement; the parser already dropped only those entries.
pub fn decide_reload(config: RuntimeConfig) -> ReloadDecision {
    match config {
        RuntimeConfig::Missing => ReloadDecision::Apply(ParsedShortcuts::default()),
        RuntimeConfig::Parsed(parsed) if parsed.can_replace() => ReloadDecision::Apply(parsed),
        RuntimeConfig::Parsed(_) => ReloadDecision::Keep {
            reason: ReloadRejected::InvalidDocument,
        },
        RuntimeConfig::Unreadable(error) => ReloadDecision::Keep {
            reason: ReloadRejected::Unreadable(error),
        },
    }
}

/// The modification time of the configuration file, or `None` when the file
/// is missing or cannot be inspected.
pub fn config_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path)
        .ok()
        .and_then(|metadata| metadata.modified().ok())
}

/// Debounces modification-time changes so one editor save, which may touch the
/// file several times, triggers at most one reload.
#[derive(Debug)]
pub struct MtimeDebounce {
    /// The mtime of the configuration currently in effect.
    applied: Option<SystemTime>,
    pending: Option<PendingChange>,
}

#[derive(Debug)]
struct PendingChange {
    mtime: Option<SystemTime>,
    ready_at: Instant,
}

impl MtimeDebounce {
    /// Start from the mtime that was loaded at startup; that state alone never
    /// triggers a reload.
    pub fn new(initial: Option<SystemTime>) -> Self {
        Self {
            applied: initial,
            pending: None,
        }
    }

    /// Feed the currently observed mtime.
    ///
    /// Returns `true` exactly once, when a changed mtime has stayed stable for
    /// [`WATCH_DEBOUNCE`]. A change back to the applied mtime cancels any
    /// pending reload.
    pub fn observe(&mut self, mtime: Option<SystemTime>, now: Instant) -> bool {
        if mtime == self.applied {
            self.pending = None;
            return false;
        }

        match &mut self.pending {
            Some(pending) if pending.mtime == mtime => {
                if now >= pending.ready_at {
                    self.applied = mtime;
                    self.pending = None;
                    true
                } else {
                    false
                }
            }
            _ => {
                self.pending = Some(PendingChange {
                    mtime,
                    ready_at: now + WATCH_DEBOUNCE,
                });
                false
            }
        }
    }
}

/// Runtime view of the configuration file used by the hotkey thread.
#[derive(Debug)]
pub struct ConfigWatch {
    path: PathBuf,
    debounce: MtimeDebounce,
}

impl ConfigWatch {
    pub fn new(path: PathBuf) -> Self {
        Self {
            debounce: MtimeDebounce::new(config_mtime(&path)),
            path,
        }
    }

    /// Poll the file once; `true` means the caller should reload it now.
    pub fn poll(&mut self) -> bool {
        self.debounce
            .observe(config_mtime(&self.path), Instant::now())
    }

    /// Read the file for a reload, distinguishing absence from unreadability.
    pub fn read(&self) -> RuntimeConfig {
        read_runtime_config(&self.path, |name| std::env::var(name).ok())
    }
}

/// Write the sample document when `path` does not exist yet.
///
/// Returns whether the file was created. An existing file is never touched,
/// which is also why a file deleted while the launcher is running stays
/// deleted.
pub fn ensure_config(path: &Path) -> std::io::Result<bool> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut file) => {
            file.write_all(SAMPLE_CONFIG.as_bytes())?;
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

/// The first-run document: syntax notes and no groups, so installing the
/// launcher never claims a hotkey the user did not ask for.
pub const SAMPLE_CONFIG: &str = r#"{
  "_readme": [
    "kalpa-quick-menu 自定义热键配置",
    "热键语法: 用 + 连接, 大小写不敏感. 修饰键: ctrl / alt / shift / win; 主键: a-z, 0-9, f1-f24, space, tab, enter, escape, backspace, delete, insert, home, end, pageup, pagedown, left, right, up, down.",
    "示例: alt+k, ctrl+shift+f5",
    "groups: 顶层数组, 顺序即速查面板的展示顺序. group.name 可选; group.actions 为动作数组.",
    "action.hotkey: 必填, 全局热键.",
    "action.type: 必填. run 每次触发启动新进程; run-toggle 按 exe 路径识别已运行的程序, 前台时最小化, 否则恢复到前台, 未运行时启动.",
    "action.path: 必填, exe 的绝对路径, 支持 %VAR% 环境变量.",
    "action.args: 可选, 字符串数组, 逐项传递, 不经过 shell.",
    "action.cwd: 可选, 工作目录的绝对路径, 支持 %VAR%; 省略时使用 exe 所在目录.",
    "action.description: 可选, 速查面板中的描述; 省略时使用 exe 文件名.",
    "Alt+Space 与 Alt+K 是系统保留热键, 不能配置; 配置内重复的热键只有第一条生效; 未知字段会被忽略.",
    "保存后约 1 秒内自动生效, 无需重启; 解析失败时保留上一份可用配置. 运行期间删除本文件视为没有自定义热键, 不会重新生成.",
    "此示例不占用任何热键. 在 groups 中添加动作即可启用."
  ],
  "groups": []
}
"#;

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn temp_config_path() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is after the epoch")
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "kalpa-quick-menu-config-test-{}-{nanos}",
                std::process::id()
            ))
            .join("config.json")
    }

    #[test]
    fn a_missing_config_is_created_with_a_readme_and_no_groups() {
        let path = temp_config_path();

        let created = ensure_config(&path).expect("sample config is written");
        assert!(created);

        let text = fs::read_to_string(&path).expect("sample config is readable");
        assert!(text.contains("_readme"));
        let parsed = shortcuts::parse(&text, |_| None);
        assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
        assert!(parsed.groups.is_empty());
        assert_eq!(parsed.actions().count(), 0);

        fs::remove_dir_all(path.parent().expect("config has a parent")).ok();
    }

    #[test]
    fn an_existing_config_is_left_untouched() {
        let path = temp_config_path();
        fs::create_dir_all(path.parent().expect("config has a parent"))
            .expect("test directory is created");
        fs::write(&path, r#"{"groups":[]}"#).expect("existing config is written");

        let created = ensure_config(&path).expect("existing config is accepted");
        assert!(!created);
        assert_eq!(
            fs::read_to_string(&path).expect("existing config is readable"),
            r#"{"groups":[]}"#
        );

        fs::remove_dir_all(path.parent().expect("config has a parent")).ok();
    }

    fn seconds(value: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(value)
    }

    fn after(base: Instant, millis: u64) -> Instant {
        base + Duration::from_millis(millis)
    }

    #[test]
    fn an_unchanged_mtime_never_reloads() {
        let mut debounce = MtimeDebounce::new(Some(seconds(1)));
        let base = Instant::now();

        assert!(!debounce.observe(Some(seconds(1)), base));
        assert!(!debounce.observe(Some(seconds(1)), after(base, 10_000)));
    }

    #[test]
    fn a_changed_mtime_reloads_only_after_the_debounce_window() {
        let mut debounce = MtimeDebounce::new(Some(seconds(1)));
        let base = Instant::now();

        assert!(!debounce.observe(Some(seconds(2)), base));
        assert!(!debounce.observe(Some(seconds(2)), after(base, 700)));
        assert!(debounce.observe(Some(seconds(2)), after(base, 750)));
        // The same settled change is reported once, not on every poll.
        assert!(!debounce.observe(Some(seconds(2)), after(base, 5000)));
    }

    #[test]
    fn a_second_write_restarts_the_debounce_window() {
        let mut debounce = MtimeDebounce::new(Some(seconds(1)));
        let base = Instant::now();

        assert!(!debounce.observe(Some(seconds(2)), base));
        assert!(!debounce.observe(Some(seconds(3)), after(base, 500)));
        // The first change is now old, but the second must still settle.
        assert!(!debounce.observe(Some(seconds(3)), after(base, 800)));
        assert!(debounce.observe(Some(seconds(3)), after(base, 1250)));
    }

    #[test]
    fn changing_back_to_the_applied_mtime_cancels_a_pending_reload() {
        let mut debounce = MtimeDebounce::new(Some(seconds(1)));
        let base = Instant::now();

        assert!(!debounce.observe(Some(seconds(2)), base));
        assert!(!debounce.observe(Some(seconds(1)), after(base, 100)));
        assert!(!debounce.observe(Some(seconds(1)), after(base, 10_000)));
    }

    #[test]
    fn deleting_or_creating_the_file_counts_as_a_change() {
        let base = Instant::now();

        let mut deleted = MtimeDebounce::new(Some(seconds(1)));
        assert!(!deleted.observe(None, base));
        assert!(deleted.observe(None, after(base, 750)));

        let mut created = MtimeDebounce::new(None);
        assert!(!created.observe(Some(seconds(2)), base));
        assert!(created.observe(Some(seconds(2)), after(base, 750)));
    }

    #[test]
    fn a_missing_runtime_config_is_missing_and_not_recreated() {
        let path = temp_config_path();

        assert_eq!(read_runtime_config(&path, |_| None), RuntimeConfig::Missing);
        assert!(!path.exists(), "a runtime read must never create the file");
    }

    #[test]
    fn a_runtime_config_is_parsed_with_its_entries() {
        let path = temp_config_path();
        fs::create_dir_all(path.parent().expect("config has a parent"))
            .expect("test directory is created");
        fs::write(
            &path,
            r#"{"groups":[{"actions":[
                {"hotkey":"alt+x","type":"run","path":"C:\\Tools\\x.exe"}
            ]}]}"#,
        )
        .expect("runtime config is written");

        match read_runtime_config(&path, |_| None) {
            RuntimeConfig::Parsed(parsed) => {
                assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
                assert_eq!(parsed.actions().count(), 1);
                assert!(parsed.can_replace());
            }
            other => panic!("expected a parsed config, got {other:?}"),
        }

        fs::remove_dir_all(path.parent().expect("config has a parent")).ok();
    }

    #[test]
    fn a_malformed_runtime_config_cannot_replace_the_active_one() {
        let path = temp_config_path();
        fs::create_dir_all(path.parent().expect("config has a parent"))
            .expect("test directory is created");
        fs::write(&path, "{ not json").expect("runtime config is written");

        match read_runtime_config(&path, |_| None) {
            RuntimeConfig::Parsed(parsed) => assert!(!parsed.can_replace()),
            other => panic!("expected a parsed-invalid config, got {other:?}"),
        }

        fs::remove_dir_all(path.parent().expect("config has a parent")).ok();
    }

    #[test]
    fn a_runtime_config_deleted_after_it_existed_is_missing() {
        let path = temp_config_path();
        fs::create_dir_all(path.parent().expect("config has a parent"))
            .expect("test directory is created");
        fs::write(&path, r#"{"groups":[]}"#).expect("runtime config is written");
        fs::remove_file(&path).expect("runtime config is deleted");

        assert_eq!(read_runtime_config(&path, |_| None), RuntimeConfig::Missing);
        assert!(!path.exists(), "deleting the config must not recreate it");

        fs::remove_dir_all(path.parent().expect("config has a parent")).ok();
    }

    #[test]
    fn config_mtime_is_none_until_the_file_exists() {
        let path = temp_config_path();
        assert_eq!(config_mtime(&path), None);

        fs::create_dir_all(path.parent().expect("config has a parent"))
            .expect("test directory is created");
        fs::write(&path, r#"{"groups":[]}"#).expect("runtime config is written");
        assert!(config_mtime(&path).is_some());

        fs::remove_dir_all(path.parent().expect("config has a parent")).ok();
    }

    #[test]
    fn a_missing_runtime_config_reloads_to_no_custom_shortcuts() {
        assert_eq!(
            decide_reload(RuntimeConfig::Missing),
            ReloadDecision::Apply(ParsedShortcuts::default())
        );
    }

    #[test]
    fn an_unreadable_runtime_config_keeps_the_previous_configuration() {
        assert_eq!(
            decide_reload(RuntimeConfig::Unreadable("locked".to_string())),
            ReloadDecision::Keep {
                reason: ReloadRejected::Unreadable("locked".to_string())
            }
        );
    }

    #[test]
    fn a_malformed_document_keeps_the_previous_configuration() {
        assert_eq!(
            decide_reload(RuntimeConfig::Parsed(shortcuts::parse(
                "{ not json",
                |_| None
            ))),
            ReloadDecision::Keep {
                reason: ReloadRejected::InvalidDocument
            }
        );
    }

    #[test]
    fn a_document_with_entry_errors_applies_its_valid_actions() {
        let parsed = shortcuts::parse(
            r#"{"groups":[{"actions":[
                {"hotkey":"alt+a","type":"run","path":"relative.exe"},
                {"hotkey":"alt+b","type":"run","path":"C:\\Tools\\b.exe"}
            ]}]}"#,
            |_| None,
        );

        match decide_reload(RuntimeConfig::Parsed(parsed)) {
            ReloadDecision::Apply(parsed) => {
                assert_eq!(parsed.errors.len(), 1);
                assert_eq!(parsed.actions().count(), 1);
            }
            other => panic!("expected the valid entries to apply, got {other:?}"),
        }
    }
}
