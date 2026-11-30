//! Fleetui shortcuts use Alt letters; function keys belong to the embedded CLI.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub(crate) fn matches(event: KeyEvent, letter: char) -> bool {
    event.modifiers.contains(KeyModifiers::ALT)
        && !event
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER)
        && matches!(event.code, KeyCode::Char(ch) if ch.eq_ignore_ascii_case(&letter))
}

pub(crate) fn event(letter: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(letter), KeyModifiers::ALT)
}

pub(crate) fn label(letter: char) -> String {
    format!("Alt+{}", letter.to_ascii_lowercase())
}
