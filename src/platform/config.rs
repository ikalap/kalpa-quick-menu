//! Location and lifecycle of the user's shortcut configuration file.
//!
//! The file lives at `%LOCALAPPDATA%\kalpa-quick-menu\config.json`. On the
//! first start the directory is created and a commented-by-convention sample
//! document is written; later starts never overwrite an existing file.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::core::shortcuts::{self, ActionKind, ParsedShortcuts};

const CONFIG_DIR: &str = "kalpa-quick-menu";
const CONFIG_FILE: &str = "config.json";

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

    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) => {
            log::warn!(
                "could not read the shortcut config at {}: {error}",
                path.display()
            );
            return ParsedShortcuts::default();
        }
    };

    let parsed = shortcuts::parse(&text, |name| std::env::var(name).ok());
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
}
