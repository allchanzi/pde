use ratatui::style::{Modifier, Style};
use tuikit::{Role, Theme};

/// Style helpers for the app's own meanings (methods, status codes, search), built on
/// the shared `tuikit::Theme` roles so `NO_COLOR` and 16-colour terminals work.
#[derive(Debug, Clone, Copy, Default)]
pub struct UiTheme;

impl UiTheme {
    pub fn kit(&self) -> &'static Theme {
        Theme::get()
    }

    fn role(&self, role: Role) -> Style {
        self.kit().style(role)
    }

    /// Border of a focused popup or field; idle ones use [`Self::inactive_border`].
    pub fn focused_border(&self) -> Style {
        self.role(Role::Accent).add_modifier(Modifier::BOLD)
    }

    pub fn inactive_border(&self) -> Style {
        self.role(Role::Muted)
    }

    pub fn muted(&self) -> Style {
        self.role(Role::Muted)
    }

    pub fn selected(&self) -> Style {
        self.role(Role::Selection)
    }

    pub fn title(&self) -> Style {
        self.role(Role::Text).add_modifier(Modifier::BOLD)
    }

    pub fn help_title(&self) -> Style {
        self.role(Role::Accent).add_modifier(Modifier::BOLD)
    }

    pub fn method_style(&self, method: &str) -> Style {
        let role = match method {
            "GET" => Role::Success,
            "POST" => Role::Warning,
            "PUT" | "PATCH" => Role::Primary,
            "DELETE" => Role::Danger,
            _ => Role::Accent,
        };
        self.role(role).add_modifier(Modifier::BOLD)
    }

    pub fn status_style(&self, status: u16) -> Style {
        let role = match status {
            200..=299 => Role::Success,
            300..=399 => Role::Accent,
            400..=499 => Role::Warning,
            _ => Role::Danger,
        };
        self.role(role).add_modifier(Modifier::BOLD)
    }

    /// Production environments (marked `danger` or named like production).
    pub fn danger(&self) -> Style {
        self.role(Role::Danger).add_modifier(Modifier::BOLD)
    }

    /// Every search match in the response.
    pub fn search_match(&self) -> Style {
        self.role(Role::Warning).add_modifier(Modifier::UNDERLINED)
    }

    /// The match `n`/`N` moved to: reverse video, so it stands out without color too.
    pub fn search_current(&self) -> Style {
        self.role(Role::Warning)
            .add_modifier(Modifier::REVERSED | Modifier::BOLD)
    }

    pub fn accent(&self) -> Style {
        self.role(Role::Accent)
    }

    pub fn folder(&self) -> Style {
        self.role(Role::Warning).add_modifier(Modifier::BOLD)
    }
}
