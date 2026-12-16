use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::Rect,
    style::Modifier,
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph},
};
use tuikit::{NavKeys, NavStep, Role, Theme, smart_contains};

use super::{input::LineInput, list::Cursor};

pub enum Outcome<A> {
    Keep,
    Close,
    Run(A),
}

/// Searchable list of every Space action. Opens in SEARCH; Tab switches to BROWSE,
/// where `j/k` move and `/` or Tab edit again. Esc closes from either.
pub struct Palette<A> {
    items: Vec<(String, &'static str, A)>,
    input: LineInput,
    browsing: bool,
    cursor: Cursor,
    nav: NavKeys,
}

impl<A: Clone> Palette<A> {
    pub fn new(items: Vec<(String, &'static str, A)>) -> Self {
        Self {
            items,
            input: LineInput::default(),
            browsing: false,
            cursor: Cursor::default(),
            nav: NavKeys::default(),
        }
    }

    fn matches(&self) -> Vec<usize> {
        let q = self.input.text.trim();
        (0..self.items.len())
            .filter(|&i| smart_contains(&self.items[i].0, q) || smart_contains(self.items[i].1, q))
            .collect()
    }

    fn run(&self) -> Outcome<A> {
        match self.matches().get(self.cursor.index) {
            Some(&i) => Outcome::Run(self.items[i].2.clone()),
            None => Outcome::Keep, // no result means no action
        }
    }

    pub fn key(&mut self, key: KeyEvent) -> Outcome<A> {
        let len = self.matches().len();
        if key.code == KeyCode::Enter {
            return self.run();
        }
        if self.browsing {
            match key.code {
                KeyCode::Esc => return Outcome::Close,
                KeyCode::Char('/') | KeyCode::Tab => self.browsing = false,
                _ => {
                    if let NavStep::Move(nav) = self.nav.press(key) {
                        self.cursor.nav(nav, len);
                    }
                }
            }
            return Outcome::Keep;
        }
        match key.code {
            KeyCode::Esc => return Outcome::Close,
            KeyCode::Tab => self.browsing = true,
            KeyCode::Up => self.cursor.nav(tuikit::Nav::Up, len),
            KeyCode::Down => self.cursor.nav(tuikit::Nav::Down, len),
            _ => {
                if self.input.key(key) {
                    self.cursor.reset();
                }
            }
        }
        Outcome::Keep
    }

    pub fn render(&self, frame: &mut Frame<'_>, area: Rect) -> Rect {
        let width = area.width.saturating_sub(4).min(64);
        let height = area.height.saturating_sub(4).min(16);
        let rect = Rect::new(area.x + (area.width - width) / 2, area.y + 2, width, height);
        let mode = if self.browsing { "BROWSE" } else { "SEARCH" };
        let block = Block::bordered()
            .title(format!(" Actions - {mode} "))
            .border_style(Theme::get().style(Role::Accent));
        let inner = block.inner(rect);
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        if inner.height < 2 {
            return inner;
        }
        let (text, x) = self.input.view(inner.width.saturating_sub(2) as usize);
        frame.render_widget(
            Paragraph::new(format!("> {text}")),
            Rect { height: 1, ..inner },
        );
        if !self.browsing {
            frame.set_cursor_position((inner.x + 2 + x as u16, inner.y));
        }
        let matches = self.matches();
        let body = Rect {
            y: inner.y + 1,
            height: inner.height - 1,
            ..inner
        };
        let lines: Vec<Line> = if matches.is_empty() {
            vec![Line::styled(
                "No matching action",
                Theme::get().style(Role::Muted),
            )]
        } else {
            self.cursor
                .window(matches.len(), body.height as usize)
                .map(|row| {
                    let label = &self.items[matches[row]].0;
                    let style = if row == self.cursor.index {
                        Theme::get().style(Role::Selection)
                    } else {
                        Theme::get().style(Role::Text).add_modifier(Modifier::BOLD)
                    };
                    Line::from(Span::styled(format!(" {label}"), style))
                })
                .collect()
        };
        frame.render_widget(Paragraph::new(lines), body);
        inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn press(p: &mut Palette<u8>, code: KeyCode) -> Outcome<u8> {
        p.key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn one_esc_closes_while_typing_or_browsing() {
        let mut p = Palette::new(vec![("Resolve".into(), "", 1), ("Refresh".into(), "", 2)]);
        press(&mut p, KeyCode::Char('r'));
        assert!(matches!(press(&mut p, KeyCode::Esc), Outcome::Close));
        press(&mut p, KeyCode::Tab);
        assert!(p.browsing);
        press(&mut p, KeyCode::Char('/'));
        assert!(!p.browsing);
        press(&mut p, KeyCode::Tab);
        assert!(matches!(press(&mut p, KeyCode::Esc), Outcome::Close));
    }
}
