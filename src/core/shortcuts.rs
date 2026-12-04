//! User-declared shortcut actions loaded from `config.json`.
//!
//! The module is deliberately pure: it parses the JSON text, validates every
//! action, expands `%VAR%` references through an injected resolver, and returns
//! the valid actions together with one error per rejected entry. Nothing here
//! touches gpui, the Windows API, or the process environment directly, so the
//! whole parser is testable with fixed inputs.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// What happens when a shortcut fires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    /// Start a new process every time.
    Run,
    /// Focus, minimize or start the program identified by its executable path.
    RunToggle,
}

/// A parsed, validated shortcut action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutAction {
    pub hotkey: Hotkey,
    pub kind: ActionKind,
    pub path: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub description: String,
}

/// A named or unnamed group of actions, in configuration order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutGroup {
    pub name: Option<String>,
    pub actions: Vec<ShortcutAction>,
}

/// A rejected configuration entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    /// JSON location such as `groups[0].actions[1]`, or `config` for a
    /// document-level problem.
    pub location: String,
    pub message: String,
}

/// The result of parsing one configuration document.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ParsedShortcuts {
    pub groups: Vec<ShortcutGroup>,
    pub errors: Vec<ConfigError>,
}

impl ParsedShortcuts {
    /// Every valid action in configuration order.
    pub fn actions(&self) -> impl Iterator<Item = &ShortcutAction> {
        self.groups.iter().flat_map(|group| &group.actions)
    }

    /// Whether this result may replace the active configuration on a reload.
    ///
    /// A document-level error means the file could not be interpreted at all
    /// (malformed JSON, missing `groups`). Per-entry errors do not: the other
    /// entries remain usable, so the file is still applied.
    pub fn can_replace(&self) -> bool {
        !self
            .errors
            .iter()
            .any(|error| error.location == DOCUMENT_LOCATION)
    }
}

/// JSON location reported for problems with the document as a whole.
pub const DOCUMENT_LOCATION: &str = "config";

/// A visible top-level window owned by a running program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramWindow {
    /// Opaque native window handle. The core only compares and returns it.
    pub handle: isize,
    /// Position in the desktop Z order: lower values are closer to the front.
    pub z_order: u32,
    /// Whether the window is currently minimized.
    pub minimized: bool,
}

/// One running process and the visible top-level windows it owns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningProgram {
    /// Executable image path as reported by the operating system.
    pub image_path: PathBuf,
    /// Visible top-level windows; `z_order` decides the front-to-back order.
    pub windows: Vec<ProgramWindow>,
    /// Whether this process owns the window that currently has the foreground.
    pub foreground: bool,
}

/// What a `run-toggle` press should do with the program it identifies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToggleDecision {
    /// The program is not running; start it like a `run` action.
    Launch,
    /// The program is in the foreground; minimize these visible windows.
    Minimize(Vec<isize>),
    /// The program is in the background; restore and foreground this window.
    Activate(isize),
    /// The program is running without visible windows (for example a tray
    /// application); leave it alone.
    DoNothing,
}

/// Compare executable paths the way `run-toggle` identifies a program:
/// case-insensitively, treating `/` and `\` as the same separator.
pub fn normalize_exe_path(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase()
}

/// Whether two paths identify the same executable for `run-toggle`.
pub fn same_executable(left: &Path, right: &Path) -> bool {
    normalize_exe_path(left) == normalize_exe_path(right)
}

/// Decide what a `run-toggle` press should do.
///
/// Program identity is the executable path only, so a program started from
/// the desktop or another launcher is recognized just the same. When several
/// instances or windows match, activation prefers the frontmost window that
/// is not minimized and falls back to the frontmost minimized window.
pub fn decide_toggle(target: &Path, programs: &[RunningProgram]) -> ToggleDecision {
    let matching: Vec<&RunningProgram> = programs
        .iter()
        .filter(|program| same_executable(&program.image_path, target))
        .collect();

    if matching.is_empty() {
        return ToggleDecision::Launch;
    }

    let windows: Vec<&ProgramWindow> = matching
        .iter()
        .flat_map(|program| &program.windows)
        .collect();
    if windows.is_empty() {
        return ToggleDecision::DoNothing;
    }

    if matching.iter().any(|program| program.foreground) {
        return ToggleDecision::Minimize(windows.iter().map(|window| window.handle).collect());
    }

    let frontmost = windows
        .iter()
        .filter(|window| !window.minimized)
        .min_by_key(|window| window.z_order)
        .or_else(|| windows.iter().min_by_key(|window| window.z_order))
        .expect("at least one window is present");

    ToggleDecision::Activate(frontmost.handle)
}

