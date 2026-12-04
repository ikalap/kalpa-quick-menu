//! Global hotkeys registered with `RegisterHotKey`.
//!
//! `Alt+Space` toggles the launcher and is mandatory. Every supported custom
//! action from the configuration gets its own id; a registration failure only
//! skips that action. The OS recognizes the chords and posts `WM_HOTKEY` to
//! this thread's queue, so the registration lives on a dedicated thread whose
//! message loop runs while gpui owns the main thread.
//!
//! `MOD_NOREPEAT` gives every chord the "long press fires once" behavior.

use std::sync::mpsc;
use std::time::Duration;

use futures::channel::mpsc::UnboundedSender;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_INSERT, VK_LEFT,
    VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, TranslateMessage, WM_HOTKEY,
};

use crate::core::shortcuts::{ActionKind, Hotkey, HotkeyKey, ShortcutAction};

/// A message for the launcher thread.
#[derive(Debug, Clone)]
pub enum HotkeyMessage {
    /// `Alt+Space`: show or hide the launcher.
    Toggle,
    /// A configured `run` action fired.
    Run(ShortcutAction),
}

/// Identifier reserved for `Alt+Space`.
const LAUNCHER_HOTKEY_ID: i32 = 1;
/// First identifier used by configured actions. Application-defined hotkey ids
/// must stay below `0xBFFF`.
const CUSTOM_HOTKEY_ID_BASE: i32 = 0x100;

struct RegisteredHotkey {
    id: i32,
    action: ShortcutAction,
}

/// Register the mandatory launcher hotkey plus every configured action on a
/// dedicated thread and start its message loop.
///
/// Returns only after the thread reports whether `Alt+Space` registration
/// succeeded, so a failure can terminate the process with a non-zero status.
/// Individual custom action failures are logged and skipped by the thread.
pub fn spawn(
    sender: UnboundedSender<HotkeyMessage>,
    actions: Vec<ShortcutAction>,
) -> Result<(), String> {
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();

    std::thread::Builder::new()
        .name("kalpa-quick-menu-hotkey".to_owned())
        .spawn(move || match register(&actions) {
            Ok(registered) => {
                let _ = ready_tx.send(Ok(()));
                pump_messages(sender, registered);
            }
            Err(error) => {
                let _ = ready_tx.send(Err(error));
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
    unsafe {
        RegisterHotKey(
            None,
            LAUNCHER_HOTKEY_ID,
            MOD_ALT | MOD_NOREPEAT,
            VK_SPACE.0 as u32,
        )
        .map_err(|error| format!("RegisterHotKey(Alt+Space) failed: {error}"))?;
    }

    let mut registered = Vec::new();
    for (index, action) in actions.iter().enumerate() {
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

    Ok(registered)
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

fn pump_messages(sender: UnboundedSender<HotkeyMessage>, registered: Vec<RegisteredHotkey>) {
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
            if message.message == WM_HOTKEY {
                let id = message.wParam.0 as i32;
                if id == LAUNCHER_HOTKEY_ID {
                    let _ = sender.unbounded_send(HotkeyMessage::Toggle);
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

        let _ = UnregisterHotKey(None, LAUNCHER_HOTKEY_ID);
        for entry in &registered {
            let _ = UnregisterHotKey(None, entry.id);
        }
    }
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
