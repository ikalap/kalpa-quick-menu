use std::cmp::Ordering;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// How an application is launched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchTarget {
    /// A Start Menu shortcut. The shell opens the `.lnk` itself so the
    /// shortcut's arguments and working directory are honoured, exactly as
    /// the Start Menu does. The resolved executable is kept as well because it
    /// is the stable identity used for validation and deduplication.
    Shortcut { shortcut: PathBuf, target: PathBuf },
    /// A desktop executable launched directly.
    Path(PathBuf),
    /// A UWP application identified by its AppUserModelID.
    Uwp(String),
}

impl LaunchTarget {
    fn is_launchable(&self) -> bool {
        match self {
            Self::Shortcut { target, .. } => is_executable(target),
            Self::Path(path) => is_executable(path),
            Self::Uwp(app_id) => app_id.contains('!') && !app_id.trim().is_empty(),
        }
    }

    /// The executable behind a desktop entry, used for validation and as the
    /// deduplication identity. UWP entries have no path.
    fn desktop_target(&self) -> Option<&Path> {
        match self {
            Self::Shortcut { target, .. } => Some(target),
            Self::Path(path) => Some(path),
            Self::Uwp(_) => None,
        }
    }

    /// Case-insensitive identity used for deduplication only.
    fn normalized_key(&self) -> String {
        match self {
            Self::Shortcut { target, .. } => normalize(target.to_string_lossy().as_ref()),
            Self::Path(path) => normalize(path.to_string_lossy().as_ref()),
            Self::Uwp(app_id) => normalize(app_id),
        }
    }
}

/// Where an application entry came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppSource {
    StartMenu,
    Uwp,
    AppPaths,
}

/// A single launchable application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEntry {
    pub display_name: String,
    pub launch: LaunchTarget,
    pub source: AppSource,
}

/// Merges the Start Menu and UWP sources into one sorted application index.
///
/// Entries are filtered to launchable applications, obvious uninstaller,
/// updater and help entries are dropped, and the rest are deduplicated by
/// normalized display name plus normalized launch target and sorted with the
/// injected comparator. The comparator is the seam that lets tests use a
/// deterministic ASCII order while production injects a Windows locale-aware
/// comparison.
///
/// Start Menu entries come first in the merge, so they win when two entries
/// share a deduplication key.
pub fn build_index(
    start_menu: impl IntoIterator<Item = AppEntry>,
    uwp: impl IntoIterator<Item = AppEntry>,
    compare: impl Fn(&str, &str) -> Ordering,
) -> Vec<AppEntry> {
    let mut seen = HashSet::new();
    let mut index = Vec::new();

    for entry in start_menu.into_iter().chain(uwp) {
        if !entry.launch.is_launchable() {
            continue;
        }
        if is_maintenance_entry(&entry) {
            continue;
        }
        let key = (
            normalize(&entry.display_name),
            entry.launch.normalized_key(),
        );
        if seen.insert(key) {
            index.push(entry);
        }
    }

    index.sort_by(|a, b| compare(&a.display_name, &b.display_name));
    index
}

fn normalize(value: &str) -> String {
    value.trim().to_lowercase()
}

/// Whether a desktop entry is obviously an uninstaller, updater or help entry
/// rather than an application.
///
/// The rules are deliberately conservative: filtering happens only on the
/// executable file name (`unins*`) or when the display name itself starts with
/// the uninstall words. Names that merely contain maintenance words, such as
/// "Remove Background" or "Help Scout", are real applications and are kept.
/// UWP entries are never filtered because they cannot be uninstallers.
fn is_maintenance_entry(entry: &AppEntry) -> bool {
    let Some(target) = entry.launch.desktop_target() else {
        return false;
    };

    let file_name = target
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_lowercase();
    if file_name.starts_with("unins") {
        return true;
    }

    let name = entry.display_name.trim().to_lowercase();
    name.starts_with("uninstall")
        || name.starts_with("卸载")
        || matches!(
            name.as_str(),
            "remove" | "repair" | "help" | "update" | "updater" | "更新" | "检查更新" | "帮助"
        )
}

