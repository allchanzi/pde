//! Catppuccin Mocha, as in the sibling apps: cyan focus, blue navigation,
//! green success, yellow waiting, red failure. Text labels always accompany color.
use ratatui::style::{Color, Modifier, Style};

use forge_core::shared::doc::Tone;

pub const BASE: Color = Color::Rgb(30, 30, 46);
pub const SURFACE0: Color = Color::Rgb(49, 50, 68);
pub const SURFACE1: Color = Color::Rgb(69, 71, 90);
pub const OVERLAY0: Color = Color::Rgb(108, 112, 134);
pub const TEXT: Color = Color::Rgb(205, 214, 244);
pub const BLUE: Color = Color::Rgb(137, 180, 250);
pub const LAVENDER: Color = Color::Rgb(180, 190, 254);
pub const MAUVE: Color = Color::Rgb(203, 166, 247);
pub const GREEN: Color = Color::Rgb(166, 227, 161);
pub const YELLOW: Color = Color::Rgb(249, 226, 175);
pub const PEACH: Color = Color::Rgb(250, 179, 135);
pub const RED: Color = Color::Rgb(243, 139, 168);
pub const CYAN: Color = Color::Rgb(148, 226, 213);

pub fn tone(tone: Tone) -> Style {
    let style = Style::new();
    match tone {
        Tone::Normal => style.fg(TEXT),
        Tone::Muted => style.fg(OVERLAY0),
        Tone::Accent => style.fg(BLUE),
        Tone::Heading => style.fg(LAVENDER).add_modifier(Modifier::BOLD),
        Tone::Good | Tone::Added => style.fg(GREEN),
        Tone::Warn => style.fg(YELLOW),
        Tone::Bad | Tone::Removed => style.fg(RED),
    }
}

pub fn border(focused: bool) -> Style {
    if focused {
        Style::new().fg(CYAN).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(SURFACE1)
    }
}

pub fn selected() -> Style {
    Style::new().bg(SURFACE0).add_modifier(Modifier::BOLD)
}

pub fn muted() -> Style {
    Style::new().fg(OVERLAY0)
}

pub fn text() -> Style {
    Style::new().fg(TEXT)
}

pub fn highlight() -> Style {
    Style::new().fg(BASE).bg(YELLOW)
}
