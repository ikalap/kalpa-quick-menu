//! Launching an application entry through the Windows shell.

use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::PCWSTR;

use crate::core::app_index::{AppEntry, LaunchTarget};

/// Opens the application with the shell, the same way a Start Menu shortcut
/// would.
///
/// Desktop entries are opened by executable path; UWP entries are opened by
/// their `shell:AppsFolder\<AppID>` moniker. A failure is returned to the
/// caller so it can log the problem and leave the launcher window usable.
pub fn launch(entry: &AppEntry) -> Result<(), String> {
    match &entry.launch {
        LaunchTarget::Path(path) => execute_open(&path.to_string_lossy()),
        LaunchTarget::Uwp(app_id) => execute_open(&format!(r"shell:AppsFolder\{app_id}")),
    }
}

fn execute_open(file: &str) -> Result<(), String> {
    let operation = wide("open");
    let file_wide = wide(file);

    let result = unsafe {
        ShellExecuteW(
            None,
            PCWSTR::from_raw(operation.as_ptr()),
            PCWSTR::from_raw(file_wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };

    // ShellExecuteW returns a value greater than 32 on success; 0 through 32
    // are error codes.
    if result.0 as isize > 32 {
        Ok(())
    } else {
        Err(format!(
            "ShellExecuteW returned error code {} for {file:?}",
            result.0 as isize
        ))
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}
