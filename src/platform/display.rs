//! Locating the display that currently owns the mouse cursor.

use gpui_kit::{App, DisplayId};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

/// The gpui display under the cursor, if it can be determined.
pub fn display_under_cursor(cx: &App) -> Option<DisplayId> {
    unsafe {
        let mut point = POINT::default();
        if GetCursorPos(&mut point).is_err() {
            log::warn!("GetCursorPos failed; falling back to the primary display");
            return None;
        }

        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        if monitor.is_invalid() {
            log::warn!("MonitorFromPoint failed; falling back to the primary display");
            return None;
        }

        // gpui's Windows backend derives `DisplayId` from the `HMONITOR` address.
        let id = DisplayId::new(monitor.0 as u64);
        cx.find_display(id).map(|_| id)
    }
}
