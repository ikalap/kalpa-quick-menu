//! Single-instance guard backed by a named Win32 mutex.

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, SetLastError, WIN32_ERROR,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::PCWSTR;

/// Keeps the named mutex alive for the lifetime of the process.
pub struct SingleInstance {
    handle: Option<HANDLE>,
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            unsafe {
                let _ = CloseHandle(handle);
            }
        }
    }
}

/// Try to become the one running instance.
///
/// Returns `None` when another process already owns the named mutex. If the
/// mutex itself cannot be created (for example due to a security policy), the
/// launcher is allowed to run rather than failing to start.
pub fn acquire(name: &str) -> Option<SingleInstance> {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();

    unsafe {
        let _ = SetLastError(WIN32_ERROR(0));
        match CreateMutexW(None, false, PCWSTR(wide.as_ptr())) {
            Ok(handle) => {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    let _ = CloseHandle(handle);
                    None
                } else {
                    Some(SingleInstance {
                        handle: Some(handle),
                    })
                }
            }
            Err(error) => {
                log::warn!("could not create the single-instance mutex: {error}");
                Some(SingleInstance { handle: None })
            }
        }
    }
}
