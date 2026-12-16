//! Status glyphs with words and roles, and status-line messages that expire.
use std::time::{Duration, Instant};

use ratatui::text::Span;

use crate::theme::{Role, Theme};

/// A state worth a glyph: always shown as glyph plus word, never colour alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// `●` Loaded and usable.
    Ready,
    /// `○` Inactive or empty.
    Idle,
    /// `◐` Work in flight.
    Loading,
    /// `✓` Finished well.
    Done,
    /// `✗` Failed.
    Error,
    /// `▲` Needs attention.
    Warning,
    /// `△` Outdated, refresh to be sure.
    Stale,
    /// `◆` Changed and not saved, or marked.
    Modified,
    /// `⧗` Waiting its turn.
    Queued,
}

impl Status {
    /// The glyph, or its ASCII stand-in.
    pub fn glyph(self, ascii: bool) -> &'static str {
        let (unicode, plain) = match self {
            Self::Ready => ("●", "*"),
            Self::Idle => ("○", "o"),
            Self::Loading => ("◐", "~"),
            Self::Done => ("✓", "+"),
            Self::Error => ("✗", "x"),
            Self::Warning => ("▲", "!"),
            Self::Stale => ("△", "^"),
            Self::Modified => ("◆", "#"),
            Self::Queued => ("⧗", "="),
        };
        if ascii { plain } else { unicode }
    }

    /// The word for a status segment, upper case.
    pub fn word(self) -> &'static str {
        match self {
            Self::Ready => "READY",
            Self::Idle => "IDLE",
            Self::Loading => "LOADING",
            Self::Done => "DONE",
            Self::Error => "ERROR",
            Self::Warning => "WARNING",
            Self::Stale => "STALE",
            Self::Modified => "MODIFIED",
            Self::Queued => "QUEUED",
        }
    }

    /// The palette role that colours it.
    pub fn role(self) -> Role {
        match self {
            Self::Ready => Role::Primary,
            Self::Idle | Self::Queued => Role::Muted,
            Self::Loading | Self::Modified => Role::Accent,
            Self::Done => Role::Success,
            Self::Error => Role::Danger,
            Self::Warning | Self::Stale => Role::Warning,
        }
    }

    /// `● READY` styled with its role.
    pub fn indicator(self, theme: &Theme) -> Span<'static> {
        Span::styled(
            format!("{} {}", self.glyph(theme.ascii), self.word()),
            theme.style(self.role()),
        )
    }
}

/// A status-line message. It expires after [`Message::TTL`]; an error stays
/// until the app drops it on an explicit acknowledgement (for example Esc).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// Kind of message, which picks glyph and role.
    pub status: Status,
    /// What to say.
    pub text: String,
    shown: Instant,
}

impl Message {
    /// How long a non-error message stays.
    pub const TTL: Duration = Duration::from_secs(4);

    /// A message shown from now.
    pub fn new(status: Status, text: impl Into<String>) -> Self {
        Self {
            status,
            text: text.into(),
            shown: Instant::now(),
        }
    }

    /// Whether it should go at `now`; errors never expire on their own.
    /// Typical use: `message.take_if(|m| m.expired(Instant::now()))`.
    pub fn expired(&self, now: Instant) -> bool {
        self.status != Status::Error && now.duration_since(self.shown) >= Self::TTL
    }

    /// `✗ text` styled with the status role.
    pub fn span(&self, theme: &Theme) -> Span<'static> {
        Span::styled(
            format!("{} {}", self.status.glyph(theme.ascii), self.text),
            theme.style(self.status.role()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Depth, Palette};

    #[test]
    fn every_status_has_a_glyph_an_ascii_glyph_and_a_word() {
        let all = [
            Status::Ready,
            Status::Idle,
            Status::Loading,
            Status::Done,
            Status::Error,
            Status::Warning,
            Status::Stale,
            Status::Modified,
            Status::Queued,
        ];
        let unicode: String = all.iter().map(|s| s.glyph(false)).collect();
        assert_eq!(unicode, "●○◐✓✗▲△◆⧗");
        let ascii: Vec<&str> = all.iter().map(|s| s.glyph(true)).collect();
        assert!(ascii.iter().all(|g| g.len() == 1 && g.is_ascii()));
        let mut unique = ascii.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), all.len(), "ASCII glyphs stay distinct");
        let mono = Theme {
            depth: Depth::Mono,
            ascii: true,
            palette: Palette::MOCHA,
        };
        assert_eq!(Status::Error.indicator(&mono).content, "x ERROR");
    }

    #[test]
    fn messages_expire_but_errors_stay() {
        let mut info = Some(Message::new(Status::Done, "saved"));
        let later = info.as_ref().unwrap().shown + Message::TTL;
        assert!(!info.as_ref().unwrap().expired(Instant::now()));
        info.take_if(|m| m.expired(later));
        assert!(info.is_none());
        let error = Message::new(Status::Error, "403");
        assert!(!error.expired(later + Duration::from_secs(3600)));
    }
}
