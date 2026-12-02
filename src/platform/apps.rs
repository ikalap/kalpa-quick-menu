//! Enumerates desktop and UWP applications for the core index.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, PROPERTYKEY, S_OK};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IBindCtx, IPersistFile, STGM_READ,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, REG_SAM_FLAGS, REG_SZ,
    REG_VALUE_TYPE, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    FOLDERID_AppsFolder, IEnumIDList, IShellFolder, IShellItem, IShellItem2, IShellLinkW,
    KF_FLAG_DEFAULT, SHCONTF_FOLDERS, SHCONTF_NONFOLDERS, SHCreateItemWithParent,
    SHGetDesktopFolder, SHGetIDListFromObject, SHGetKnownFolderItem, SIGDN_NORMALDISPLAY,
};
use windows::core::{GUID, Interface, PCWSTR, PWSTR};

use crate::core::app_index::{AppEntry, AppSource, LaunchTarget};
use crate::platform::logging::log_line;
use crate::platform::sort::compare_display_names;

const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x0002_1401_0000_0000_c000_0000_0000_0046);
const PKEY_APP_USER_MODEL_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9f4c_2855_9f79_4b39_a8d0_e1d4_2de1_d5f3),
    pid: 5,
};
const APP_PATHS_KEY: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths";

/// Scans both application sources and builds the sorted core index.
///
/// COM must not be initialized on the calling thread in an incompatible
/// apartment, but `CoInitializeEx` tolerates an existing apartment and this
/// guard only uninitializes when it owns the initialization.
pub fn load_app_index() -> Vec<AppEntry> {
    let _com = ComApartment::init();
    let app_paths = AppPaths::load();

    let start_menu = scan_start_menu(&app_paths);
    let uwp = scan_uwp();

    crate::core::app_index::build_index(start_menu, uwp, compare_display_names)
}

struct ComApartment {
    initialized: bool,
}

impl ComApartment {
    fn init() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        // S_OK and S_FALSE both require a matching CoUninitialize. A failure
        // such as RPC_E_CHANGED_MODE means COM is already usable in another
        // apartment, which callers can still use.
        Self {
            initialized: hr.is_ok(),
        }
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.initialized {
            unsafe { CoUninitialize() };
        }
    }
}

