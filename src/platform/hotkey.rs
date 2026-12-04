//! Global Alt+Space hotkey.
//!
//! The chord is registered with `RegisterHotKey`, so the OS recognizes it and
//! posts `WM_HOTKEY` to this thread's queue. The previous `WH_KEYBOARD_LL`
//! implementation had to swallow the Win and Space key-ups that followed an
//! accepted chord to keep the Start menu and the IME switcher out of the way;
//! swallowing those key-ups left the keys physically "down" for every other
//! application and broke system-wide shortcuts. A registered hotkey is consumed
//! by the system without disturbing the keyboard state.
//!
//! The registration lives on a dedicated thread so its message queue can
//! deliver `WM_HOTKEY` while gpui owns the main thread.

use std::sync::mpsc;
use std::time::Duration;

use futures::channel::mpsc::UnboundedSender;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, TranslateMessage, WM_HOTKEY,
};

#[derive(Debug, Clone, Copy)]
pub enum HotkeyMessage {
    Toggle,
}

/// Identifier of the hotkey, local to the registering thread.
const HOTKEY_ID: i32 = 1;

/// Register the hotkey on a dedicated thread and start its message loop.
///
/// Returns only after the thread reports whether registration succeeded, so a
/// failure can terminate the process with a non-zero status.
pub fn spawn(sender: UnboundedSender<HotkeyMessage>) -> Result<(), String> {
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();

    std::thread::Builder::new()
        .name("kalpa-quick-menu-hotkey".to_owned())
        .spawn(move || match register() {
            Ok(()) => {
                let _ = ready_tx.send(Ok(()));
                pump_messages(sender);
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

fn register() -> Result<(), String> {
    unsafe {
        RegisterHotKey(None, HOTKEY_ID, MOD_ALT | MOD_NOREPEAT, VK_SPACE.0 as u32)
            .map_err(|error| format!("RegisterHotKey(Alt+Space) failed: {error}"))
    }
}

fn pump_messages(sender: UnboundedSender<HotkeyMessage>) {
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
            if message.message == WM_HOTKEY && message.wParam.0 as i32 == HOTKEY_ID {
                let _ = sender.unbounded_send(HotkeyMessage::Toggle);
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }

        let _ = UnregisterHotKey(None, HOTKEY_ID);
    }
}
