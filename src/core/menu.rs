//! Pure interaction state machine for browsing and launching applications.
//!
//! The UI layer translates keyboard and mouse input into [`Event`]s and
//! executes the returned [`Effect`]. All decisions about levels, selection and
//! what counts as an action live here, so they can be tested without a window.

use crate::core::app_index::AppEntry;
use crate::core::search;

/// Which view the launcher is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The top-level menu: a single entry that opens the full application list.
    Root,
    /// The full, name-sorted application list.
    AllApps,
    /// A flat, filtered list of applications matching the query.
    Search,
}

/// Input translated from the UI layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Move the selection by `delta` rows, clamping at both ends.
    Move(i32),
    /// Activate the selected row.
    Confirm,
    /// Go back one level, closing the launcher from the root menu.
    Cancel,
    /// The pointer moved onto the row at this index.
    HoverSelect(usize),
    /// The row at this index was clicked.
    Click(usize),
    /// The search field's text changed. An empty query returns to the root.
    QueryChanged(String),
}

/// What the UI layer must do after an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    None,
    /// Launch this application; the caller closes the launcher on success.
    Launch(AppEntry),
    /// Close (destroy) the launcher window.
    Close,
}

/// The launcher's interaction state.
///
/// A fresh state is created every time the window is summoned, so the menu
/// always begins at the root with the first row selected and no stale query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuState {
    mode: Mode,
    apps: Vec<AppEntry>,
    results: Vec<AppEntry>,
    query: String,
    selected: usize,
}

