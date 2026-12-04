//! Execution of `run-toggle` actions against the live desktop.
//!
//! The pure decision lives in [`crate::core::shortcuts::decide_toggle`]; this
//! module captures the snapshot it needs (process image paths plus the visible
//! top-level windows each process owns) and carries out the returned decision.
//!
//! The hotkey thread calls this directly instead of handing the action to the
//! UI thread: the thread that received `WM_HOTKEY` still has the activation
//! right, so it can minimize or foreground another process's window. If
//! `SetForegroundWindow` is refused anyway, the fallback attaches to the
//! foreground and target input queues before trying again.

use std::path::PathBuf;

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    SW_MINIMIZE, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
};
use windows::core::{BOOL, PWSTR};

use crate::core::shortcuts::{
    ProgramWindow, RunningProgram, ShortcutAction, ToggleDecision, decide_toggle,
};
use crate::platform::launch;

/// Largest executable path Windows reports, in UTF-16 code units.
const IMAGE_PATH_CAPACITY: usize = 32_768;

struct ProcessWindows {
    pid: u32,
    program: RunningProgram,
}

struct WindowEnumeration {
    processes: *mut Vec<ProcessWindows>,
    next_z: u32,
}

/// Run one `run-toggle` action.
///
/// A failed process enumeration is an error rather than an empty snapshot: an
/// empty snapshot would look like "not running" and start a duplicate.
pub fn execute(action: &ShortcutAction) -> Result<(), String> {
    let programs = snapshot()?;

    match decide_toggle(&action.path, &programs) {
        ToggleDecision::Launch => {
            log::info!(
                "run-toggle {} is not running; starting {}",
                action.description,
                action.path.display()
            );
            launch::run(action)
        }
        ToggleDecision::Minimize(handles) => {
            log::info!(
                "run-toggle {} is in the foreground; minimizing {} window(s)",
                action.description,
                handles.len()
            );
            for handle in handles {
                unsafe {
                    let _ = ShowWindow(hwnd(handle), SW_MINIMIZE);
                }
            }
            Ok(())
        }
        ToggleDecision::Activate(handle) => {
            log::info!(
                "run-toggle {} is in the background; restoring its window",
                action.description
            );
            unsafe {
                activate(hwnd(handle));
            }
            Ok(())
        }
        ToggleDecision::DoNothing => {
            log::info!(
                "run-toggle {} is running without a visible window; nothing to do",
                action.description
            );
            Ok(())
        }
    }
}

fn snapshot() -> Result<Vec<RunningProgram>, String> {
    let foreground_pid = foreground_process_id();

    let mut processes: Vec<ProcessWindows> = process_image_paths()?
        .into_iter()
        .map(|(pid, image_path)| ProcessWindows {
            pid,
            program: RunningProgram {
                image_path,
                windows: Vec::new(),
                foreground: false,
            },
        })
        .collect();

    let mut enumeration = WindowEnumeration {
        processes: &mut processes,
        next_z: 0,
    };

    unsafe {
        EnumWindows(
            Some(collect_window),
            LPARAM(&mut enumeration as *mut WindowEnumeration as isize),
        )
        .map_err(|error| format!("could not enumerate top-level windows: {error}"))?;
    }

    if let Some(pid) = foreground_pid
        && let Some(entry) = processes.iter_mut().find(|entry| entry.pid == pid)
    {
        entry.program.foreground = true;
    }

    Ok(processes.into_iter().map(|entry| entry.program).collect())
}

unsafe extern "system" fn collect_window(window: HWND, lparam: LPARAM) -> BOOL {
    let enumeration = unsafe { &mut *(lparam.0 as *mut WindowEnumeration) };

    if unsafe { IsWindowVisible(window) }.as_bool() {
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(window, Some(&mut pid));
        }

        let processes = unsafe { &mut *enumeration.processes };
        if let Some(entry) = processes.iter_mut().find(|entry| entry.pid == pid) {
            entry.program.windows.push(ProgramWindow {
                handle: window.0 as isize,
                z_order: enumeration.next_z,
                minimized: unsafe { IsIconic(window) }.as_bool(),
            });
            enumeration.next_z += 1;
        }
    }

    BOOL::from(true)
}

fn process_image_paths() -> Result<Vec<(u32, PathBuf)>, String> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .map_err(|error| format!("could not enumerate processes: {error}"))?;

    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };

    let mut paths = Vec::new();
    if unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok() {
        loop {
            if entry.th32ProcessID != 0
                && let Some(path) = process_image_path(entry.th32ProcessID)
            {
                paths.push((entry.th32ProcessID, path));
            }
            if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
                break;
            }
        }
    }

    unsafe {
        let _ = CloseHandle(snapshot);
    }
    Ok(paths)
}

fn process_image_path(pid: u32) -> Option<PathBuf> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;

    let mut buffer = vec![0u16; IMAGE_PATH_CAPACITY];
    let mut length = buffer.len() as u32;
    let result = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    };

    unsafe {
        let _ = CloseHandle(process);
    }
    result.ok()?;

    let path = String::from_utf16_lossy(&buffer[..length as usize]);
    (!path.is_empty()).then(|| PathBuf::from(path))
}

fn foreground_process_id() -> Option<u32> {
    let window = unsafe { GetForegroundWindow() };
    if window.is_invalid() {
        return None;
    }

    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut pid));
    }
    (pid != 0).then_some(pid)
}

fn hwnd(handle: isize) -> HWND {
    HWND(handle as *mut core::ffi::c_void)
}

/// Restore (when needed) and foreground one window, attaching to the relevant
/// input queues if the foreground lock blocks the first attempt.
unsafe fn activate(window: HWND) {
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        } else {
            let _ = ShowWindow(window, SW_SHOW);
        }

        if SetForegroundWindow(window).as_bool() {
            return;
        }

        let current_thread = GetCurrentThreadId();
        let target_thread = GetWindowThreadProcessId(window, None);
        let foreground = GetForegroundWindow();
        let foreground_thread = if foreground.is_invalid() {
            0
        } else {
            GetWindowThreadProcessId(foreground, None)
        };

        let attached_target = target_thread != 0
            && target_thread != current_thread
            && AttachThreadInput(current_thread, target_thread, true).as_bool();
        let attached_foreground = foreground_thread != 0
            && foreground_thread != current_thread
            && foreground_thread != target_thread
            && AttachThreadInput(current_thread, foreground_thread, true).as_bool();

        let foregrounded = SetForegroundWindow(window).as_bool();

        if attached_foreground {
            let _ = AttachThreadInput(current_thread, foreground_thread, false);
        }
        if attached_target {
            let _ = AttachThreadInput(current_thread, target_thread, false);
        }

        if foregrounded {
            log::info!("brought the run-toggle window to the foreground with AttachThreadInput");
        } else {
            log::warn!("could not bring the run-toggle window to the foreground");
        }
    }
}
