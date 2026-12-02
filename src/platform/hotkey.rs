//! Global Win+Space hook thread.
//!
//! Win+Space cannot be registered with `RegisterHotKey` because the system IME
//! already owns it (error 1409). A `WH_KEYBOARD_LL` hook gives the launcher
//! first look at every key, so it can recognize the chord and swallow the parts
//! that would otherwise open the Start menu or change the keyboard layout.

use std::cell::RefCell;
use std::sync::mpsc;
use std::time::Duration;

use futures::channel::mpsc::UnboundedSender;
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, KBDLLHOOKSTRUCT, MSG, SetWindowsHookExW,
    TranslateMessage, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};
use windows::core::PCWSTR;

use crate::core::hotkey::{HotkeyRecognizer, Key, KeyEvent, Modifiers, Outcome, Phase};

#[derive(Debug, Clone, Copy)]
pub enum HotkeyMessage {
    Toggle,
}

struct HookContext {
    sender: UnboundedSender<HotkeyMessage>,
    recognizer: HotkeyRecognizer,
}

thread_local! {
    static HOOK: RefCell<Option<HookContext>> = const { RefCell::new(None) };
}

/// Install the hook on a dedicated thread and start its message loop.
///
/// Returns only after the thread reports whether installation succeeded, so a
/// failure can terminate the process with a non-zero status.
pub fn spawn(sender: UnboundedSender<HotkeyMessage>) -> Result<(), String> {
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();

    std::thread::Builder::new()
        .name("kalpa-quick-menu-hotkey".to_owned())
        .spawn(move || match install(sender) {
            Ok(()) => {
                let _ = ready_tx.send(Ok(()));
                pump_messages();
            }
            Err(error) => {
                let _ = ready_tx.send(Err(error));
            }
        })
        .map_err(|error| format!("failed to spawn the hotkey thread: {error}"))?;

    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(result) => result,
        Err(error) => Err(format!(
            "the hotkey thread did not report installation: {error}"
        )),
    }
}

fn install(sender: UnboundedSender<HotkeyMessage>) -> Result<(), String> {
    unsafe {
        let module = GetModuleHandleW(PCWSTR::null())
            .map_err(|error| format!("GetModuleHandleW failed: {error}"))?;

        HOOK.with(|slot| {
            *slot.borrow_mut() = Some(HookContext {
                sender,
                recognizer: HotkeyRecognizer::new(),
            });
        });

        let _hook = SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(keyboard_hook),
            Some(HINSTANCE(module.0)),
            0,
        )
        .map_err(|error| format!("SetWindowsHookExW(WH_KEYBOARD_LL) failed: {error}"))?;

        // The hook belongs to this thread and stays installed until the
        // process exits; the handle itself does not need further management.
        Ok(())
    }
}

fn pump_messages() {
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
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }

    let Some(phase) = phase_of(wparam.0 as u32) else {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    };

    let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
    let key = match info.vkCode {
        vk if vk == VK_LWIN.0 as u32 => Key::LeftWin,
        vk if vk == VK_RWIN.0 as u32 => Key::RightWin,
        vk if vk == VK_SPACE.0 as u32 => Key::Space,
        _ => Key::Other,
    };
    let event = KeyEvent {
        key,
        phase,
        modifiers: current_modifiers(),
    };

    let (outcome, sender) = HOOK.with(|slot| {
        let mut slot = slot.borrow_mut();
        match slot.as_mut() {
            Some(context) => {
                let outcome = context.recognizer.on_event(event);
                let sender = (outcome == Outcome::Toggle).then(|| context.sender.clone());
                (outcome, sender)
            }
            None => (Outcome::Pass, None),
        }
    });

    if let Some(sender) = sender {
        let _ = sender.unbounded_send(HotkeyMessage::Toggle);
    }

    match outcome {
        Outcome::Pass => unsafe { CallNextHookEx(None, code, wparam, lparam) },
        Outcome::Swallow | Outcome::Toggle => LRESULT(1),
    }
}

fn phase_of(message: u32) -> Option<Phase> {
    match message {
        WM_KEYDOWN | WM_SYSKEYDOWN => Some(Phase::Down),
        WM_KEYUP | WM_SYSKEYUP => Some(Phase::Up),
        _ => None,
    }
}

fn current_modifiers() -> Modifiers {
    let mut modifiers = Modifiers::NONE;
    modifiers.ctrl = key_is_down(VK_CONTROL);
    modifiers.alt = key_is_down(VK_MENU);
    modifiers.shift = key_is_down(VK_SHIFT);
    modifiers
}

fn key_is_down(key: VIRTUAL_KEY) -> bool {
    unsafe { (GetAsyncKeyState(key.0 as i32) as u16) & 0x8000 != 0 }
}
