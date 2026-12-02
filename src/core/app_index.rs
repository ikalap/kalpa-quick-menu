use std::cmp::Ordering;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// How an application is launched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchTarget {
    /// A desktop executable resolved from a Start Menu shortcut.
    Path(PathBuf),
    /// A UWP application identified by its AppUserModelID.
    Uwp(String),
}

impl LaunchTarget {
    fn is_launchable(&self) -> bool {
        match self {
            Self::Path(path) => is_executable(path),
            Self::Uwp(app_id) => app_id.contains('!') && !app_id.trim().is_empty(),
        }
    }

    /// Case-insensitive identity used for deduplication only.
    fn normalized_key(&self) -> String {
        match self {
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
/// Entries are filtered to launchable applications, deduplicated by normalized
/// display name plus normalized launch target, and sorted with the injected
/// comparator. The comparator is the seam that lets tests use a deterministic
/// ASCII order while production injects a Windows locale-aware comparison.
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
