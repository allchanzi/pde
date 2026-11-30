use ratatui::style::{Color, Modifier, Style};

/// Catppuccin Mocha, the palette of the other TUIs in this family.
pub const BASE: Color = Color::Rgb(30, 30, 46);
pub const TEXT: Color = Color::Rgb(205, 214, 244);
pub const SUBTLE: Color = Color::Rgb(108, 112, 134);
pub const SURFACE: Color = Color::Rgb(49, 50, 68);
pub const BLUE: Color = Color::Rgb(137, 180, 250);
pub const PINK: Color = Color::Rgb(245, 194, 231);
pub const GREEN: Color = Color::Rgb(166, 227, 161);
pub const YELLOW: Color = Color::Rgb(249, 226, 175);
pub const CYAN: Color = Color::Rgb(148, 226, 213);
pub const RED: Color = Color::Rgb(243, 139, 168);

pub fn muted() -> Style {
    Style::new().fg(SUBTLE)
}
pub fn bold() -> Style {
    Style::new().fg(TEXT).add_modifier(Modifier::BOLD)
}
pub fn cursor() -> Style {
    Style::new()
        .fg(BLUE)
        .bg(SURFACE)
        .add_modifier(Modifier::BOLD)
}
pub fn matched() -> Style {
    Style::new().fg(YELLOW).add_modifier(Modifier::UNDERLINED)
}
pub fn error() -> Style {
    Style::new().fg(RED).add_modifier(Modifier::BOLD)
}
pub fn warn() -> Style {
    Style::new().fg(YELLOW)
}

pub fn whichkey() -> whichkey::Colors {
    whichkey::Colors {
        base: BASE,
        border: CYAN,
        title: CYAN,
        key: PINK,
        group: BLUE,
        text: TEXT,
        subtle: SUBTLE,
    }
}
