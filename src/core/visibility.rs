//! Pure launcher visibility state.
//!
//! The hotkey has toggle semantics: the first press opens the launcher, the
//! next one closes it. Closing by Esc or focus loss must reset the state so the
//! following hotkey press opens it again.

/// What the caller should do in response to a hotkey press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisibilityAction {
    Open,
    Close,
}

/// Tracks whether the launcher window is currently shown.
#[derive(Debug, Default)]
pub struct LauncherVisibility {
    open: bool,
}

impl LauncherVisibility {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Flip visibility and report the action the caller must perform.
    ///
    /// Callers in the runtime go through [`Self::on_hotkey_with_window`] so a
    /// stale window can never turn a summon into a no-op.
    fn on_hotkey(&mut self) -> VisibilityAction {
        if self.open {
            self.open = false;
            VisibilityAction::Close
        } else {
            self.open = true;
            VisibilityAction::Open
        }
    }

    /// Reconcile the tracked visibility with the window that actually exists,
    /// then decide what this hotkey press should do.
    ///
    /// The window can be destroyed without the owner being notified, for
    /// example when the user presses Alt+F4. A stale "open" flag would turn
    /// the next hotkey press into a close of a window that is already gone, so
    /// the launcher would appear unresponsive. Deriving the flag from the live
    /// window first makes the following press open it again.
    pub fn on_hotkey_with_window(&mut self, window_alive: bool) -> VisibilityAction {
        self.open = window_alive;
        self.on_hotkey()
    }

    /// The window went away for a reason other than the hotkey (Esc, focus
    /// loss, Alt+F4), or opening it failed. Reset so the next hotkey opens
    /// again.
    pub fn on_window_closed(&mut self) {
        self.open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_closed() {
        let visibility = LauncherVisibility::new();

        assert!(!visibility.is_open());
    }

    #[test]
    fn hotkey_opens_then_closes() {
        let mut visibility = LauncherVisibility::new();

        assert_eq!(visibility.on_hotkey(), VisibilityAction::Open);
        assert!(visibility.is_open());

        assert_eq!(visibility.on_hotkey(), VisibilityAction::Close);
        assert!(!visibility.is_open());
    }

    #[test]
    fn closing_by_escape_or_blur_resets_the_toggle() {
        let mut visibility = LauncherVisibility::new();
        assert_eq!(visibility.on_hotkey(), VisibilityAction::Open);

        visibility.on_window_closed();

        assert!(!visibility.is_open());
        assert_eq!(visibility.on_hotkey(), VisibilityAction::Open);
    }

    #[test]
    fn failed_open_does_not_stick_in_the_open_state() {
        let mut visibility = LauncherVisibility::new();
        assert_eq!(visibility.on_hotkey(), VisibilityAction::Open);

        visibility.on_window_closed();

        assert_eq!(visibility.on_hotkey(), VisibilityAction::Open);
    }

    #[test]
    fn an_externally_closed_window_opens_on_the_next_hotkey() {
        let mut visibility = LauncherVisibility::new();
        assert_eq!(visibility.on_hotkey(), VisibilityAction::Open);
        assert!(visibility.is_open());

        // Alt+F4 destroyed the window without the owner being notified, so the
        // tracked flag still says "open" while no window exists.
        assert_eq!(
            visibility.on_hotkey_with_window(false),
            VisibilityAction::Open
        );
        assert!(visibility.is_open());
    }

    #[test]
    fn a_live_window_closes_on_the_next_hotkey() {
        let mut visibility = LauncherVisibility::new();
        assert_eq!(visibility.on_hotkey(), VisibilityAction::Open);

        assert_eq!(
            visibility.on_hotkey_with_window(true),
            VisibilityAction::Close
        );
        assert!(!visibility.is_open());
    }
}
