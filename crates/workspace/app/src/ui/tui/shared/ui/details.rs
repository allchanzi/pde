use crossterm::event::{KeyCode, KeyEvent};
use tuikit::{Binding, NavKeys, NavStep, PINNED};

/// Footer and help of the Details overlay.
pub const DETAILS_KEYS: &[Binding] = &[
    Binding::new("1-5", "card").priority(5),
    Binding::new("Tab/h/l", "next/previous card").priority(4),
    Binding::new("j/k", "scroll").priority(3),
    Binding::new("Ctrl+d/u", "half page").priority(1),
    Binding::new("Ctrl+f/b", "full page").priority(1),
    Binding::new("gg/G", "top/bottom").priority(2),
    Binding::new("Esc/v/q", "close").priority(PINNED),
    Binding::new("?", "help").priority(PINNED),
];

const CARDS: usize = 5;

#[derive(Debug, Default)]
pub struct Details {
    pub open: bool,
    pub tab: usize,
    pub scroll: usize,
    /// Body rows, written while rendering.
    pub page: usize,
    nav: NavKeys,
}

impl Details {
    pub fn key(&mut self, key: KeyEvent, max_scroll: usize) {
        if let NavStep::Move(nav) = self.nav.press(key) {
            self.scroll = nav.apply(self.scroll, max_scroll + 1, self.page);
            return;
        }
        let card = match key.code {
            KeyCode::Esc | KeyCode::Char('v' | 'q') => {
                self.open = false;
                return;
            }
            KeyCode::Char(c @ '1'..='5') => (c as u8 - b'1') as usize,
            KeyCode::Char('h') | KeyCode::Left | KeyCode::BackTab => (self.tab + CARDS - 1) % CARDS,
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Tab => (self.tab + 1) % CARDS,
            _ => return,
        };
        self.tab = card;
        self.scroll = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    #[test]
    fn details_tabs_scroll_and_close() {
        let mut details = Details {
            open: true,
            page: 10,
            ..Details::default()
        };
        let press =
            |details: &mut Details, code| details.key(KeyEvent::new(code, KeyModifiers::NONE), 30);
        press(&mut details, KeyCode::Char('5'));
        assert_eq!(details.tab, 4);
        press(&mut details, KeyCode::Char('l'));
        assert_eq!(details.tab, 0);
        press(&mut details, KeyCode::Char('h'));
        assert_eq!(details.tab, 4);
        press(&mut details, KeyCode::Tab);
        assert_eq!(details.tab, 0, "Tab switches cards and keeps Details open");
        press(&mut details, KeyCode::BackTab);
        assert_eq!(details.tab, 4);
        assert!(details.open);
        press(&mut details, KeyCode::Char('G'));
        assert_eq!(details.scroll, 30);
        press(&mut details, KeyCode::Char('j'));
        assert_eq!(details.scroll, 30);
        press(&mut details, KeyCode::Char('k'));
        assert_eq!(details.scroll, 29);
        details.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL), 30);
        assert_eq!(details.scroll, 24, "Ctrl+u pages like every other list");
        press(&mut details, KeyCode::PageDown);
        assert_eq!(details.scroll, 30);
        press(&mut details, KeyCode::Char('g'));
        assert_eq!(details.scroll, 30);
        press(&mut details, KeyCode::Char('g'));
        assert_eq!(details.scroll, 0);
        press(&mut details, KeyCode::Esc);
        assert!(!details.open);
    }
}
