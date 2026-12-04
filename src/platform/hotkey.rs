//! Global hotkeys registered with `RegisterHotKey`.
//!
//! `Alt+Space` toggles the launcher and is mandatory; `Alt+K` toggles the
//! read-only reference panel. Every supported custom action from the
//! configuration gets its own id; a registration failure only skips that
//! action. The OS recognizes the chords and posts `WM_HOTKEY` to this thread's
//! queue, so the registration lives on a dedicated thread whose message loop
//! runs while gpui owns the main thread.
//!
//! `MOD_NOREPEAT` gives every chord the "long press fires once" behavior.
//!
//! The message loop also owns a `WM_TIMER` that polls `config.json`'s mtime.
//! When a change settles, the thread unregisters the previous custom ids,
//! registers the new configuration in its place, and reports the fresh
//! reference-panel sections to the UI thread. `Alt+Space` and `Alt+K` are
//! registered once and never touched by a reload.

use std::sync::mpsc;
use std::time::Duration;

use futures::channel::mpsc::UnboundedSender;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_INSERT, VK_LEFT,
    VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, KillTimer, MSG, SetTimer, TranslateMessage, WM_HOTKEY, WM_TIMER,
};

use crate::core::shortcuts::{
    ActionKind, Hotkey, HotkeyKey, REFERENCE_HOTKEY, ReferenceSection, ShortcutAction,
    reference_sections,
};
use crate::platform::config::{self, ConfigWatch, ReloadDecision, ReloadRejected, RuntimeConfig};

/// A message for the launcher thread.
#[derive(Debug, Clone)]
pub enum HotkeyMessage {
    /// `Alt+Space`: show or hide the launcher.
    Toggle,
    /// `Alt+K`: show or hide the read-only reference panel.
    ToggleReference,
    /// A configured `run` action fired.
    Run(ShortcutAction),
    /// The configuration was reloaded; these are the panel sections for the
    /// actions that are now registered.
    Reloaded(Vec<ReferenceSection>),
}

/// Identifier reserved for `Alt+Space`.
const LAUNCHER_HOTKEY_ID: i32 = 1;
/// Identifier reserved for `Alt+K`.
const REFERENCE_HOTKEY_ID: i32 = 2;
/// First identifier used by configured actions. Application-defined hotkey ids
/// must stay below `0xBFFF`.
const CUSTOM_HOTKEY_ID_BASE: i32 = 0x100;
/// Thread timer that polls the configuration file.
const CONFIG_WATCH_TIMER_ID: usize = 1;

struct RegisteredHotkey {
    id: i32,
    action: ShortcutAction,
}

/// Register the mandatory launcher hotkey, the fixed reference-panel hotkey,
/// and every configured action on a dedicated thread, then start its message
/// loop.
///
/// Returns only after the thread reports whether `Alt+Space` registration
/// succeeded, so a failure can terminate the process with a non-zero status.
/// On success the returned actions are exactly the custom actions that
/// registered, in configuration order; the reference panel shows only those.
/// Individual custom action failures are logged and skipped by the thread.
pub fn spawn(
    sender: UnboundedSender<HotkeyMessage>,
    actions: Vec<ShortcutAction>,
) -> Result<Vec<ShortcutAction>, String> {
    let (ready_tx, ready_rx) = mpsc::channel::<Result<Vec<ShortcutAction>, String>>();

    std::thread::Builder::new()
        .name("kalpa-quick-menu-hotkey".to_owned())
        .spawn(move || {
            let config_watch = config::config_path().map(ConfigWatch::new);
            match register(&actions) {
                Ok(registered) => {
                    let actions = registered
                        .iter()
                        .map(|entry| entry.action.clone())
                        .collect();
                    let _ = ready_tx.send(Ok(actions));
                    pump_messages(sender, registered, config_watch);
                }
                Err(error) => {
                    let _ = ready_tx.send(Err(error));
                }
            }
        })
        .map_err(|error| format!("failed to spawn the hotkey thread: {error}"))?;

    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(result) => result,
        Err(error) => Err(format!(
            "the hotkey thread did not report registration: {error}"
        )),
    }
}

fn register(actions: &[ShortcutAction]) -> Result<Vec<RegisteredHotkey>, String> {
    register_system_hotkeys()?;
    Ok(register_custom_hotkeys(actions))
}

