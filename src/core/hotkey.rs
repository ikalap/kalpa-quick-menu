//! Pure recognition of the global Win+Space hotkey.
//!
//! The hook adapter feeds every low-level keyboard event into a
//! [`HotkeyRecognizer`]. The recognizer decides whether the event may reach the
//! rest of the system or must be swallowed, and whether it should toggle the
//! launcher. Keeping this logic away from the Win32 hook makes the tricky parts
//! (modified chords, auto-repeat, swallowing the trailing Win key-up) testable.

/// A key that participates in the global hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    LeftWin,
    RightWin,
    Space,
    /// Any other key; it never participates in the chord.
    Other,
}

/// Non-Win modifier keys held while the event was generated.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Modifiers {
    pub const NONE: Self = Self {
        ctrl: false,
        alt: false,
        shift: false,
    };

    /// Whether any non-Win modifier is held.
    pub const fn any(self) -> bool {
        self.ctrl || self.alt || self.shift
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Down,
    Up,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub phase: Phase,
    pub modifiers: Modifiers,
}

/// What the hook should do with the event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Pass the event to the rest of the system.
    Pass,
    /// Consume the event without toggling the launcher.
    Swallow,
    /// Consume the event and toggle the launcher.
    Toggle,
}

/// Stateful recognizer for the Win+Space chord.
///
/// It tracks the Win keys and Space so that auto-repeat does not toggle twice,
/// and so that the Win key-up that follows an accepted chord can be swallowed
/// instead of opening the Start menu.
#[derive(Debug, Default)]
pub struct HotkeyRecognizer {
    left_win_down: bool,
    right_win_down: bool,
    space_down: bool,
    swallow_next_win_up: bool,
}

impl HotkeyRecognizer {
    pub fn new() -> Self {
        Self::default()
    }

    fn win_down(&self) -> bool {
        self.left_win_down || self.right_win_down
    }

    pub fn on_event(&mut self, event: KeyEvent) -> Outcome {
        match (event.key, event.phase) {
            (Key::LeftWin, Phase::Down) => {
                self.left_win_down = true;
                Outcome::Pass
            }
            (Key::RightWin, Phase::Down) => {
                self.right_win_down = true;
                Outcome::Pass
            }
            (Key::LeftWin, Phase::Up) => {
                self.left_win_down = false;
                self.finish_win_up()
            }
            (Key::RightWin, Phase::Up) => {
                self.right_win_down = false;
                self.finish_win_up()
            }
            (Key::Space, Phase::Down) => {
                if self.space_down {
                    // Auto-repeat while the chord is held. It must not toggle
                    // again, and it must not leak a space into the foreground
                    // application.
                    if self.win_down() && !event.modifiers.any() {
                        Outcome::Swallow
                    } else {
                        Outcome::Pass
                    }
                } else {
                    self.space_down = true;
                    if self.win_down() && !event.modifiers.any() {
                        self.swallow_next_win_up = true;
                        Outcome::Toggle
                    } else {
                        Outcome::Pass
                    }
                }
            }
            (Key::Space, Phase::Up) => {
                self.space_down = false;
                if self.swallow_next_win_up {
                    Outcome::Swallow
                } else {
                    Outcome::Pass
                }
            }
            (Key::Other, _) => Outcome::Pass,
        }
    }

