//! gtui styles on top of the shared `tuikit` theme: semantic roles only, so
//! `NO_COLOR` and 16-colour terminals degrade the same way in every app.
//! Text labels always accompany color.
use ratatui::style::{Color, Modifier, Style};
use tuikit::{Depth, Role, Theme};

use forge_core::shared::doc::Tone;

pub fn get() -> &'static Theme {
    Theme::get()
}

pub fn role(role: Role) -> Style {
    get().style(role)
}

pub fn color(role: Role) -> Color {
    get().color(role)
}

pub fn tone(tone: Tone) -> Style {
    match tone {
        Tone::Normal => role(Role::Text),
        Tone::Muted => role(Role::Muted),
        Tone::Accent => role(Role::Primary),
        Tone::Heading => heading(),
        Tone::Good | Tone::Added => role(Role::Success),
        Tone::Warn => role(Role::Warning),
        Tone::Bad | Tone::Removed => role(Role::Danger),
    }
}

pub fn heading() -> Style {
    role(Role::Accent).add_modifier(Modifier::BOLD)
}

pub fn selected() -> Style {
    role(Role::Selection)
}

pub fn muted() -> Style {
    role(Role::Muted)
}

pub fn text() -> Style {
    role(Role::Text)
}

/// A filled block (focused button, search match): base text on the role colour,
/// reverse video without colour.
pub fn filled(on: Role) -> Style {
    let theme = get();
    match theme.depth {
        Depth::Mono => Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD),
        _ => Style::new()
            .fg(theme.color(Role::Base))
            .bg(theme.color(on))
            .add_modifier(Modifier::BOLD),
    }
}

pub fn highlight() -> Style {
    filled(Role::Warning)
}