/// Register the two fixed hotkeys exactly once. A reload never touches them.
fn register_system_hotkeys() -> Result<(), String> {
    unsafe {
        RegisterHotKey(
            None,
            LAUNCHER_HOTKEY_ID,
            MOD_ALT | MOD_NOREPEAT,
            VK_SPACE.0 as u32,
        )
        .map_err(|error| format!("RegisterHotKey(Alt+Space) failed: {error}"))?;
    }
    log::info!("global Alt+Space hotkey registered");

    // The reference panel is useful but not essential: if another program
    // already owns Alt+K, the launcher must keep working without it.
    match unsafe {
        RegisterHotKey(
            None,
            REFERENCE_HOTKEY_ID,
            modifiers(REFERENCE_HOTKEY),
            virtual_key(REFERENCE_HOTKEY.key),
        )
    } {
        Ok(()) => log::info!("global Alt+K hotkey registered"),
        Err(error) => {
            log::error!("RegisterHotKey(Alt+K) failed: {error}; the reference panel will not open")
        }
    }

    Ok(())
}

fn register_custom_hotkeys(actions: &[ShortcutAction]) -> Vec<RegisteredHotkey> {
    let mut registered = Vec::new();
    for (index, action) in actions.iter().enumerate() {
        // Reserved chords are normally rejected by the parser already; keep
        // the registration layer defensive so a future parser change cannot
        // steal Alt+Space or Alt+K from the launcher.
        if action.hotkey.is_reserved_system_hotkey() {
            log::warn!(
                "shortcut {} is a fixed system hotkey; skipping {}",
                action.hotkey,
                action.description
            );
            continue;
        }

        let id = CUSTOM_HOTKEY_ID_BASE + index as i32;
        match unsafe {
            RegisterHotKey(
                None,
                id,
                modifiers(action.hotkey),
                virtual_key(action.hotkey.key),
            )
        } {
            Ok(()) => {
                log::info!(
                    "registered shortcut {} for {}",
                    action.hotkey,
                    action.description
                );
                registered.push(RegisteredHotkey {
                    id,
                    action: action.clone(),
                });
            }
            Err(error) => log::warn!(
                "could not register shortcut {} for {}: {error}; skipping",
                action.hotkey,
                action.description
            ),
        }
    }
    registered
}

fn modifiers(hotkey: Hotkey) -> HOT_KEY_MODIFIERS {
    let mut modifiers = MOD_NOREPEAT;
    if hotkey.ctrl {
        modifiers |= MOD_CONTROL;
    }
    if hotkey.alt {
        modifiers |= MOD_ALT;
    }
    if hotkey.shift {
        modifiers |= MOD_SHIFT;
    }
    if hotkey.win {
        modifiers |= MOD_WIN;
    }
    modifiers
}

fn virtual_key(key: HotkeyKey) -> u32 {
    match key {
        // ASCII uppercase letters and digits share their Windows virtual-key
        // values.
        HotkeyKey::Letter(character) | HotkeyKey::Digit(character) => character as u32,
        HotkeyKey::Function(number) => 0x70 + u32::from(number) - 1,
        HotkeyKey::Space => VK_SPACE.0 as u32,
        HotkeyKey::Tab => VK_TAB.0 as u32,
        HotkeyKey::Enter => VK_RETURN.0 as u32,
        HotkeyKey::Escape => VK_ESCAPE.0 as u32,
        HotkeyKey::Backspace => VK_BACK.0 as u32,
        HotkeyKey::Delete => VK_DELETE.0 as u32,
        HotkeyKey::Insert => VK_INSERT.0 as u32,
        HotkeyKey::Home => VK_HOME.0 as u32,
        HotkeyKey::End => VK_END.0 as u32,
        HotkeyKey::PageUp => VK_PRIOR.0 as u32,
        HotkeyKey::PageDown => VK_NEXT.0 as u32,
        HotkeyKey::Left => VK_LEFT.0 as u32,
        HotkeyKey::Right => VK_RIGHT.0 as u32,
        HotkeyKey::Up => VK_UP.0 as u32,
        HotkeyKey::Down => VK_DOWN.0 as u32,
    }
}