/// One row of the read-only shortcut reference panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceRow {
    pub hotkey: Hotkey,
    pub description: String,
}

/// One section of the read-only shortcut reference panel, in display order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceSection {
    /// `None` for a configured group without a `name`; the panel renders the
    /// rows without a heading.
    pub title: Option<String>,
    pub rows: Vec<ReferenceRow>,
}

/// Heading of the section that always lists the fixed system hotkeys.
pub const SYSTEM_HOTKEY_SECTION_TITLE: &str = "系统热键";

/// Build the read-only reference panel.
///
/// The fixed system hotkeys come first. Configuration groups follow in
/// declaration order, and within a group the actions keep their declaration
/// order. Only actions whose hotkey actually registered are shown; a group
/// left without any registered action is hidden entirely.
pub fn reference_sections(
    groups: &[ShortcutGroup],
    registered: &[Hotkey],
) -> Vec<ReferenceSection> {
    let registered: HashSet<Hotkey> = registered.iter().copied().collect();

    let mut sections = vec![ReferenceSection {
        title: Some(SYSTEM_HOTKEY_SECTION_TITLE.to_string()),
        rows: vec![
            ReferenceRow {
                hotkey: LAUNCHER_HOTKEY,
                description: "启动器".to_string(),
            },
            ReferenceRow {
                hotkey: REFERENCE_HOTKEY,
                description: "速查面板".to_string(),
            },
        ],
    }];

    sections.extend(groups.iter().filter_map(|group| {
        let rows: Vec<ReferenceRow> = group
            .actions
            .iter()
            .filter(|action| registered.contains(&action.hotkey))
            .map(|action| ReferenceRow {
                hotkey: action.hotkey,
                description: action.description.clone(),
            })
            .collect();

        if rows.is_empty() {
            None
        } else {
            Some(ReferenceSection {
                title: group.name.clone(),
                rows,
            })
        }
    }));

    sections
}

/// Keys a shortcut may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotkeyKey {
    /// `A`–`Z`, stored uppercase.
    Letter(char),
    /// `0`–`9`.
    Digit(char),
    /// `F1`–`F24`.
    Function(u8),
    Space,
    Tab,
    Enter,
    Escape,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Left,
    Right,
    Up,
    Down,
}

/// A normalized global hotkey chord.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub key: HotkeyKey,
}

/// `Alt+Space` belongs to the launcher itself.
pub const LAUNCHER_HOTKEY: Hotkey = Hotkey {
    ctrl: false,
    alt: true,
    shift: false,
    win: false,
    key: HotkeyKey::Space,
};

/// `Alt+K` belongs to the (future) shortcut reference panel.
pub const REFERENCE_HOTKEY: Hotkey = Hotkey {
    ctrl: false,
    alt: true,
    shift: false,
    win: false,
    key: HotkeyKey::Letter('K'),
};

impl Hotkey {
    /// Parse a `+`-separated, case-insensitive chord such as `alt+k`,
    /// `Ctrl+Shift+F5`, or `win+space`.
    ///
    /// Modifier order does not matter. Exactly one non-modifier key is
    /// required; a modifier is not mandatory, so `f5` is a valid chord.
    pub fn parse(input: &str) -> Result<Self, String> {
        let mut ctrl = false;
        let mut alt = false;
        let mut shift = false;
        let mut win = false;
        let mut key: Option<HotkeyKey> = None;

        for token in input.split('+') {
            let token = token.trim();
            if token.is_empty() {
                return Err(format!("hotkey {input:?} contains an empty component"));
            }

            match token.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => ctrl = true,
                "alt" => alt = true,
                "shift" => shift = true,
                "win" | "windows" | "super" | "meta" => win = true,
                name => {
                    let parsed = parse_key(name)
                        .ok_or_else(|| format!("unknown key {name:?} in hotkey {input:?}"))?;
                    if key.replace(parsed).is_some() {
                        return Err(format!("hotkey {input:?} has more than one key"));
                    }
                }
            }
        }

        let key = key.ok_or_else(|| format!("hotkey {input:?} needs a non-modifier key"))?;
        Ok(Self {
            ctrl,
            alt,
            shift,
            win,
            key,
        })
    }

    /// Whether this chord is reserved by the launcher and cannot be used by a
    /// custom action.
    pub fn is_reserved_system_hotkey(&self) -> bool {
        *self == LAUNCHER_HOTKEY || *self == REFERENCE_HOTKEY
    }
}

