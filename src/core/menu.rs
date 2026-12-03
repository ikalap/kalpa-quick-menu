//! Pure interaction state machine for browsing and launching applications.
//!
//! The UI layer translates keyboard and mouse input into [`Event`]s and
//! executes the returned [`Effect`]. All decisions about levels, selection and
//! what counts as an action live here, so they can be tested without a window.
//!
//! The state owns the application index behind an [`Arc`] and stores search
//! results as positions into that index. Events mutate the state in place, so
//! navigating the menu never copies the index or the rendered rows. The query
//! itself is not stored here: the input field is the single source of truth and
//! every [`Event::QueryChanged`] carries the current text.

use std::sync::Arc;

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
    apps: Arc<[AppEntry]>,
    /// Positions into `apps`. Search never copies entries.
    results: Vec<usize>,
    selected: usize,
}

impl MenuState {
    pub fn new(apps: impl Into<Arc<[AppEntry]>>) -> Self {
        Self {
            mode: Mode::Root,
            apps: apps.into(),
            results: Vec::new(),
            selected: 0,
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The complete, already sorted application index.
    pub fn apps(&self) -> &[AppEntry] {
        &self.apps
    }

    /// Number of rows matching the current search query.
    pub fn result_count(&self) -> usize {
        self.results.len()
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Number of rows rendered in the current mode.
    pub fn row_count(&self) -> usize {
        match self.mode {
            Mode::Root => 1,
            Mode::AllApps => self.apps.len(),
            Mode::Search => self.results.len(),
        }
    }

    /// The application at a visible row, in display order.
    pub fn visible_app(&self, index: usize) -> Option<&AppEntry> {
        match self.mode {
            Mode::Root => None,
            Mode::AllApps => self.apps.get(index),
            Mode::Search => self
                .results
                .get(index)
                .and_then(|position| self.apps.get(*position)),
        }
    }

    /// The application under the selection, if the current row is an app.
    pub fn selected_app(&self) -> Option<&AppEntry> {
        self.visible_app(self.selected)
    }

    /// Apply one event in place and report what the UI should do next.
    pub fn apply(&mut self, event: Event) -> Effect {
        match event {
            Event::QueryChanged(query) if query.is_empty() => {
                self.mode = Mode::Root;
                self.results.clear();
                self.selected = 0;
                Effect::None
            }
            Event::QueryChanged(query) => {
                self.results = search::filter(&self.apps, &query)
                    .into_iter()
                    .map(|(position, _score)| position)
                    .collect();
                self.mode = Mode::Search;
                self.selected = 0;
                Effect::None
            }
            Event::Move(delta) if self.mode != Mode::Root => {
                let rows = self.row_count();
                if rows > 0 {
                    let last = rows as i64 - 1;
                    self.selected = (self.selected as i64 + delta as i64).clamp(0, last) as usize;
                }
                Effect::None
            }
            Event::Confirm if self.mode == Mode::Root => {
                self.mode = Mode::AllApps;
                self.selected = 0;
                Effect::None
            }
            Event::Confirm => self
                .selected_app()
                .cloned()
                .map(Effect::Launch)
                .unwrap_or(Effect::None),
            Event::Cancel if self.mode == Mode::Root => Effect::Close,
            Event::Cancel => {
                self.mode = Mode::Root;
                self.results.clear();
                self.selected = 0;
                Effect::None
            }
            Event::HoverSelect(index) if self.mode != Mode::Root && index < self.row_count() => {
                self.selected = index;
                Effect::None
            }
            Event::Click(index) if self.mode != Mode::Root && index < self.row_count() => {
                self.selected = index;
                self.visible_app(index)
                    .cloned()
                    .map(Effect::Launch)
                    .unwrap_or(Effect::None)
            }
            Event::Click(0) if self.mode == Mode::Root => {
                self.mode = Mode::AllApps;
                self.selected = 0;
                Effect::None
            }
            _ => Effect::None,
        }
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

    fn all_apps_state() -> MenuState {
        let mut state = state();
        assert_eq!(state.apply(Event::Confirm), Effect::None);
        state
    }

    #[test]
    fn confirming_the_root_menu_opens_all_apps() {
        let mut state = state();

        let effect = state.apply(Event::Confirm);

        assert_eq!(state.mode(), Mode::AllApps);
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn cancelling_from_the_root_closes_the_launcher() {
        let effect = state().apply(Event::Cancel);

        assert_eq!(effect, Effect::Close);
    }

    #[test]
    fn cancelling_all_apps_returns_to_the_root_menu() {
        let mut state = all_apps_state();

        let effect = state.apply(Event::Cancel);

        assert_eq!(state.mode(), Mode::Root);
        assert_eq!(state.selected(), 0);
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn moving_down_selects_the_next_app() {
        let mut state = all_apps_state();

        let effect = state.apply(Event::Move(1));

        assert_eq!(state.selected(), 1);
        assert_eq!(
            state.selected_app().map(|app| app.display_name.as_str()),
            Some("Charlie")
        );
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn moving_up_selects_the_previous_app() {
        let mut state = all_apps_state();
        state.apply(Event::Move(1));

        state.apply(Event::Move(-1));

        assert_eq!(
            state.selected_app().map(|app| app.display_name.as_str()),
            Some("Bravo")
        );
    }

    #[test]
    fn selection_clamps_at_both_ends_without_wrapping() {
        let mut state = all_apps_state();

        state.apply(Event::Move(-1));
        assert_eq!(state.selected(), 0);

        state.apply(Event::Move(1));
        state.apply(Event::Move(1));
        assert_eq!(state.selected(), 1);

        state.apply(Event::Move(1));
        assert_eq!(state.selected(), 1);
    }

    #[test]
    fn moving_in_the_root_menu_keeps_its_single_row_selected() {
        let mut state = state();

        let effect = state.apply(Event::Move(1));

        assert_eq!(state.mode(), Mode::Root);
        assert_eq!(state.selected(), 0);
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn confirming_all_apps_launches_the_selected_app() {
        let mut state = all_apps_state();
        state.apply(Event::Move(1));

        let effect = state.apply(Event::Confirm);

        assert_eq!(state.selected(), 1);
        assert_eq!(effect, Effect::Launch(app("Charlie")));
    }

    #[test]
    fn clicking_an_app_selects_and_launches_it() {
        let mut state = all_apps_state();

        let effect = state.apply(Event::Click(1));

        assert_eq!(state.selected(), 1);
        assert_eq!(effect, Effect::Launch(app("Charlie")));
    }

    #[test]
    fn hovering_moves_the_selection_without_launching() {
        let mut state = all_apps_state();

        let effect = state.apply(Event::HoverSelect(1));

        assert_eq!(state.selected(), 1);
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn confirming_an_empty_all_apps_list_does_nothing() {
        let mut state = MenuState::new(Vec::<AppEntry>::new());
        state.apply(Event::Confirm);

        let effect = state.apply(Event::Confirm);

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
        let state = all_apps_state();

        assert_eq!(state.row_count(), 2);
        assert_eq!(state.selected(), 0);
    }

    #[test]
    fn a_new_state_discards_previous_navigation() {
        let mut state = all_apps_state();
        state.apply(Event::Move(1));
        assert_eq!(state.selected(), 1);

        let fresh = MenuState::new(state.apps().to_vec());

        assert_eq!(fresh.mode(), Mode::Root);
        assert_eq!(fresh.selected(), 0);
    }

    #[test]
    fn mouse_events_outside_the_list_change_nothing() {
        let mut state = all_apps_state();

        let effect = state.apply(Event::Click(99));
        assert_eq!(state.selected(), 0);
        assert_eq!(effect, Effect::None);

        let effect = state.apply(Event::HoverSelect(99));
        assert_eq!(state.selected(), 0);
        assert_eq!(effect, Effect::None);
    }

    fn search_state() -> MenuState {
        MenuState::new(vec![app("Calculator"), app("Charlie"), app("Chrome")])
    }

    #[test]
    fn typing_from_the_root_menu_enters_search() {
        let mut state = state();

        let effect = state.apply(Event::QueryChanged("ch".to_string()));

        assert_eq!(state.mode(), Mode::Search);
        assert_eq!(state.selected(), 0);
        assert_eq!(state.result_count(), 1);
        assert_eq!(state.visible_app(0).unwrap().display_name, "Charlie");
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn typing_from_all_apps_enters_search() {
        let mut state = search_state();
        state.apply(Event::Confirm);

        let effect = state.apply(Event::QueryChanged("ch".to_string()));

        assert_eq!(state.mode(), Mode::Search);
        assert_eq!(state.result_count(), 2);
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn the_first_search_result_is_selected_by_default() {
        let mut state = search_state();
        state.apply(Event::QueryChanged("c".to_string()));
        let first = state.visible_app(0).unwrap().display_name.clone();

        assert_eq!(state.selected(), 0);
        assert_eq!(
            state.selected_app().map(|app| app.display_name.as_str()),
            Some(first.as_str())
        );
    }

    #[test]
    fn changing_the_query_resets_the_selection_to_the_first_result() {
        let mut state = search_state();
        state.apply(Event::QueryChanged("c".to_string()));
        state.apply(Event::Move(1));
        assert_eq!(state.selected(), 1);

        state.apply(Event::QueryChanged("ch".to_string()));

        assert_eq!(state.mode(), Mode::Search);
        assert_eq!(state.selected(), 0);
    }

    #[test]
    fn confirming_the_first_search_result_launches_it() {
        let mut state = search_state();
        state.apply(Event::QueryChanged("calc".to_string()));
        let expected = state.selected_app().unwrap().clone();

        let effect = state.apply(Event::Confirm);

        assert_eq!(effect, Effect::Launch(expected));
    }

    #[test]
    fn confirming_an_empty_search_result_does_nothing() {
        let mut state = search_state();
        state.apply(Event::QueryChanged("zzz".to_string()));
        assert_eq!(state.result_count(), 0);

        let effect = state.apply(Event::Confirm);

        assert_eq!(state.mode(), Mode::Search);
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn backspacing_the_query_to_empty_returns_to_the_root_menu() {
        let mut state = search_state();
        state.apply(Event::QueryChanged("ch".to_string()));

        let effect = state.apply(Event::QueryChanged(String::new()));

        assert_eq!(state.mode(), Mode::Root);
        assert_eq!(state.selected(), 0);
        assert_eq!(state.result_count(), 0);
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn escaping_search_clears_the_results_and_returns_to_the_root_menu() {
        let mut state = search_state();
        state.apply(Event::QueryChanged("ch".to_string()));

        let effect = state.apply(Event::Cancel);

        assert_eq!(state.mode(), Mode::Root);
        assert_eq!(state.selected(), 0);
        assert_eq!(state.result_count(), 0);
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn escape_from_search_returns_to_root_before_closing() {
        let mut state = search_state();
        state.apply(Event::QueryChanged("ch".to_string()));

        let effect = state.apply(Event::Cancel);
        assert_eq!(state.mode(), Mode::Root);
        assert_eq!(effect, Effect::None);

        let effect = state.apply(Event::Cancel);
        assert_eq!(effect, Effect::Close);
    }

    #[test]
    fn moving_within_search_results_clamps_at_both_ends() {
        let mut state = search_state();
        state.apply(Event::QueryChanged("c".to_string()));
        assert_eq!(state.result_count(), 3);

        state.apply(Event::Move(-1));
        assert_eq!(state.selected(), 0);

        state.apply(Event::Move(5));
        assert_eq!(state.selected(), state.result_count() - 1);
    }

    #[test]
    fn clicking_a_search_result_launches_it() {
        let mut state = search_state();
        state.apply(Event::QueryChanged("chr".to_string()));
        let expected = state.selected_app().unwrap().clone();

        let effect = state.apply(Event::Click(0));

        assert_eq!(state.selected(), 0);
        assert_eq!(effect, Effect::Launch(expected));
    }

    #[test]
    fn an_empty_query_on_the_root_menu_keeps_it_at_the_root() {
        let mut state = state();

        let effect = state.apply(Event::QueryChanged(String::new()));

        assert_eq!(state.mode(), Mode::Root);
        assert_eq!(effect, Effect::None);
    }

    #[test]
    fn search_results_reference_the_shared_application_index() {
        // Positions in the result list point back at the same `AppEntry` the
        // index owns, so selecting or launching does not copy the index.
        let apps: Arc<[AppEntry]> = vec![app("Calculator"), app("Charlie"), app("Chrome")].into();
        let mut state = MenuState::new(apps.clone());
        state.apply(Event::QueryChanged("chr".to_string()));

        let launched = state.apply(Event::Confirm);
        let Effect::Launch(entry) = launched else {
            panic!("expected a launch effect");
        };

        assert!(Arc::ptr_eq(&apps, &state.apps));
        assert_eq!(entry, apps[2]);
    }
}