fn pump_messages(
    sender: UnboundedSender<HotkeyMessage>,
    mut registered: Vec<RegisteredHotkey>,
    mut config_watch: Option<ConfigWatch>,
) {
    let timer_id = config_watch.as_ref().map(|_| unsafe {
        SetTimer(
            None,
            CONFIG_WATCH_TIMER_ID,
            config::WATCH_POLL_INTERVAL.as_millis() as u32,
            None,
        )
    });
    let timer_id = timer_id.filter(|id| *id != 0);
    if config_watch.is_some() && timer_id.is_none() {
        log::warn!("could not start the shortcut config watcher; changes require a restart");
    }

    unsafe {
        let mut message = MSG::default();
        loop {
            let result = GetMessageW(&mut message, None, 0, 0);
            if result.0 == -1 {
                log::error!(
                    "hotkey message loop failed: {}",
                    std::io::Error::last_os_error()
                );
                break;
            }
            if result.0 == 0 {
                break;
            }

            // A thread timer posts WM_TIMER with a null window; handling it
            // before the window dispatch keeps the poll purely ours.
            if message.message == WM_TIMER
                && let Some(id) = timer_id
                && message.wParam.0 == id
            {
                let changed = config_watch.as_mut().is_some_and(ConfigWatch::poll);
                if changed && let Some(watch) = config_watch.as_ref() {
                    reload_config(&sender, &mut registered, watch);
                }
                continue;
            }

            if message.message == WM_HOTKEY {
                let id = message.wParam.0 as i32;
                if id == LAUNCHER_HOTKEY_ID {
                    let _ = sender.unbounded_send(HotkeyMessage::Toggle);
                } else if id == REFERENCE_HOTKEY_ID {
                    let _ = sender.unbounded_send(HotkeyMessage::ToggleReference);
                } else if let Some(entry) = registered.iter().find(|entry| entry.id == id) {
                    match entry.action.kind {
                        // `run` keeps its existing path through the UI thread.
                        ActionKind::Run => {
                            let _ = sender.unbounded_send(HotkeyMessage::Run(entry.action.clone()));
                        }
                        // `run-toggle` needs the activation right that comes with
                        // handling `WM_HOTKEY`, so it runs on this thread.
                        ActionKind::RunToggle => {
                            if let Err(error) = crate::platform::toggle::execute(&entry.action) {
                                log::error!(
                                    "run-toggle shortcut {} failed: {error}",
                                    entry.action.hotkey
                                );
                            }
                        }
                    }
                }
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }

        if let Some(id) = timer_id {
            let _ = KillTimer(None, id);
        }
        let _ = UnregisterHotKey(None, LAUNCHER_HOTKEY_ID);
        let _ = UnregisterHotKey(None, REFERENCE_HOTKEY_ID);
        for entry in &registered {
            let _ = UnregisterHotKey(None, entry.id);
        }
    }
}

/// Apply one settled configuration change.
///
/// A missing file means "no custom hotkeys" and is never recreated. A document
/// that cannot be parsed keeps the previous configuration and hotkeys active;
/// per-entry errors still replace it, dropping only the broken entries.
fn reload_config(
    sender: &UnboundedSender<HotkeyMessage>,
    registered: &mut Vec<RegisteredHotkey>,
    watch: &ConfigWatch,
) {
    let runtime = watch.read();
    let deleted = matches!(runtime, RuntimeConfig::Missing);
    let parsed = match config::decide_reload(runtime) {
        ReloadDecision::Apply(parsed) => parsed,
        ReloadDecision::Keep { reason } => {
            match reason {
                ReloadRejected::Unreadable(error) => log::warn!(
                    "could not read the shortcut config ({error}); keeping the previous shortcuts"
                ),
                ReloadRejected::InvalidDocument => log::warn!(
                    "shortcut config is not a valid document; keeping the previous shortcuts"
                ),
            }
            return;
        }
    };

    for error in &parsed.errors {
        log::warn!("shortcut config {}: {}", error.location, error.message);
    }
    if deleted {
        log::info!("shortcut config deleted; unregistering all custom shortcuts");
    }

    // Unregister every previous custom id before registering the new set, so
    // ids are neither leaked nor duplicated and a hotkey released by the old
    // configuration can be claimed by the new one.
    for entry in registered.drain(..) {
        unsafe {
            let _ = UnregisterHotKey(None, entry.id);
        }
    }

    let actions: Vec<ShortcutAction> = parsed.actions().cloned().collect();
    *registered = register_custom_hotkeys(&actions);

    let hotkeys: Vec<Hotkey> = registered.iter().map(|entry| entry.action.hotkey).collect();
    let sections = reference_sections(&parsed.groups, &hotkeys);
    log::info!(
        "shortcut config reloaded: {} custom shortcut(s) active",
        registered.len()
    );
    let _ = sender.unbounded_send(HotkeyMessage::Reloaded(sections));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_flags_include_norepeat() {
        let hotkey = Hotkey {
            ctrl: true,
            alt: true,
            shift: true,
            win: true,
            key: HotkeyKey::Letter('K'),
        };

        assert_eq!(
            modifiers(hotkey).0,
            (MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_WIN | MOD_NOREPEAT).0
        );
    }

    #[test]
    fn virtual_keys_follow_the_windows_layout() {
        assert_eq!(virtual_key(HotkeyKey::Letter('K')), 0x4B);
        assert_eq!(virtual_key(HotkeyKey::Digit('5')), 0x35);
        assert_eq!(virtual_key(HotkeyKey::Function(1)), 0x70);
        assert_eq!(virtual_key(HotkeyKey::Function(24)), 0x87);
        assert_eq!(virtual_key(HotkeyKey::Space), VK_SPACE.0 as u32);
    }
}