    fn finish_win_up(&mut self) -> Outcome {
        if !self.win_down() && self.swallow_next_win_up {
            self.swallow_next_win_up = false;
            Outcome::Swallow
        } else {
            Outcome::Pass
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(key: Key, phase: Phase, modifiers: Modifiers) -> KeyEvent {
        KeyEvent {
            key,
            phase,
            modifiers,
        }
    }

    fn win_down() -> KeyEvent {
        event(Key::LeftWin, Phase::Down, Modifiers::NONE)
    }

    fn win_up() -> KeyEvent {
        event(Key::LeftWin, Phase::Up, Modifiers::NONE)
    }

    fn space_down() -> KeyEvent {
        event(Key::Space, Phase::Down, Modifiers::NONE)
    }

    fn space_up() -> KeyEvent {
        event(Key::Space, Phase::Up, Modifiers::NONE)
    }

    #[test]
    fn win_then_space_toggles_and_swallows_space_keydown() {
        let mut recognizer = HotkeyRecognizer::new();

        assert_eq!(recognizer.on_event(win_down()), Outcome::Pass);
        assert_eq!(recognizer.on_event(space_down()), Outcome::Toggle);
    }

    #[test]
    fn releasing_win_after_the_chord_is_swallowed() {
        let mut recognizer = HotkeyRecognizer::new();
        recognizer.on_event(win_down());
        assert_eq!(recognizer.on_event(space_down()), Outcome::Toggle);

        assert_eq!(recognizer.on_event(win_up()), Outcome::Swallow);
    }

    #[test]
    fn holding_the_chord_does_not_toggle_on_auto_repeat() {
        let mut recognizer = HotkeyRecognizer::new();
        recognizer.on_event(win_down());
        assert_eq!(recognizer.on_event(space_down()), Outcome::Toggle);

        assert_eq!(recognizer.on_event(space_down()), Outcome::Swallow);
        assert_eq!(recognizer.on_event(space_down()), Outcome::Swallow);
    }

    #[test]
    fn space_without_win_passes_through() {
        let mut recognizer = HotkeyRecognizer::new();

        assert_eq!(recognizer.on_event(space_down()), Outcome::Pass);
        assert_eq!(recognizer.on_event(space_up()), Outcome::Pass);
    }

    #[test]
    fn space_with_another_modifier_does_not_toggle() {
        let mut recognizer = HotkeyRecognizer::new();
        recognizer.on_event(win_down());

        let ctrl_space = event(
            Key::Space,
            Phase::Down,
            Modifiers {
                ctrl: true,
                ..Modifiers::NONE
            },
        );
        assert_eq!(recognizer.on_event(ctrl_space), Outcome::Pass);
        // The following Win key-up must also pass: no chord was accepted.
        assert_eq!(recognizer.on_event(win_up()), Outcome::Pass);
    }

    #[test]
    fn alt_or_shift_also_block_the_chord() {
        for modifiers in [
            Modifiers {
                alt: true,
                ..Modifiers::NONE
            },
            Modifiers {
                shift: true,
                ..Modifiers::NONE
            },
        ] {
            let mut recognizer = HotkeyRecognizer::new();
            recognizer.on_event(win_down());
            assert_eq!(
                recognizer.on_event(event(Key::Space, Phase::Down, modifiers)),
                Outcome::Pass
            );
            assert_eq!(recognizer.on_event(win_up()), Outcome::Pass);
        }
    }

    #[test]
    fn win_released_without_space_passes_through() {
        let mut recognizer = HotkeyRecognizer::new();
        recognizer.on_event(win_down());

        assert_eq!(recognizer.on_event(win_up()), Outcome::Pass);
    }

    #[test]
    fn right_win_works_too() {
        let mut recognizer = HotkeyRecognizer::new();

        assert_eq!(
            recognizer.on_event(event(Key::RightWin, Phase::Down, Modifiers::NONE)),
            Outcome::Pass
        );
        assert_eq!(recognizer.on_event(space_down()), Outcome::Toggle);
        assert_eq!(
            recognizer.on_event(event(Key::RightWin, Phase::Up, Modifiers::NONE)),
            Outcome::Swallow
        );
    }

    #[test]
    fn a_fresh_chord_after_release_toggles_again() {
        let mut recognizer = HotkeyRecognizer::new();
        recognizer.on_event(win_down());
        assert_eq!(recognizer.on_event(space_down()), Outcome::Toggle);
        assert_eq!(recognizer.on_event(space_up()), Outcome::Swallow);
        assert_eq!(recognizer.on_event(win_up()), Outcome::Swallow);

        assert_eq!(recognizer.on_event(win_down()), Outcome::Pass);
        assert_eq!(recognizer.on_event(space_down()), Outcome::Toggle);
    }

    #[test]
    fn unrelated_keys_always_pass() {
        let mut recognizer = HotkeyRecognizer::new();
        recognizer.on_event(win_down());

        assert_eq!(
            recognizer.on_event(event(Key::Other, Phase::Down, Modifiers::NONE)),
            Outcome::Pass
        );
    }
}