fn parse_key(name: &str) -> Option<HotkeyKey> {
    let mut chars = name.chars();
    if let (Some(character), None) = (chars.next(), chars.next()) {
        if character.is_ascii_alphabetic() {
            return Some(HotkeyKey::Letter(character.to_ascii_uppercase()));
        }
        if character.is_ascii_digit() {
            return Some(HotkeyKey::Digit(character));
        }
    }

    if let Some(number) = name.strip_prefix('f')
        && let Ok(number) = number.parse::<u8>()
        && (1..=24).contains(&number)
    {
        return Some(HotkeyKey::Function(number));
    }

    match name {
        "space" => Some(HotkeyKey::Space),
        "tab" => Some(HotkeyKey::Tab),
        "enter" | "return" => Some(HotkeyKey::Enter),
        "escape" | "esc" => Some(HotkeyKey::Escape),
        "backspace" => Some(HotkeyKey::Backspace),
        "delete" | "del" => Some(HotkeyKey::Delete),
        "insert" | "ins" => Some(HotkeyKey::Insert),
        "home" => Some(HotkeyKey::Home),
        "end" => Some(HotkeyKey::End),
        "pageup" | "pgup" => Some(HotkeyKey::PageUp),
        "pagedown" | "pgdn" => Some(HotkeyKey::PageDown),
        "left" => Some(HotkeyKey::Left),
        "right" => Some(HotkeyKey::Right),
        "up" => Some(HotkeyKey::Up),
        "down" => Some(HotkeyKey::Down),
        _ => None,
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        for (enabled, label) in [
            (self.ctrl, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
            (self.win, "Win"),
        ] {
            if enabled {
                if !first {
                    formatter.write_str("+")?;
                }
                formatter.write_str(label)?;
                first = false;
            }
        }
        if !first {
            formatter.write_str("+")?;
        }
        formatter.write_str(&key_name(self.key))
    }
}

fn key_name(key: HotkeyKey) -> String {
    match key {
        HotkeyKey::Letter(character) | HotkeyKey::Digit(character) => character.to_string(),
        HotkeyKey::Function(number) => format!("F{number}"),
        HotkeyKey::Space => "Space".to_string(),
        HotkeyKey::Tab => "Tab".to_string(),
        HotkeyKey::Enter => "Enter".to_string(),
        HotkeyKey::Escape => "Escape".to_string(),
        HotkeyKey::Backspace => "Backspace".to_string(),
        HotkeyKey::Delete => "Delete".to_string(),
        HotkeyKey::Insert => "Insert".to_string(),
        HotkeyKey::Home => "Home".to_string(),
        HotkeyKey::End => "End".to_string(),
        HotkeyKey::PageUp => "PageUp".to_string(),
        HotkeyKey::PageDown => "PageDown".to_string(),
        HotkeyKey::Left => "Left".to_string(),
        HotkeyKey::Right => "Right".to_string(),
        HotkeyKey::Up => "Up".to_string(),
        HotkeyKey::Down => "Down".to_string(),
    }
}

/// Parse and validate a configuration document.
///
/// `resolve_env` maps a variable name from `%NAME%` to its value. Unknown
/// variables are left in place, which normally makes the path relative and
/// therefore rejected. Every malformed action is reported in `errors` without
/// preventing the remaining actions from being parsed.
pub fn parse(input: &str, resolve_env: impl Fn(&str) -> Option<String>) -> ParsedShortcuts {
    let mut parsed = ParsedShortcuts::default();

    let document: Value = match serde_json::from_str(input) {
        Ok(document) => document,
        Err(error) => {
            parsed.errors.push(ConfigError {
                location: DOCUMENT_LOCATION.to_string(),
                message: format!("invalid JSON: {error}"),
            });
            return parsed;
        }
    };

    let Some(groups) = document.get("groups") else {
        parsed.errors.push(ConfigError {
            location: DOCUMENT_LOCATION.to_string(),
            message: "missing \"groups\" array".to_string(),
        });
        return parsed;
    };
    let Some(groups) = groups.as_array() else {
        parsed.errors.push(ConfigError {
            location: DOCUMENT_LOCATION.to_string(),
            message: "\"groups\" must be an array".to_string(),
        });
        return parsed;
    };

    let mut seen: HashMap<Hotkey, String> = HashMap::new();

    for (group_index, group) in groups.iter().enumerate() {
        let group_location = format!("groups[{group_index}]");
        let Some(group) = group.as_object() else {
            parsed.errors.push(ConfigError {
                location: group_location,
                message: "group must be an object".to_string(),
            });
            continue;
        };

        let name = match group.get("name") {
            None | Some(Value::Null) => None,
            Some(Value::String(name)) if name.trim().is_empty() => None,
            Some(Value::String(name)) => Some(name.clone()),
            Some(_) => {
                parsed.errors.push(ConfigError {
                    location: format!("{group_location}.name"),
                    message: "\"name\" must be a string".to_string(),
                });
                None
            }
        };

        let actions: &[Value] = match group.get("actions") {
            Some(Value::Array(actions)) => actions,
            None | Some(Value::Null) => {
                parsed.errors.push(ConfigError {
                    location: format!("{group_location}.actions"),
                    message: "missing \"actions\" array".to_string(),
                });
                &[]
            }
            Some(_) => {
                parsed.errors.push(ConfigError {
                    location: format!("{group_location}.actions"),
                    message: "\"actions\" must be an array".to_string(),
                });
                &[]
            }
        };

        let mut parsed_group = ShortcutGroup {
            name,
            actions: Vec::new(),
        };

        for (action_index, action) in actions.iter().enumerate() {
            let location = format!("{group_location}.actions[{action_index}]");
            match parse_action(action, &resolve_env) {
                Ok(action) if action.hotkey.is_reserved_system_hotkey() => {
                    parsed.errors.push(ConfigError {
                        location,
                        message: format!(
                            "{} is reserved by the system and cannot be configured",
                            action.hotkey
                        ),
                    });
                }
                Ok(action) => {
                    if let Some(previous) = seen.get(&action.hotkey) {
                        parsed.errors.push(ConfigError {
                            location,
                            message: format!(
                                "duplicate hotkey {} (first used at {previous})",
                                action.hotkey
                            ),
                        });
                        continue;
                    }
                    seen.insert(action.hotkey, location);
                    parsed_group.actions.push(action);
                }
                Err(message) => parsed.errors.push(ConfigError { location, message }),
            }
        }

        parsed.groups.push(parsed_group);
    }

    parsed
}

fn parse_action(
    value: &Value,
    resolve_env: &impl Fn(&str) -> Option<String>,
) -> Result<ShortcutAction, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "action must be an object".to_string())?;

    let hotkey_text = required_string(object, "hotkey")?;
    let hotkey = Hotkey::parse(&hotkey_text)
        .map_err(|error| format!("invalid hotkey {hotkey_text:?}: {error}"))?;

    let kind_text = required_string(object, "type")?;
    let kind = match kind_text.as_str() {
        "run" => ActionKind::Run,
        "run-toggle" => ActionKind::RunToggle,
        other => {
            return Err(format!(
                "unknown action type {other:?} (expected \"run\" or \"run-toggle\")"
            ));
        }
    };

    let path_text = required_string(object, "path")?;
    let expanded_path = expand_env(&path_text, resolve_env);
    let path = PathBuf::from(&expanded_path);
    if !is_absolute(&path) {
        return Err(format!(
            "path is not absolute after expansion: {expanded_path:?}"
        ));
    }
    let file_name = path
        .file_name()
        .ok_or_else(|| format!("path has no file name: {expanded_path:?}"))?
        .to_string_lossy()
        .into_owned();

    let cwd = match optional_string(object, "cwd")? {
        Some(cwd_text) => {
            let expanded_cwd = expand_env(&cwd_text, resolve_env);
            let cwd = PathBuf::from(&expanded_cwd);
            if !is_absolute(&cwd) {
                return Err(format!(
                    "cwd is not absolute after expansion: {expanded_cwd:?}"
                ));
            }
            cwd
        }
        None => path
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| format!("path has no parent directory: {expanded_path:?}"))?,
    };

    let args = match object.get("args") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "\"args\" must be an array of strings".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => return Err("\"args\" must be an array of strings".to_string()),
    };

    let description = match optional_string(object, "description")? {
        Some(description) if !description.trim().is_empty() => description,
        _ => file_name,
    };

    Ok(ShortcutAction {
        hotkey,
        kind,
        path,
        args,
        cwd,
        description,
    })
}