fn is_executable(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    Path::new(raw.trim())
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ascii_compare(a: &str, b: &str) -> Ordering {
        a.to_lowercase().cmp(&b.to_lowercase())
    }

    fn desktop(name: &str, target: &str, source: AppSource) -> AppEntry {
        AppEntry {
            display_name: name.to_string(),
            launch: LaunchTarget::Path(PathBuf::from(target)),
            source,
        }
    }

    fn start_menu(name: &str, target: &str) -> AppEntry {
        desktop(name, target, AppSource::StartMenu)
    }

    fn shortcut(name: &str, lnk: &str, target: &str) -> AppEntry {
        AppEntry {
            display_name: name.to_string(),
            launch: LaunchTarget::Shortcut {
                shortcut: PathBuf::from(lnk),
                target: PathBuf::from(target),
            },
            source: AppSource::StartMenu,
        }
    }

    fn uwp(name: &str, app_id: &str) -> AppEntry {
        AppEntry {
            display_name: name.to_string(),
            launch: LaunchTarget::Uwp(app_id.to_string()),
            source: AppSource::Uwp,
        }
    }

    #[test]
    fn empty_sources_produce_an_empty_index() {
        let index = build_index(Vec::new(), Vec::new(), ascii_compare);

        assert!(index.is_empty());
    }

    #[test]
    fn merges_start_menu_and_uwp_sources() {
        let index = build_index(
            vec![start_menu("Chrome", r"C:\Apps\chrome.exe")],
            vec![uwp("Calculator", "Microsoft.WindowsCalculator!App")],
            ascii_compare,
        );

        let names: Vec<_> = index
            .iter()
            .map(|entry| entry.display_name.as_str())
            .collect();
        assert_eq!(names, ["Calculator", "Chrome"]);
    }

    #[test]
    fn filters_document_folder_and_non_uwp_targets() {
        let index = build_index(
            vec![
                start_menu("Homepage", r"C:\Apps\homepage.url"),
                start_menu("Manual", r"C:\Apps\manual.chm"),
                start_menu("Some Folder", r"C:\Apps\Some Folder"),
                start_menu("Chrome", r"C:\Apps\chrome.exe"),
            ],
            vec![
                uwp("Not Packaged", "Some.Path.App"),
                uwp("Calculator", "Microsoft.WindowsCalculator!App"),
            ],
            ascii_compare,
        );

        let launches: Vec<_> = index.iter().map(|entry| &entry.launch).collect();
        assert_eq!(
            launches,
            [
                &LaunchTarget::Uwp("Microsoft.WindowsCalculator!App".to_string()),
                &LaunchTarget::Path(PathBuf::from(r"C:\Apps\chrome.exe")),
            ]
        );
    }

    #[test]
    fn merges_entries_that_differ_only_by_case_or_surrounding_whitespace() {
        let index = build_index(
            vec![
                start_menu("  Chrome  ", r"  C:\Apps\Chrome.exe  "),
                start_menu("chrome", r"c:\apps\chrome.exe"),
            ],
            Vec::new(),
            ascii_compare,
        );

        assert_eq!(index.len(), 1);
        assert_eq!(index[0].display_name, "  Chrome  ");
    }

    #[test]
    fn start_menu_entry_wins_when_duplicate_keys_collide() {
        let index = build_index(
            vec![start_menu("Chrome", r"C:\Apps\Chrome.exe")],
            vec![desktop("chrome", r"c:\apps\chrome.exe", AppSource::Uwp)],
            ascii_compare,
        );

        assert_eq!(index.len(), 1);
        assert_eq!(index[0].source, AppSource::StartMenu);
    }

    #[test]
    fn keeps_entries_with_different_targets_even_when_names_match() {
        let index = build_index(
            vec![
                start_menu("Python", r"C:\Python311\python.exe"),
                start_menu("Python", r"C:\Python312\python.exe"),
            ],
            Vec::new(),
            ascii_compare,
        );

        assert_eq!(index.len(), 2);
    }

    #[test]
    fn keeps_entries_with_different_names_even_when_targets_match() {
        let index = build_index(
            vec![
                start_menu("Chrome", r"C:\Apps\chrome.exe"),
                start_menu("Google Chrome", r"C:\Apps\chrome.exe"),
            ],
            Vec::new(),
            ascii_compare,
        );

        assert_eq!(index.len(), 2);
    }

    #[test]
    fn drops_uninstaller_and_maintenance_entries() {
        let index = build_index(
            vec![
                start_menu("My App", r"C:\Apps\unins000.exe"),
                start_menu("Uninstall Chrome", r"C:\Apps\chrome.exe"),
                start_menu("卸载 示例", r"C:\Apps\example.exe"),
                start_menu("Updater", r"C:\Apps\update.exe"),
                start_menu("Chrome", r"C:\Apps\chrome.exe"),
            ],
            Vec::new(),
            ascii_compare,
        );

        let names: Vec<_> = index
            .iter()
            .map(|entry| entry.display_name.as_str())
            .collect();
        assert_eq!(names, ["Chrome"]);
    }

    #[test]
    fn keeps_apps_whose_names_merely_contain_maintenance_words() {
        let index = build_index(
            vec![
                start_menu("Remove Background", r"C:\Apps\remove-bg.exe"),
                start_menu("Repair Shop", r"C:\Apps\repair-shop.exe"),
                start_menu("Help Scout", r"C:\Apps\help-scout.exe"),
                start_menu("Update Manager", r"C:\Apps\update-manager.exe"),
            ],
            Vec::new(),
            ascii_compare,
        );

        assert_eq!(index.len(), 4);
    }

    #[test]
    fn shortcut_entries_keep_the_link_and_its_resolved_target() {
        let index = build_index(
            vec![shortcut(
                "Chrome",
                r"C:\Menu\Chrome.lnk",
                r"C:\Apps\chrome.exe",
            )],
            Vec::new(),
            ascii_compare,
        );

        assert_eq!(index.len(), 1);
        assert_eq!(
            index[0].launch,
            LaunchTarget::Shortcut {
                shortcut: PathBuf::from(r"C:\Menu\Chrome.lnk"),
                target: PathBuf::from(r"C:\Apps\chrome.exe"),
            }
        );
    }

    #[test]
    fn shortcuts_to_the_same_target_deduplicate_across_different_links() {
        let index = build_index(
            vec![
                shortcut("Chrome", r"C:\User\Chrome.lnk", r"C:\Apps\chrome.exe"),
                shortcut("chrome", r"C:\All\Chrome.lnk", r"C:\Apps\chrome.exe"),
            ],
            Vec::new(),
            ascii_compare,
        );

        assert_eq!(index.len(), 1);
        assert_eq!(
            index[0].launch,
            LaunchTarget::Shortcut {
                shortcut: PathBuf::from(r"C:\User\Chrome.lnk"),
                target: PathBuf::from(r"C:\Apps\chrome.exe"),
            }
        );
    }

    #[test]
    fn drops_shortcuts_whose_target_is_not_an_executable() {
        let index = build_index(
            vec![shortcut(
                "Manual",
                r"C:\Menu\Manual.lnk",
                r"C:\Apps\manual.chm",
            )],
            Vec::new(),
            ascii_compare,
        );

        assert!(index.is_empty());
    }

    #[test]
    fn sorts_with_the_injected_comparator() {
        let index = build_index(
            vec![
                start_menu("banana", r"C:\Apps\banana.exe"),
                start_menu("Apple", r"C:\Apps\apple.exe"),
                start_menu("cherry", r"C:\Apps\cherry.exe"),
            ],
            Vec::new(),
            ascii_compare,
        );

        let names: Vec<_> = index
            .iter()
            .map(|entry| entry.display_name.as_str())
            .collect();
        assert_eq!(names, ["Apple", "banana", "cherry"]);
    }
}
