//! A confirmation for consequential actions: names the target and scope, starts
//! on Cancel, and ignores keys that were held or queued when it opened.
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind};
use ratatui::{
    Frame,
    layout::Rect,
    style::Modifier,
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Paragraph, Wrap},
};

use crate::theme::{Role, Theme};

/// A confirm dialog; the app keeps it in an `Option` while it is open.
#[derive(Clone, Debug)]
pub struct Confirm {
    /// The action, as a question: `Delete branch?`.
    pub title: String,
    /// What it acts on: `feature/login`.
    pub target: String,
    /// How far it reaches: `remote and local, cannot be undone`.
    pub scope: String,
    opened: Instant,
    on_confirm: bool,
}

impl Confirm {
    /// Keys arriving sooner than this after opening are ignored.
    pub const GUARD: Duration = Duration::from_millis(250);

    /// A dialog opened now, focused on Cancel.
    pub fn new(
        title: impl Into<String>,
        target: impl Into<String>,
        scope: impl Into<String>,
    ) -> Self {
        Self {
            title: title.into(),
            target: target.into(),
            scope: scope.into(),
            opened: Instant::now(),
            on_confirm: false,
        }
    }

    /// [`key_at`](Self::key_at) with the current time.
    pub fn key(&mut self, key: KeyEvent) -> Option<bool> {
        self.key_at(key, Instant::now())
    }

    /// `Some(true)` confirm, `Some(false)` cancel, `None` still open. `y` confirms,
    /// Esc/`n` cancel, Enter takes the focused button, Tab/h/l/arrows move focus.
    /// Every key in the first [`GUARD`](Self::GUARD), and every repeat, is ignored.
    pub fn key_at(&mut self, key: KeyEvent, now: Instant) -> Option<bool> {
        if key.kind != KeyEventKind::Press || now.duration_since(self.opened) < Self::GUARD {
            return None;
        }
        match key.code {
            KeyCode::Char('y' | 'Y') => Some(true),
            KeyCode::Char('n' | 'N') | KeyCode::Esc => Some(false),
            KeyCode::Enter => Some(self.on_confirm),
            KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Char('h' | 'l') => {
                self.on_confirm = !self.on_confirm;
                None
            }
            _ => None,
        }
    }

    /// Draw it centred in `area`; text wraps, it is never cut.
    pub fn render(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let width = area.width.min(60);
        let muted = theme.style(Role::Muted);
        let button = |label: &'static str, focused: bool| {
            let style = if focused {
                theme.style(Role::Selection)
            } else {
                theme.style(Role::Text)
            };
            Span::styled(label, style)
        };
        let lines = vec![
            Line::from(vec![
                Span::styled("Target  ", muted),
                Span::styled(
                    self.target.clone(),
                    theme.style(Role::Text).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled("Scope   ", muted),
                Span::styled(self.scope.clone(), theme.style(Role::Warning)),
            ]),
            Line::default(),
            Line::from(vec![
                button("[ Cancel ]", !self.on_confirm),
                Span::raw("  "),
                button("[ Confirm ]", self.on_confirm),
            ]),
            Line::from(Span::styled("[y] confirm  [Esc] cancel", muted)),
        ];
        let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
        let height = (paragraph.line_count(width.saturating_sub(2)) as u16 + 2).min(area.height);
        let rect = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let block = Block::bordered()
            .border_type(BorderType::Thick)
            .border_style(theme.style(Role::Danger))
            .title(Span::styled(
                format!(" {} ", self.title),
                theme.style(Role::Danger).add_modifier(Modifier::BOLD),
            ));
        frame.render_widget(Clear, rect);
        frame.render_widget(paragraph.block(block), rect);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Depth, Palette};
    use crossterm::event::{KeyEventState, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn keys_are_ignored_until_the_guard_passes() {
        let mut confirm = Confirm::new("Delete branch?", "feature/x", "local");
        let start = confirm.opened;
        let early = start + Duration::from_millis(100);
        assert_eq!(confirm.key_at(press(KeyCode::Char('y')), early), None);
        assert_eq!(confirm.key_at(press(KeyCode::Enter), early), None);
        assert_eq!(confirm.key_at(press(KeyCode::Esc), early), None);
        let late = start + Confirm::GUARD;
        let repeat = KeyEvent {
            kind: KeyEventKind::Repeat,
            state: KeyEventState::NONE,
            ..press(KeyCode::Char('y'))
        };
        assert_eq!(
            confirm.key_at(repeat, late),
            None,
            "a held key never confirms"
        );
        assert_eq!(confirm.key_at(press(KeyCode::Char('y')), late), Some(true));
        assert_eq!(confirm.key_at(press(KeyCode::Char('n')), late), Some(false));
        assert_eq!(confirm.key_at(press(KeyCode::Esc), late), Some(false));
    }

    #[test]
    fn enter_takes_the_focused_button_which_starts_on_cancel() {
        let mut confirm = Confirm::new("Send?", "POST /users", "prod");
        let late = confirm.opened + Confirm::GUARD;
        assert_eq!(confirm.key_at(press(KeyCode::Enter), late), Some(false));
        assert_eq!(confirm.key_at(press(KeyCode::Tab), late), None);
        assert_eq!(confirm.key_at(press(KeyCode::Enter), late), Some(true));
        assert_eq!(confirm.key_at(press(KeyCode::Char('x')), late), None);
    }

    #[test]
    fn render_shows_target_and_scope_and_survives_tiny_screens() {
        let theme = Theme {
            depth: Depth::Mono,
            ascii: true,
            palette: Palette::MOCHA,
        };
        let confirm = Confirm::new("Delete branch?", "feature/login", "remote and local");
        let mut terminal = Terminal::new(TestBackend::new(70, 12)).unwrap();
        terminal
            .draw(|f| confirm.render(f, f.area(), &theme))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        for expected in [
            "Delete branch?",
            "feature/login",
            "remote and local",
            "[ Cancel ]",
        ] {
            assert!(text.contains(expected), "{expected}: {text}");
        }
        for (w, h) in [(0, 0), (1, 1), (10, 3)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|f| confirm.render(f, f.area(), &theme))
                .unwrap();
        }
    }
}