fn start_menu_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(app_data) = std::env::var_os("APPDATA") {
        dirs.push(
            PathBuf::from(app_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Some(program_data) = std::env::var_os("ProgramData") {
        dirs.push(
            PathBuf::from(program_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    dirs
}

fn collect_shortcuts(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_shortcuts(&path, out);
        } else if is_extension(&path, "lnk") {
            out.push(path);
        }
    }
}

fn scan_start_menu(app_paths: &AppPaths) -> Vec<AppEntry> {
    let mut shortcuts = Vec::new();
    for dir in start_menu_dirs() {
        collect_shortcuts(&dir, &mut shortcuts);
    }

    let mut entries = Vec::new();
    for shortcut in shortcuts {
        let Some(display_name) = shortcut
            .file_stem()
            .and_then(OsStr::to_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };

        let raw_target = unsafe { shortcut_target(&shortcut) };
        let Some(target) = app_paths.complete_target(raw_target, display_name) else {
            // Covers folders, .chm, .url and other non-executable targets.
            continue;
        };

        entries.push(AppEntry {
            display_name: display_name.to_string(),
            launch: LaunchTarget::Path(target),
            source: AppSource::StartMenu,
        });
    }
    entries
}

/// Resolves the target path stored in a `.lnk` file with `IShellLinkW`.
unsafe fn shortcut_target(shortcut: &Path) -> Option<PathBuf> {
    let link: IShellLinkW = unsafe {
        CoCreateInstance(
            &CLSID_SHELL_LINK,
            None::<&windows::core::IUnknown>,
            CLSCTX_INPROC_SERVER,
        )
    }
    .ok()?;
    let persist: IPersistFile = link.cast().ok()?;

    let mut shortcut_wide: Vec<u16> = shortcut
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        persist
            .Load(PCWSTR::from_raw(shortcut_wide.as_mut_ptr()), STGM_READ)
            .ok()?;
    }

    let mut path_buffer = [0u16; 1024];
    unsafe {
        link.GetPath(&mut path_buffer, std::ptr::null_mut(), 0)
            .ok()?;
    }
    let len = path_buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(path_buffer.len());
    if len == 0 {
        return None;
    }

    Some(PathBuf::from(String::from_utf16_lossy(&path_buffer[..len])))
}

/// Enumerates `shell:AppsFolder` and keeps only UWP entries with `!` AppIDs.
fn scan_uwp() -> Vec<AppEntry> {
    let mut entries = Vec::new();

    unsafe {
        let Ok(desktop) = SHGetDesktopFolder() else {
            log_line("app index: failed to open the shell desktop folder");
            return entries;
        };
        let Ok(apps_folder_item) =
            SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)
        else {
            log_line("app index: failed to open FOLDERID_AppsFolder");
            return entries;
        };
        let Ok(apps_folder_pidl) = SHGetIDListFromObject(&apps_folder_item) else {
            log_line("app index: failed to get the AppsFolder PIDL");
            return entries;
        };
        let folder: IShellFolder = match desktop.BindToObject(apps_folder_pidl, None::<&IBindCtx>) {
            Ok(folder) => folder,
            Err(_) => {
                log_line("app index: failed to bind the AppsFolder shell folder");
                CoTaskMemFree(Some(apps_folder_pidl as *const _));
                return entries;
            }
        };

        let mut enumerator: Option<IEnumIDList> = None;
        let hr = folder.EnumObjects(
            HWND(std::ptr::null_mut()),
            (SHCONTF_FOLDERS.0 | SHCONTF_NONFOLDERS.0) as u32,
            &mut enumerator,
        );
        let Some(enumerator) = enumerator.filter(|_| hr.is_ok()) else {
            log_line("app index: failed to enumerate the AppsFolder");
            CoTaskMemFree(Some(apps_folder_pidl as *const _));
            return entries;
        };

        loop {
            let mut child_pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            let mut fetched = 0u32;
            let hr = enumerator.Next(std::slice::from_mut(&mut child_pidl), Some(&mut fetched));
            if hr != S_OK || fetched != 1 || child_pidl.is_null() {
                break;
            }

            let item: Result<IShellItem2, _> = SHCreateItemWithParent(
                Some(apps_folder_pidl as *const ITEMIDLIST),
                &folder,
                child_pidl,
            );
            CoTaskMemFree(Some(child_pidl as *const _));

            let Ok(item) = item else {
                continue;
            };
            let app_id = match item.GetString(&PKEY_APP_USER_MODEL_ID) {
                Ok(app_id) => take_pwstr(app_id),
                Err(_) => continue,
            };

            // Desktop entries are not repeated from AppsFolder; only UWP
            // AppIDs of the form `PackageFamilyName!AppId` are kept.
            if !app_id.contains('!') {
                continue;
            }

            let display_name = match item.GetDisplayName(SIGDN_NORMALDISPLAY) {
                Ok(name) => take_pwstr(name),
                Err(_) => app_id.clone(),
            };
            let display_name = display_name.trim();
            if display_name.is_empty() {
                continue;
            }

            entries.push(AppEntry {
                display_name: display_name.to_string(),
                launch: LaunchTarget::Uwp(app_id),
                source: AppSource::Uwp,
            });
        }

        CoTaskMemFree(Some(apps_folder_pidl as *const _));
    }

    entries
}

unsafe fn take_pwstr(value: PWSTR) -> String {
    let text = unsafe { value.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(value.0 as *const _)) };
    text
}

fn is_extension(path: &Path, expected: &str) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| extension.eq_ignore_ascii_case(expected))
}

fn is_executable(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    is_extension(Path::new(raw.trim()), "exe")
}

/// Registry App Paths entries used only to resolve and deduplicate targets.
struct AppPaths {
    by_file_name: HashMap<String, PathBuf>,
}