impl MenuState {
    pub fn new(apps: Vec<AppEntry>) -> Self {
        Self {
            mode: Mode::Root,
            apps,
            results: Vec::new(),
            query: String::new(),
            selected: 0,
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn apps(&self) -> &[AppEntry] {
        &self.apps
    }

    pub fn results(&self) -> &[AppEntry] {
        &self.results
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    /// The applications shown in the current mode, in display order.
    pub fn visible_apps(&self) -> &[AppEntry] {
        match self.mode {
            Mode::Root => &[],
            Mode::AllApps => &self.apps,
            Mode::Search => &self.results,
        }
    }

    /// Number of rows rendered in the current mode.
    pub fn row_count(&self) -> usize {
        match self.mode {
            Mode::Root => 1,
            Mode::AllApps => self.apps.len(),
            Mode::Search => self.results.len(),
        }
    }

    /// The application under the selection, if the current row is an app.
    pub fn selected_app(&self) -> Option<&AppEntry> {
        match self.mode {
            Mode::Root => None,
            Mode::AllApps => self.apps.get(self.selected),
            Mode::Search => self.results.get(self.selected),
        }
    }

    /// Apply one event and report what the UI should do next.
    pub fn apply(&self, event: Event) -> (Self, Effect) {
        let mut next = self.clone();
        let effect = match event {
            Event::QueryChanged(query) if query.is_empty() => {
                next.mode = Mode::Root;
                next.query.clear();
                next.results.clear();
                next.selected = 0;
                Effect::None
            }
            Event::QueryChanged(query) => {
                next.query = query;
                next.results = search::filter(&next.apps, &next.query)
                    .into_iter()
                    .map(|(app, _score)| app)
                    .collect();
                next.mode = Mode::Search;
                next.selected = 0;
                Effect::None
            }
            Event::Move(delta) if next.mode != Mode::Root => {
                let rows = next.row_count();
                if rows > 0 {
                    let last = rows as i64 - 1;
                    next.selected = (next.selected as i64 + delta as i64).clamp(0, last) as usize;
                }
                Effect::None
            }
            Event::Confirm if next.mode == Mode::Root => {
                next.mode = Mode::AllApps;
                next.selected = 0;
                Effect::None
            }
            Event::Confirm => next
                .selected_app()
                .cloned()
                .map(Effect::Launch)
                .unwrap_or(Effect::None),
            Event::Cancel if next.mode == Mode::Root => Effect::Close,
            Event::Cancel => {
                next.mode = Mode::Root;
                next.query.clear();
                next.results.clear();
                next.selected = 0;
                Effect::None
            }
            Event::HoverSelect(index) if next.mode != Mode::Root && index < next.row_count() => {
                next.selected = index;
                Effect::None
            }
            Event::Click(index) if next.mode != Mode::Root && index < next.row_count() => {
                next.selected = index;
                Effect::Launch(next.visible_apps()[index].clone())
            }
            Event::Click(0) if next.mode == Mode::Root => {
                next.mode = Mode::AllApps;
                next.selected = 0;
                Effect::None
            }
            _ => Effect::None,
        };
        (next, effect)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::core::app_index::{AppSource, LaunchTarget};

    fn app(name: &str) -> AppEntry {
        AppEntry {
            display_name: name.to_string(),
            launch: LaunchTarget::Path(PathBuf::from(format!(r"C:\Apps\{name}.exe"))),
            source: AppSource::StartMenu,
        }
    }

    fn state() -> MenuState {
        MenuState::new(vec![app("Bravo"), app("Charlie")])
    }

    #[test]
    fn confirming_the_root_menu_opens_all_apps() {
        let (state, effect) = state().apply(Event::Confirm);

        assert_eq!(state.mode(), Mode::AllApps);
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn cancelling_from_the_root_closes_the_launcher() {
        let (_, effect) = state().apply(Event::Cancel);

        assert_eq!(effect, Effect::Close);
    }

    #[test]
    fn cancelling_all_apps_returns_to_the_root_menu() {
        let (all_apps, _) = state().apply(Event::Confirm);

        let (state, effect) = all_apps.apply(Event::Cancel);

        assert_eq!(state.mode(), Mode::Root);
        assert_eq!(state.selected(), 0);
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn moving_down_selects_the_next_app() {
        let (all_apps, _) = state().apply(Event::Confirm);

        let (state, effect) = all_apps.apply(Event::Move(1));

        assert_eq!(state.selected(), 1);
        assert_eq!(
            state.selected_app().map(|app| app.display_name.as_str()),
            Some("Charlie")
        );
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn moving_up_selects_the_previous_app() {
        let (all_apps, _) = state().apply(Event::Confirm);
        let (all_apps, _) = all_apps.apply(Event::Move(1));

        let (state, _) = all_apps.apply(Event::Move(-1));

        assert_eq!(
            state.selected_app().map(|app| app.display_name.as_str()),
            Some("Bravo")
        );
    }

    #[test]
    fn selection_clamps_at_both_ends_without_wrapping() {
        let (all_apps, _) = state().apply(Event::Confirm);

        let (all_apps, _) = all_apps.apply(Event::Move(-1));
        assert_eq!(all_apps.selected(), 0);

        let (all_apps, _) = all_apps.apply(Event::Move(1));
        let (all_apps, _) = all_apps.apply(Event::Move(1));
        assert_eq!(all_apps.selected(), 1);

        let (all_apps, _) = all_apps.apply(Event::Move(1));
        assert_eq!(all_apps.selected(), 1);
    }

    #[test]
    fn moving_in_the_root_menu_keeps_its_single_row_selected() {
        let (state, effect) = state().apply(Event::Move(1));

        assert_eq!(state.mode(), Mode::Root);
        assert_eq!(state.selected(), 0);
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn confirming_all_apps_launches_the_selected_app() {
        let (all_apps, _) = state().apply(Event::Confirm);
        let (all_apps, _) = all_apps.apply(Event::Move(1));

        let (state, effect) = all_apps.apply(Event::Confirm);

        assert_eq!(state.selected(), 1);
        assert_eq!(effect, Effect::Launch(app("Charlie")));
    }

    #[test]
    fn clicking_an_app_selects_and_launches_it() {
        let (all_apps, _) = state().apply(Event::Confirm);

        let (state, effect) = all_apps.apply(Event::Click(1));

        assert_eq!(state.selected(), 1);
        assert_eq!(effect, Effect::Launch(app("Charlie")));
    }

    #[test]
    fn hovering_moves_the_selection_without_launching() {
        let (all_apps, _) = state().apply(Event::Confirm);

        let (state, effect) = all_apps.apply(Event::HoverSelect(1));

        assert_eq!(state.selected(), 1);
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn confirming_an_empty_all_apps_list_does_nothing() {
        let (all_apps, _) = MenuState::new(Vec::new()).apply(Event::Confirm);

        let (state, effect) = all_apps.apply(Event::Confirm);

        assert_eq!(state.mode(), Mode::AllApps);
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn a_fresh_state_starts_at_the_root_with_a_single_row() {
        let state = state();

        assert_eq!(state.mode(), Mode::Root);
        assert_eq!(state.selected(), 0);
        assert_eq!(state.row_count(), 1);
    }

    #[test]
    fn all_apps_shows_every_app_with_the_first_one_selected() {
        let (all_apps, _) = state().apply(Event::Confirm);

        assert_eq!(all_apps.row_count(), 2);
        assert_eq!(all_apps.selected(), 0);
    }

    #[test]
    fn a_new_state_discards_previous_navigation() {
        let (all_apps, _) = state().apply(Event::Confirm);
        let (all_apps, _) = all_apps.apply(Event::Move(1));
        assert_eq!(all_apps.selected(), 1);

        let fresh = MenuState::new(all_apps.apps().to_vec());

        assert_eq!(fresh.mode(), Mode::Root);
        assert_eq!(fresh.selected(), 0);
    }

    #[test]
    fn mouse_events_outside_the_list_change_nothing() {
        let (all_apps, _) = state().apply(Event::Confirm);

        let (state, effect) = all_apps.apply(Event::Click(99));
        assert_eq!(state.selected(), 0);
        assert_eq!(effect, Effect::None);

        let (state, effect) = state.apply(Event::HoverSelect(99));
        assert_eq!(state.selected(), 0);
        assert_eq!(effect, Effect::None);
    }

    fn search_state() -> MenuState {
        MenuState::new(vec![app("Calculator"), app("Charlie"), app("Chrome")])
    }

    #[test]
    fn typing_from_the_root_menu_enters_search() {
        let (state, effect) = state().apply(Event::QueryChanged("ch".to_string()));

        assert_eq!(state.mode(), Mode::Search);
        assert_eq!(state.query(), "ch");
        assert_eq!(state.selected(), 0);
        assert_eq!(state.results().len(), 1);
        assert_eq!(state.results()[0].display_name, "Charlie");
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn typing_from_all_apps_enters_search() {
        let (all_apps, _) = search_state().apply(Event::Confirm);

        let (state, effect) = all_apps.apply(Event::QueryChanged("ch".to_string()));

        assert_eq!(state.mode(), Mode::Search);
        assert_eq!(state.query(), "ch");
        assert_eq!(state.results().len(), 2);
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn the_first_search_result_is_selected_by_default() {
        let (state, _) = search_state().apply(Event::QueryChanged("c".to_string()));
        let first = state.results()[0].display_name.clone();

        assert_eq!(state.selected(), 0);
        assert_eq!(
            state.selected_app().map(|app| app.display_name.as_str()),
            Some(first.as_str())
        );
    }

    #[test]
    fn changing_the_query_resets_the_selection_to_the_first_result() {
        let (state, _) = search_state().apply(Event::QueryChanged("c".to_string()));
        let (state, _) = state.apply(Event::Move(1));
        assert_eq!(state.selected(), 1);

        let (state, _) = state.apply(Event::QueryChanged("ch".to_string()));

        assert_eq!(state.mode(), Mode::Search);
        assert_eq!(state.selected(), 0);
    }

    #[test]
    fn confirming_the_first_search_result_launches_it() {
        let (state, _) = search_state().apply(Event::QueryChanged("calc".to_string()));
        let expected = state.results()[0].clone();

        let (_, effect) = state.apply(Event::Confirm);

        assert_eq!(effect, Effect::Launch(expected));
    }

    #[test]
    fn confirming_an_empty_search_result_does_nothing() {
        let (state, _) = search_state().apply(Event::QueryChanged("zzz".to_string()));
        assert!(state.results().is_empty());

        let (state, effect) = state.apply(Event::Confirm);

        assert_eq!(state.mode(), Mode::Search);
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn backspacing_the_query_to_empty_returns_to_the_root_menu() {
        let (state, _) = search_state().apply(Event::QueryChanged("ch".to_string()));

        let (state, effect) = state.apply(Event::QueryChanged(String::new()));

        assert_eq!(state.mode(), Mode::Root);
        assert_eq!(state.query(), "");
        assert_eq!(state.selected(), 0);
        assert!(state.results().is_empty());
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn escaping_search_clears_the_query_and_returns_to_the_root_menu() {
        let (state, _) = search_state().apply(Event::QueryChanged("ch".to_string()));

        let (state, effect) = state.apply(Event::Cancel);

        assert_eq!(state.mode(), Mode::Root);
        assert_eq!(state.query(), "");
        assert_eq!(state.selected(), 0);
        assert!(state.results().is_empty());
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn escape_from_search_returns_to_root_before_closing() {
        let (state, _) = search_state().apply(Event::QueryChanged("ch".to_string()));

        let (state, effect) = state.apply(Event::Cancel);
        assert_eq!(state.mode(), Mode::Root);
        assert_eq!(effect, Effect::None);

        let (_, effect) = state.apply(Event::Cancel);
        assert_eq!(effect, Effect::Close);
    }

    #[test]
    fn moving_within_search_results_clamps_at_both_ends() {
        let (state, _) = search_state().apply(Event::QueryChanged("c".to_string()));
        assert_eq!(state.results().len(), 3);

        let (state, _) = state.apply(Event::Move(-1));
        assert_eq!(state.selected(), 0);

        let (state, _) = state.apply(Event::Move(5));
        assert_eq!(state.selected(), state.results().len() - 1);
    }

    #[test]
    fn clicking_a_search_result_launches_it() {
        let (state, _) = search_state().apply(Event::QueryChanged("chr".to_string()));
        let expected = state.results()[0].clone();

        let (state, effect) = state.apply(Event::Click(0));

        assert_eq!(state.selected(), 0);
        assert_eq!(effect, Effect::Launch(expected));
    }

    #[test]
    fn an_empty_query_on_the_root_menu_keeps_it_at_the_root() {
        let (state, effect) = state().apply(Event::QueryChanged(String::new()));

        assert_eq!(state.mode(), Mode::Root);
        assert_eq!(state.query(), "");
        assert_eq!(effect, Effect::None);
    }
}
