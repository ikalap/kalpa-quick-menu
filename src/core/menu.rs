//! Pure interaction state machine for browsing and launching applications.
//!
//! The UI layer translates keyboard and mouse input into [`Event`]s and
//! executes the returned [`Effect`]. All decisions about levels, selection and
//! what counts as an action live here, so they can be tested without a window.

use crate::core::app_index::AppEntry;

/// Which view the launcher is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The top-level menu: a single entry that opens the full application list.
    Root,
    /// The full, name-sorted application list.
    AllApps,
}

/// Input translated from the UI layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    selected: usize,
}

impl MenuState {
    pub fn new(apps: Vec<AppEntry>) -> Self {
        Self {
            mode: Mode::Root,
            apps,
            selected: 0,
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn apps(&self) -> &[AppEntry] {
        &self.apps
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    /// Number of rows rendered in the current mode.
    pub fn row_count(&self) -> usize {
        match self.mode {
            Mode::Root => 1,
            Mode::AllApps => self.apps.len(),
        }
    }

    /// The application under the selection, if the current row is an app.
    pub fn selected_app(&self) -> Option<&AppEntry> {
        match self.mode {
            Mode::Root => None,
            Mode::AllApps => self.apps.get(self.selected),
        }
    }

    /// Apply one event and report what the UI should do next.
    pub fn apply(&self, event: Event) -> (Self, Effect) {
        let mut next = self.clone();
        let effect = match event {
            Event::Move(delta) if next.mode == Mode::AllApps && !next.apps.is_empty() => {
                let last = next.apps.len() as i64 - 1;
                next.selected = (next.selected as i64 + delta as i64).clamp(0, last) as usize;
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
                next.selected = 0;
                Effect::None
            }
            Event::HoverSelect(index) if next.mode == Mode::AllApps && index < next.apps.len() => {
                next.selected = index;
                Effect::None
            }
            Event::Click(index) if next.mode == Mode::AllApps && index < next.apps.len() => {
                next.selected = index;
                Effect::Launch(next.apps[index].clone())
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
}
