//! One palette for every app: Catppuccin Mocha behind named roles, degraded to
//! 16 colours or to bold/dim/reverse when the terminal asks for it.
use std::{ffi::OsStr, sync::OnceLock};

use ratatui::style::{Color, Modifier, Style};

/// Catppuccin Mocha, the colours the apps used to copy into their own `theme.rs`.
pub mod mocha {
    use ratatui::style::Color;
    /// Background.
    pub const BASE: Color = Color::Rgb(30, 30, 46);
    /// Raised background (bars, cursor rows).
    pub const SURFACE0: Color = Color::Rgb(49, 50, 68);
    /// Selection background and idle borders.
    pub const SURFACE1: Color = Color::Rgb(69, 71, 90);
    /// Muted text.
    pub const OVERLAY0: Color = Color::Rgb(108, 112, 134);
    /// Body text.
    pub const TEXT: Color = Color::Rgb(205, 214, 244);
    /// Blue.
    pub const BLUE: Color = Color::Rgb(137, 180, 250);
    /// Lavender.
    pub const LAVENDER: Color = Color::Rgb(180, 190, 254);
    /// Mauve.
    pub const MAUVE: Color = Color::Rgb(203, 166, 247);
    /// Pink.
    pub const PINK: Color = Color::Rgb(245, 194, 231);
    /// Teal, called cyan in the apps.
    pub const CYAN: Color = Color::Rgb(148, 226, 213);
    /// Green.
    pub const GREEN: Color = Color::Rgb(166, 227, 161);
    /// Yellow.
    pub const YELLOW: Color = Color::Rgb(249, 226, 175);
    /// Peach.
    pub const PEACH: Color = Color::Rgb(250, 179, 135);
    /// Red.
    pub const RED: Color = Color::Rgb(243, 139, 168);
}

/// What a colour means, so apps never pick raw colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Background of bars and popups.
    Base,
    /// Raised background.
    Surface,
    /// Body text.
    Text,
    /// Secondary text, idle borders.
    Muted,
    /// Mode, ready state, keys in hints.
    Primary,
    /// Focused border and titles.
    Accent,
    /// Finished well.
    Success,
    /// Needs attention.
    Warning,
    /// Failed or destructive.
    Danger,
    /// The cursor row.
    Selection,
}

/// How many colours the terminal gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    /// `NO_COLOR`: only bold, dim, reverse and underline.
    Mono,
    /// The 16 ANSI colours, following the terminal's own palette.
    Ansi16,
    /// 24-bit Catppuccin Mocha.
    TrueColor,
}

/// The resolved palette plus whether glyphs fall back to ASCII.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    /// Colour depth in use.
    pub depth: Depth,
    /// Status glyphs and markers use ASCII.
    pub ascii: bool,
}

