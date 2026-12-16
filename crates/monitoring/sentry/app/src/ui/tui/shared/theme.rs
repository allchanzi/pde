//! Styles by role from the shared `tuikit` theme, so `NO_COLOR` and 16-colour
//! terminals degrade the same way in every app.
use ratatui::style::{Modifier, Style};
use tuikit::{Role, Theme};

pub fn style(role: Role) -> Style {
    Theme::get().style(role)
}

pub fn text() -> Style {
    style(Role::Text)
}
pub fn muted() -> Style {
    style(Role::Muted)
}
pub fn primary() -> Style {
    style(Role::Primary)
}
pub fn accent() -> Style {
    style(Role::Accent)
}
pub fn success() -> Style {
    style(Role::Success)
}
pub fn bold() -> Style {
    text().add_modifier(Modifier::BOLD)
}
pub fn cursor() -> Style {
    style(Role::Selection)
}
pub fn matched() -> Style {
    style(Role::Warning).add_modifier(Modifier::UNDERLINED)
}
pub fn error() -> Style {
    style(Role::Danger).add_modifier(Modifier::BOLD)
}
pub fn warn() -> Style {
    style(Role::Warning)
}