impl AppPaths {
    fn load() -> Self {
        let mut by_file_name = HashMap::new();
        for (root, access) in [
            (HKEY_CURRENT_USER, KEY_READ),
            (HKEY_LOCAL_MACHINE, KEY_READ),
            (HKEY_LOCAL_MACHINE, KEY_READ | KEY_WOW64_32KEY),
        ] {
            unsafe { enumerate_app_paths(root, access, &mut by_file_name) };
        }
        Self { by_file_name }
    }

    fn complete_target(&self, raw_target: Option<PathBuf>, display_name: &str) -> Option<PathBuf> {
        if let Some(raw_target) = raw_target {
            if is_executable(&raw_target) {
                return Some(raw_target);
            }
            if raw_target.is_absolute() {
                // A folder or document shortcut is not an application.
                return None;
            }
            if let Some(file_name) = raw_target.file_name().and_then(OsStr::to_str) {
                if let Some(resolved) = self.by_file_name.get(&file_name.to_lowercase()) {
                    return Some(resolved.clone());
                }
            }
        }

        self.by_file_name
            .get(&format!("{}.exe", display_name.to_lowercase()))
            .cloned()
    }
}

unsafe fn enumerate_app_paths(
    root: HKEY,
    access: REG_SAM_FLAGS,
    out: &mut HashMap<String, PathBuf>,
) {
    let key_path = wide(APP_PATHS_KEY);
    let mut key = HKEY::default();
    if unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR::from_raw(key_path.as_ptr()),
            None,
            access,
            &mut key,
        )
    } != ERROR_SUCCESS
    {
        return;
    }

    let mut index = 0u32;
    loop {
        let mut name = [0u16; 256];
        let mut name_len = name.len() as u32;
        let status = unsafe {
            RegEnumKeyExW(
                key,
                index,
                Some(PWSTR::from_raw(name.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                None,
                None,
            )
        };
        if status != ERROR_SUCCESS || name_len as usize >= name.len() {
            break;
        }
        index += 1;

        let subkey = String::from_utf16_lossy(&name[..name_len as usize]);
        if let Some(exe) = unsafe { read_app_path_default(key, &subkey) } {
            if let Some(file_name) = exe.file_name().and_then(OsStr::to_str) {
                out.entry(file_name.to_lowercase()).or_insert(exe);
            }
        }
    }

    let _ = unsafe { RegCloseKey(key) };
}

unsafe fn read_app_path_default(parent: HKEY, subkey: &str) -> Option<PathBuf> {
    let subkey_wide = wide(subkey);
    let mut key = HKEY::default();
    if unsafe {
        RegOpenKeyExW(
            parent,
            PCWSTR::from_raw(subkey_wide.as_ptr()),
            None,
            KEY_READ,
            &mut key,
        )
    } != ERROR_SUCCESS
    {
        return None;
    }

    let value = unsafe { read_reg_sz(key, PCWSTR::null()) };
    let _ = unsafe { RegCloseKey(key) };
    value.map(PathBuf::from)
}

unsafe fn read_reg_sz(key: HKEY, value_name: PCWSTR) -> Option<String> {
    let mut value_type = REG_VALUE_TYPE::default();
    let mut size = 0u32;
    if unsafe {
        RegQueryValueExW(
            key,
            value_name,
            None,
            Some(&mut value_type),
            None,
            Some(&mut size),
        )
    } != ERROR_SUCCESS
        || value_type != REG_SZ
        || size == 0
    {
        return None;
    }

    let mut buffer = vec![0u8; size as usize];
    if unsafe {
        RegQueryValueExW(
            key,
            value_name,
            None,
            Some(&mut value_type),
            Some(buffer.as_mut_ptr()),
            Some(&mut size),
        )
    } != ERROR_SUCCESS
    {
        return None;
    }

    let units: Vec<u16> = buffer
        .chunks_exact(2)
        .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
        .collect();
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    if end == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&units[..end]))
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}