impl Theme {
    /// The theme for this process, read from the environment once.
    pub fn get() -> &'static Theme {
        static THEME: OnceLock<Theme> = OnceLock::new();
        THEME.get_or_init(|| {
            Self::detect(
                std::env::var_os("NO_COLOR").as_deref(),
                std::env::var_os("TERM").as_deref(),
                std::env::var_os("TUI_FOOTER_PLAIN").as_deref(),
            )
        })
    }

    /// `NO_COLOR` (non-empty) means Mono and ASCII; `TERM` linux/dumb means 16 colours,
    /// otherwise 24-bit; `TUI_FOOTER_PLAIN` (not `0`) means ASCII.
    // tmux and SSH often drop COLORTERM, and the apps always drew 24-bit, so it is the default.
    pub fn detect(no_color: Option<&OsStr>, term: Option<&OsStr>, plain: Option<&OsStr>) -> Self {
        let set = |value: Option<&OsStr>| value.is_some_and(|v| !v.is_empty() && v != "0");
        let mono = no_color.is_some_and(|v| !v.is_empty());
        let depth = if mono {
            Depth::Mono
        } else if term.is_some_and(|v| v == "linux" || v == "dumb") {
            Depth::Ansi16
        } else {
            Depth::TrueColor
        };
        Self {
            depth,
            ascii: mono || set(plain),
        }
    }

    /// The raw colour of a role; `Reset` in Mono.
    pub fn color(&self, role: Role) -> Color {
        use mocha::*;
        match self.depth {
            Depth::Mono => Color::Reset,
            Depth::TrueColor => match role {
                Role::Base => BASE,
                Role::Surface => SURFACE0,
                Role::Text => TEXT,
                Role::Muted => OVERLAY0,
                Role::Primary => BLUE,
                Role::Accent => CYAN,
                Role::Success => GREEN,
                Role::Warning => YELLOW,
                Role::Danger => RED,
                Role::Selection => SURFACE1,
            },
            Depth::Ansi16 => match role {
                Role::Base | Role::Text => Color::Reset,
                Role::Surface | Role::Selection | Role::Muted => Color::DarkGray,
                Role::Primary => Color::Blue,
                Role::Accent => Color::Cyan,
                Role::Success => Color::Green,
                Role::Warning => Color::Yellow,
                Role::Danger => Color::Red,
            },
        }
    }

    /// The style of a role: a foreground for text roles, a background for
    /// Base/Surface, the cursor row for Selection. Mono uses modifiers only.
    pub fn style(&self, role: Role) -> Style {
        let style = Style::new();
        match (self.depth, role) {
            (Depth::Mono, Role::Primary | Role::Accent | Role::Warning | Role::Danger) => {
                style.add_modifier(Modifier::BOLD)
            }
            (Depth::Mono, Role::Muted) => style.add_modifier(Modifier::DIM),
            (Depth::Mono, _) if role != Role::Selection => style,
            (Depth::TrueColor, Role::Selection) => {
                style.bg(mocha::SURFACE1).add_modifier(Modifier::BOLD)
            }
            // 16 colours and Mono: reverse video stays readable on any background.
            (_, Role::Selection) => style.add_modifier(Modifier::REVERSED | Modifier::BOLD),
            (_, Role::Base | Role::Surface) => style.bg(self.color(role)),
            _ => style.fg(self.color(role)),
        }
    }

    /// `unicode`, or `ascii` when the theme asks for ASCII glyphs.
    pub fn glyph(&self, unicode: &'static str, ascii: &'static str) -> &'static str {
        if self.ascii { ascii } else { unicode }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme(no_color: Option<&str>, term: Option<&str>, plain: Option<&str>) -> Theme {
        Theme::detect(
            no_color.map(OsStr::new),
            term.map(OsStr::new),
            plain.map(OsStr::new),
        )
    }

    #[test]
    fn environment_picks_depth_and_glyphs() {
        let full = theme(None, Some("tmux-256color"), None);
        assert_eq!((full.depth, full.ascii), (Depth::TrueColor, false));
        assert_eq!(theme(None, None, None).depth, Depth::TrueColor);
        assert_eq!(theme(None, Some("linux"), None).depth, Depth::Ansi16);
        assert_eq!(theme(None, Some("dumb"), None).depth, Depth::Ansi16);
        assert_eq!(
            theme(Some(""), None, None).depth,
            Depth::TrueColor,
            "empty NO_COLOR is unset"
        );
        let mono = theme(Some("1"), Some("xterm-256color"), None);
        assert_eq!((mono.depth, mono.ascii), (Depth::Mono, true));
        assert!(theme(None, None, Some("1")).ascii);
        assert!(!theme(None, None, Some("0")).ascii);
    }

    #[test]
    fn mono_keeps_focus_and_selection_visible_without_colour() {
        let mono = theme(Some("1"), None, None);
        for role in [
            Role::Primary,
            Role::Accent,
            Role::Danger,
            Role::Muted,
            Role::Selection,
        ] {
            let style = mono.style(role);
            assert_eq!((style.fg, style.bg), (None, None), "{role:?}");
            assert!(!style.add_modifier.is_empty(), "{role:?}");
        }
        assert!(
            mono.style(Role::Selection)
                .add_modifier
                .contains(Modifier::REVERSED)
        );
        assert_eq!(mono.glyph("●", "*"), "*");
    }

    #[test]
    fn colour_depths_use_mocha_or_ansi() {
        let full = theme(None, Some("xterm-256color"), None);
        assert_eq!(full.style(Role::Accent).fg, Some(mocha::CYAN));
        assert_eq!(full.style(Role::Base).bg, Some(mocha::BASE));
        let ansi = theme(None, Some("linux"), None);
        assert_eq!(ansi.style(Role::Danger).fg, Some(Color::Red));
        assert!(
            ansi.style(Role::Selection)
                .add_modifier
                .contains(Modifier::REVERSED)
        );
    }
}
