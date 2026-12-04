//! Launching an application entry through the Windows shell.

use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::PCWSTR;

use crate::core::app_index::{AppEntry, LaunchTarget};
use crate::core::shortcuts::ShortcutAction;

/// Opens the application with the shell, the same way the Start Menu would.
///
/// Start Menu entries are opened through their `.lnk`, so the shell applies the
/// shortcut's arguments and working directory instead of just starting the
/// executable. Direct paths and UWP entries are opened the same way as before:
/// a path directly, and UWP through its `shell:AppsFolder\<AppID>` moniker. A
/// failure is returned to the caller so it can log the problem and leave the
/// launcher window usable.
pub fn launch(entry: &AppEntry) -> Result<(), String> {
    execute_open(&launch_argument(&entry.launch))
}

/// The path or moniker handed to `ShellExecuteW`.
///
/// A Start Menu entry opens its `.lnk` rather than the executable it points to,
/// so the shell applies the shortcut's arguments and working directory.
fn launch_argument(target: &LaunchTarget) -> String {
    match target {
        LaunchTarget::Shortcut { shortcut, .. } => shortcut.to_string_lossy().into_owned(),
        LaunchTarget::Path(path) => path.to_string_lossy().into_owned(),
        LaunchTarget::Uwp(app_id) => format!(r"shell:AppsFolder\{app_id}"),
    }
}

/// Runs a configured action directly, without a shell.
///
/// The executable path, the argument array and the working directory are
/// passed to `CreateProcess` by `std::process::Command`; arguments keep their
/// individual boundaries, so spaces and shell metacharacters are not special.
pub fn run(action: &ShortcutAction) -> Result<(), String> {
    log::info!(
        "running {} ({}) with args {:?} in {}",
        action.description,
        action.hotkey,
        action.args,
        action.cwd.display()
    );

    std::process::Command::new(&action.path)
        .args(&action.args)
        .current_dir(&action.cwd)
        .spawn()
        .map(|_child| ())
        .map_err(|error| {
            format!(
                "failed to start {} for {}: {error}",
                action.path.display(),
                action.hotkey
            )
        })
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn shortcuts_are_opened_through_the_link_not_the_resolved_executable() {
        let target = LaunchTarget::Shortcut {
            shortcut: PathBuf::from(r"C:\Menu\App.lnk"),
            target: PathBuf::from(r"C:\Apps\app.exe"),
        };

        assert_eq!(launch_argument(&target), r"C:\Menu\App.lnk");
    }

    #[test]
    fn direct_paths_are_opened_as_is() {
        let target = LaunchTarget::Path(PathBuf::from(r"C:\Apps\app.exe"));

        assert_eq!(launch_argument(&target), r"C:\Apps\app.exe");
    }

    #[test]
    fn uwp_entries_use_the_apps_folder_moniker() {
        let target = LaunchTarget::Uwp("Family!App".to_string());

        assert_eq!(launch_argument(&target), r"shell:AppsFolder\Family!App");
    }
}