fn required_string(object: &serde_json::Map<String, Value>, field: &str) -> Result<String, String> {
    match object.get(field) {
        Some(Value::String(value)) if !value.trim().is_empty() => Ok(value.clone()),
        Some(Value::String(_)) => Err(format!("\"{field}\" must not be empty")),
        Some(_) => Err(format!("\"{field}\" must be a string")),
        None => Err(format!("missing \"{field}\"")),
    }
}

fn optional_string(
    object: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<Option<String>, String> {
    match object.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(format!("\"{field}\" must be a string")),
    }
}

/// Expand every `%NAME%` reference through `resolve_env`.
///
/// Unknown or empty names are preserved verbatim, as is a lone `%`.
pub fn expand_env(input: &str, resolve_env: impl Fn(&str) -> Option<String>) -> String {
    let mut output = String::with_capacity(input.len());
    let mut remaining = input;

    while let Some(open) = remaining.find('%') {
        output.push_str(&remaining[..open]);
        let after_open = &remaining[open + 1..];
        match after_open.find('%') {
            Some(close) => {
                let name = &after_open[..close];
                match resolve_env(name) {
                    Some(value) if !name.is_empty() => output.push_str(&value),
                    _ => {
                        output.push('%');
                        output.push_str(name);
                        output.push('%');
                    }
                }
                remaining = &after_open[close + 1..];
            }
            None => {
                output.push('%');
                remaining = after_open;
            }
        }
    }

    output.push_str(remaining);
    output
}

