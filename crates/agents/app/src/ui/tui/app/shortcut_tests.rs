#[cfg(test)]
mod tests {
    use crate::app::{
        input::{Action, Navigation},
        ui::Mode,
    };
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    #[test]
    fn alt_letters_open_actions_without_shift_in_both_profiles() {
        for vim in [false, true] {
            for modifiers in [KeyModifiers::ALT, KeyModifiers::ALT | KeyModifiers::SHIFT] {
                let mut nav = Navigation::default();
                nav.vim = vim;
                nav.has_session = true;
                nav.set_mode(Mode::Insert);
                let ch = if modifiers.contains(KeyModifiers::SHIFT) {
                    'E'
                } else {
                    'e'
                };
                nav.key(KeyEvent::new(KeyCode::Char(ch), modifiers), 24);
                assert!(nav.ux.menu.is_some());
            }
        }
    }
    #[test]
    fn all_function_keys_reach_the_assistant_in_both_profiles() {
        for vim in [false, true] {
            let mut nav = Navigation::default();
            nav.vim = vim;
            nav.has_session = true;
            nav.process_active = true;
            nav.set_mode(Mode::Insert);
            for number in 1..=12 {
                let key = KeyEvent::new(KeyCode::F(number), KeyModifiers::NONE);
                assert_eq!(
                    nav.key(key, 24),
                    Action::Forward(key),
                    "profile vim={vim}, key={number}"
                );
                assert!(!nav.help && !nav.copy_mode && !nav.editor.map.active);
                assert!(nav.ux.menu.is_none());
            }
        }
    }
}