fn is_absolute(path: &Path) -> bool {
    path.is_absolute()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(name: &str) -> Option<String> {
        match name {
            "TOOLS" => Some(r"C:\Tools".to_string()),
            "WORK" => Some(r"C:\Work".to_string()),
            _ => None,
        }
    }

    fn parse_config(input: &str) -> ParsedShortcuts {
        parse(input, env)
    }

    fn action(hotkey: &str, description: &str) -> ShortcutAction {
        ShortcutAction {
            hotkey: Hotkey::parse(hotkey).expect("test hotkey is valid"),
            kind: ActionKind::Run,
            path: PathBuf::from(format!(r"C:\Tools\{description}.exe")),
            args: Vec::new(),
            cwd: PathBuf::from(r"C:\Tools"),
            description: description.to_string(),
        }
    }

    fn group(name: Option<&str>, actions: Vec<ShortcutAction>) -> ShortcutGroup {
        ShortcutGroup {
            name: name.map(str::to_owned),
            actions,
        }
    }

    fn row(hotkey: Hotkey, description: &str) -> ReferenceRow {
        ReferenceRow {
            hotkey,
            description: description.to_string(),
        }
    }

    #[test]
    fn reference_panel_lists_system_hotkeys_then_registered_actions_in_config_order() {
        let first = action("alt+1", "First");
        let skipped = action("alt+2", "Skipped");
        let second = action("alt+3", "Second");
        let groups = vec![
            group(Some("Editors"), vec![first.clone(), skipped]),
            group(None, vec![second.clone()]),
        ];
        // Registration order is deliberately different from configuration
        // order; the panel follows the configuration.
        let registered = vec![second.hotkey, first.hotkey];

        let sections = reference_sections(&groups, &registered);

        assert_eq!(sections.len(), 3);
        assert_eq!(sections[0].title.as_deref(), Some("系统热键"));
        assert_eq!(
            sections[0].rows,
            vec![
                row(LAUNCHER_HOTKEY, "启动器"),
                row(REFERENCE_HOTKEY, "速查面板"),
            ]
        );
        assert_eq!(sections[1].title.as_deref(), Some("Editors"));
        assert_eq!(sections[1].rows, vec![row(first.hotkey, "First")]);
        assert_eq!(sections[2].title, None);
        assert_eq!(sections[2].rows, vec![row(second.hotkey, "Second")]);
    }

    #[test]
    fn reference_panel_hides_groups_without_registered_actions() {
        let groups = vec![
            group(Some("Empty"), Vec::new()),
            group(Some("Nothing registered"), vec![action("alt+2", "Skipped")]),
            group(None, vec![action("alt+3", "Shown")]),
        ];
        let registered = vec![Hotkey::parse("alt+3").unwrap()];

        let sections = reference_sections(&groups, &registered);

        assert_eq!(sections.len(), 2);
        assert_eq!(sections[1].title, None);
        assert_eq!(sections[1].rows.len(), 1);
        assert_eq!(sections[1].rows[0].description, "Shown");
    }

    #[test]
    fn reference_panel_without_registered_actions_only_shows_system_hotkeys() {
        let sections = reference_sections(&[], &[]);

        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].title.as_deref(), Some("系统热键"));
        assert_eq!(sections[0].rows.len(), 2);
    }

    #[test]
    fn parses_a_valid_configuration_in_declaration_order() {
        let parsed = parse_config(
            r#"{
                "_readme": ["ignored"],
                "unknown": 1,
                "groups": [
                    {
                        "name": "Editors",
                        "actions": [
                            {
                                "hotkey": "alt+n",
                                "type": "run",
                                "path": "%TOOLS%\\notepad.exe",
                                "args": ["a b", "c"],
                                "cwd": "%WORK%",
                                "description": "Notepad",
                                "extra": true
                            },
                            {
                                "hotkey": "CTRL+SHIFT+F5",
                                "type": "run-toggle",
                                "path": "C:\\Tools\\other.exe"
                            }
                        ]
                    },
                    {
                        "actions": [
                            {
                                "hotkey": "shift+win+space",
                                "type": "run",
                                "path": "C:\\Windows\\system32\\calc.exe"
                            }
                        ]
                    },
                    { "name": "Empty", "actions": [] }
                ]
            }"#,
        );

        assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
        assert_eq!(parsed.groups.len(), 3);
        assert_eq!(parsed.groups[0].name.as_deref(), Some("Editors"));
        assert_eq!(parsed.groups[1].name, None);
        assert_eq!(parsed.groups[2].name.as_deref(), Some("Empty"));
        assert_eq!(parsed.groups[1].actions.len(), 1);
        assert!(parsed.groups[2].actions.is_empty());

        let first = &parsed.groups[0].actions[0];
        assert_eq!(first.hotkey.to_string(), "Alt+N");
        assert_eq!(first.kind, ActionKind::Run);
        assert_eq!(first.path, PathBuf::from(r"C:\Tools\notepad.exe"));
        assert_eq!(first.args, vec!["a b", "c"]);
        assert_eq!(first.cwd, PathBuf::from(r"C:\Work"));
        assert_eq!(first.description, "Notepad");

        let toggle = &parsed.groups[0].actions[1];
        assert_eq!(toggle.kind, ActionKind::RunToggle);
        assert_eq!(toggle.args, Vec::<String>::new());
        assert_eq!(toggle.cwd, PathBuf::from(r"C:\Tools"));
        assert_eq!(toggle.description, "other.exe");

        let unnamed = &parsed.groups[1].actions[0];
        assert_eq!(unnamed.cwd, PathBuf::from(r"C:\Windows\system32"));
        assert_eq!(unnamed.description, "calc.exe");
    }

    #[test]
    fn hotkey_syntax_is_case_insensitive_and_modifier_order_independent() {
        assert_eq!(
            Hotkey::parse("alt+k").unwrap(),
            Hotkey {
                ctrl: false,
                alt: true,
                shift: false,
                win: false,
                key: HotkeyKey::Letter('K'),
            }
        );
        assert_eq!(
            Hotkey::parse("shift+CTRL+f5").unwrap(),
            Hotkey {
                ctrl: true,
                alt: false,
                shift: true,
                win: false,
                key: HotkeyKey::Function(5),
            }
        );
        assert_eq!(Hotkey::parse("ALT+K").unwrap(), REFERENCE_HOTKEY);
    }

    #[test]
    fn invalid_hotkeys_are_rejected() {
        for input in ["", "alt+", "+k", "alt+ctrl", "alt+nope", "alt+k+j", "alt+"] {
            assert!(
                Hotkey::parse(input).is_err(),
                "{input:?} should be rejected"
            );
        }
    }

    #[test]
    fn environment_variables_expand_in_path_and_cwd() {
        let parsed = parse_config(
            r#"{"groups":[{"actions":[{
                "hotkey":"alt+p",
                "type":"run",
                "path":"%TOOLS%\\bin\\app.exe",
                "cwd":"%WORK%"
            }]}]}"#,
        );

        assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
        let action = &parsed.groups[0].actions[0];
        assert_eq!(action.path, PathBuf::from(r"C:\Tools\bin\app.exe"));
        assert_eq!(action.cwd, PathBuf::from(r"C:\Work"));
    }

    #[test]
    fn unresolvable_or_relative_paths_are_rejected_per_entry() {
        let parsed = parse_config(
            r#"{"groups":[{"actions":[
                {"hotkey":"alt+a","type":"run","path":"%MISSING%\\app.exe"},
                {"hotkey":"alt+b","type":"run","path":"relative\\app.exe"},
                {"hotkey":"alt+c","type":"run","path":"C:\\Tools\\app.exe","cwd":"relative"}
            ]}]}"#,
        );

        assert_eq!(parsed.errors.len(), 3, "{:?}", parsed.errors);
        assert!(parsed.groups[0].actions.is_empty());
    }

    #[test]
    fn missing_required_fields_reject_only_that_action() {
        let parsed = parse_config(
            r#"{"groups":[{"actions":[
                {"type":"run","path":"C:\\Tools\\a.exe"},
                {"hotkey":"alt+b","path":"C:\\Tools\\b.exe"},
                {"hotkey":"alt+c","type":"run"},
                {"hotkey":"alt+d","type":"launch","path":"C:\\Tools\\d.exe"},
                {"hotkey":"alt+e","type":"run","path":"C:\\Tools\\e.exe","args":"not-an-array"},
                {"hotkey":"alt+f","type":"run","path":"C:\\Tools\\f.exe"}
            ]}]}"#,
        );

        assert_eq!(parsed.errors.len(), 5, "{:?}", parsed.errors);
        assert_eq!(parsed.groups[0].actions.len(), 1);
        assert_eq!(
            parsed.groups[0].actions[0].path,
            PathBuf::from(r"C:\Tools\f.exe")
        );
    }

    #[test]
    fn duplicate_hotkeys_keep_the_first_action() {
        let parsed = parse_config(
            r#"{"groups":[{"actions":[
                {"hotkey":"alt+m","type":"run","path":"C:\\Tools\\first.exe"},
                {"hotkey":"ALT+M","type":"run","path":"C:\\Tools\\second.exe"}
            ]}]}"#,
        );

        assert_eq!(parsed.errors.len(), 1, "{:?}", parsed.errors);
        assert_eq!(parsed.groups[0].actions.len(), 1);
        assert_eq!(
            parsed.groups[0].actions[0].path,
            PathBuf::from(r"C:\Tools\first.exe")
        );
    }

    #[test]
    fn reserved_system_hotkeys_are_rejected() {
        let parsed = parse_config(
            r#"{"groups":[{"actions":[
                {"hotkey":"alt+space","type":"run","path":"C:\\Tools\\a.exe"},
                {"hotkey":"alt+k","type":"run","path":"C:\\Tools\\b.exe"},
                {"hotkey":"alt+j","type":"run","path":"C:\\Tools\\c.exe"}
            ]}]}"#,
        );

        assert_eq!(parsed.errors.len(), 2, "{:?}", parsed.errors);
        assert_eq!(parsed.groups[0].actions.len(), 1);
        assert_eq!(
            parsed.groups[0].actions[0].hotkey,
            Hotkey {
                ctrl: false,
                alt: true,
                shift: false,
                win: false,
                key: HotkeyKey::Letter('J'),
            }
        );
    }

    #[test]
    fn malformed_json_reports_one_error_and_no_actions() {
        let parsed = parse_config("{ not json");
        assert_eq!(parsed.errors.len(), 1);
        assert!(parsed.actions().next().is_none());
    }

    #[test]
    fn a_valid_document_can_replace_the_active_configuration() {
        assert!(parse_config(r#"{"groups":[]}"#).can_replace());
        assert!(
            parse_config(
                r#"{"groups":[{"actions":[
                    {"hotkey":"alt+x","type":"run","path":"C:\\Tools\\x.exe"}
                ]}]}"#
            )
            .can_replace()
        );
    }

    #[test]
    fn a_document_without_a_usable_groups_array_cannot_replace_the_configuration() {
        for input in ["{ not json", "{}", r#"{"groups":"nope"}"#] {
            let parsed = parse_config(input);
            assert!(
                !parsed.can_replace(),
                "{input:?} must not replace the active configuration: {:?}",
                parsed.errors
            );
        }
    }

    #[test]
    fn per_entry_errors_still_allow_replacement() {
        // Editing one action badly must not freeze the hotkeys that still
        // parse; only an unusable document keeps the previous configuration.
        let parsed = parse_config(
            r#"{"groups":[{"actions":[
                {"hotkey":"alt+a","type":"run","path":"relative.exe"},
                {"hotkey":"alt+b","type":"run","path":"C:\\Tools\\b.exe"}
            ]}]}"#,
        );

        assert_eq!(parsed.errors.len(), 1, "{:?}", parsed.errors);
        assert_eq!(parsed.actions().count(), 1);
        assert!(parsed.can_replace());
    }

    #[test]
    fn malformed_groups_do_not_stop_later_actions() {
        let parsed = parse_config(
            r#"{"groups":[
                "not-an-object",
                {"name":"Good","actions":[
                    {"hotkey":"alt+g","type":"run","path":"C:\\Tools\\g.exe"}
                ]}
            ]}"#,
        );

        assert_eq!(parsed.errors.len(), 1, "{:?}", parsed.errors);
        assert_eq!(parsed.actions().count(), 1);
    }

    #[test]
    fn expand_env_leaves_unknown_variables_in_place() {
        assert_eq!(expand_env(r"%TOOLS%\app.exe", env), r"C:\Tools\app.exe");
        assert_eq!(expand_env(r"%UNKNOWN%\app.exe", env), r"%UNKNOWN%\app.exe");
        assert_eq!(expand_env("100%%", env), "100%%");
    }

    #[test]
    fn absolute_check_is_windows_aware() {
        assert!(is_absolute(Path::new(r"C:\Tools\app.exe")));
        assert!(!is_absolute(Path::new(r"Tools\app.exe")));
    }

    fn window(handle: isize, z_order: u32, minimized: bool) -> ProgramWindow {
        ProgramWindow {
            handle,
            z_order,
            minimized,
        }
    }

    fn running(path: &str, foreground: bool, windows: Vec<ProgramWindow>) -> RunningProgram {
        RunningProgram {
            image_path: PathBuf::from(path),
            windows,
            foreground,
        }
    }

    #[test]
    fn run_toggle_launches_a_program_that_is_not_running() {
        let target = Path::new(r"C:\Tools\app.exe");

        assert_eq!(decide_toggle(target, &[]), ToggleDecision::Launch);

        let unrelated = running(r"C:\Tools\other.exe", true, vec![window(1, 0, false)]);
        assert_eq!(decide_toggle(target, &[unrelated]), ToggleDecision::Launch);
    }

    #[test]
    fn run_toggle_minimizes_every_visible_window_when_the_program_is_in_front() {
        let target = Path::new(r"C:\Tools\app.exe");
        let programs = vec![
            running(
                r"C:\Tools\app.exe",
                true,
                vec![window(10, 0, false), window(11, 1, false)],
            ),
            running(r"C:\Tools\app.exe", false, vec![window(12, 2, true)]),
            running(r"C:\Tools\other.exe", true, vec![window(99, 3, false)]),
        ];

        assert_eq!(
            decide_toggle(target, &programs),
            ToggleDecision::Minimize(vec![10, 11, 12])
        );
    }

    #[test]
    fn run_toggle_activates_the_frontmost_window_when_the_program_is_in_the_background() {
        let target = Path::new(r"C:\Tools\app.exe");
        let programs = vec![
            running(
                r"C:\Tools\app.exe",
                false,
                vec![window(20, 5, false), window(21, 2, false)],
            ),
            running(r"C:\Tools\app.exe", false, vec![window(22, 7, false)]),
            running(r"C:\Tools\other.exe", true, vec![window(99, 0, false)]),
        ];

        assert_eq!(
            decide_toggle(target, &programs),
            ToggleDecision::Activate(21)
        );
    }

    #[test]
    fn run_toggle_restores_a_minimized_program() {
        let target = Path::new(r"C:\Tools\app.exe");
        let programs = vec![running(
            r"C:\Tools\app.exe",
            false,
            vec![window(30, 1, true)],
        )];

        assert_eq!(
            decide_toggle(target, &programs),
            ToggleDecision::Activate(30)
        );
    }

    #[test]
    fn run_toggle_prefers_a_visible_window_over_a_minimized_one() {
        let target = Path::new(r"C:\Tools\app.exe");
        let programs = vec![running(
            r"C:\Tools\app.exe",
            false,
            vec![window(40, 0, true), window(41, 3, false)],
        )];

        assert_eq!(
            decide_toggle(target, &programs),
            ToggleDecision::Activate(41)
        );
    }

    #[test]
    fn run_toggle_does_nothing_when_the_process_has_no_visible_windows() {
        let target = Path::new(r"C:\Tools\app.exe");
        let tray = running(r"C:\Tools\app.exe", false, Vec::new());

        assert_eq!(decide_toggle(target, &[tray]), ToggleDecision::DoNothing);
    }

    #[test]
    fn executable_paths_are_compared_case_insensitively_and_across_separators() {
        assert_eq!(
            normalize_exe_path(Path::new(r"C:\Tools\App.EXE")),
            r"c:\tools\app.exe"
        );
        assert_eq!(
            normalize_exe_path(Path::new("C:/Tools/App.exe")),
            r"c:\tools\app.exe"
        );
        assert!(same_executable(
            Path::new("C:/Tools/App.exe"),
            Path::new(r"c:\tools\app.EXE")
        ));
        assert!(!same_executable(
            Path::new(r"C:\Tools\app.exe"),
            Path::new(r"C:\Tools\other.exe")
        ));
    }

    #[test]
    fn run_toggle_recognizes_a_program_started_outside_the_launcher_by_path() {
        let target = Path::new("C:/Tools/App.exe");
        let from_desktop = running(r"c:\TOOLS\app.EXE", false, vec![window(50, 4, false)]);

        assert_eq!(
            decide_toggle(target, &[from_desktop]),
            ToggleDecision::Activate(50)
        );
    }
}
