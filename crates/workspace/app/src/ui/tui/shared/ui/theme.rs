//! The app's styles, all taken from the shared kit theme (`tuikit::Theme`).
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use tuikit::{Binding, Role, Theme, hint_line};

/// Styles built from more than one kit role.
pub trait Styles {
    /// Names: bold body text.
    fn title(&self) -> Style;
    /// Section headings: bold primary.
    fn help_title(&self) -> Style;
    fn muted(&self) -> Style;
    /// The cursor row of a focused list.
    fn selected(&self) -> Style;
    /// The cursor row: reversed in the focused pane, dim without a background elsewhere.
    fn cursor(&self, focused: bool) -> Style;
    /// The cursor marker: `▸` focused, `›` idle, so focus reads without colour.
    fn marker(&self, focused: bool) -> &'static str;
    fn kind(&self) -> Style;
    fn runner_backend(&self) -> Style;
}

impl Styles for Theme {
    fn title(&self) -> Style {
        self.style(Role::Text).add_modifier(Modifier::BOLD)
    }

    fn help_title(&self) -> Style {
        self.style(Role::Primary).add_modifier(Modifier::BOLD)
    }

    fn muted(&self) -> Style {
        self.style(Role::Muted)
    }

    fn selected(&self) -> Style {
        self.style(Role::Selection)
    }

    fn cursor(&self, focused: bool) -> Style {
        if focused {
            self.selected()
        } else {
            self.muted()
        }
    }

    fn marker(&self, focused: bool) -> &'static str {
        if focused {
            self.glyph("▸ ", "> ")
        } else {
            self.glyph("› ", "- ")
        }
    }

    fn kind(&self) -> Style {
        self.style(Role::Primary)
    }

    fn runner_backend(&self) -> Style {
        self.style(Role::Success).add_modifier(Modifier::BOLD)
    }
}

/// A line of plain help text.
pub fn prose(text: impl Into<String>, theme: &Theme) -> Line<'static> {
    Line::styled(text.into(), theme.style(Role::Text))
}

/// `prose` then every hint, for panel footers that wrap instead of dropping hints.
pub fn hints(prose: &str, bindings: &[Binding], theme: &Theme) -> Line<'static> {
    let mut line = hint_line(bindings, usize::MAX, theme);
    if !prose.is_empty() {
        let gap = if bindings.is_empty() { "" } else { "  " };
        line.spans.insert(
            0,
            Span::styled(format!("{prose}{gap}"), theme.style(Role::Text)),
        );
    }
    line
}

/// Shows `path` with the home folder as `~`.
pub fn home_path(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&home) => match &path[home.len()..] {
            "" => "~".into(),
            rest if rest.starts_with('/') => format!("~{rest}"),
            _ => path.into(),
        },
        _ => path.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuikit::Depth;

    #[test]
    fn focus_is_visible_without_colour() {
        let mono = Theme {
            depth: Depth::Mono,
            ascii: true,
            palette: tuikit::Palette::MOCHA,
        };
        assert_ne!(mono.cursor(true), mono.cursor(false));
        assert_ne!(mono.marker(true), mono.marker(false));
        let line = hints("Type value", &[Binding::new("Enter", "next")], &mono);
        assert_eq!(line.to_string(), "Type value  [Enter] next");
    }

    #[test]
    fn home_becomes_a_tilde_only_at_a_folder_boundary() {
        let home = std::env::var("HOME").unwrap_or_default();
        if home.is_empty() {
            return;
        }
        assert_eq!(home_path(&format!("{home}/code/pde")), "~/code/pde");
        assert_eq!(home_path(&home), "~");
        assert_eq!(home_path(&format!("{home}x/pde")), format!("{home}x/pde"));
        assert_eq!(home_path("/opt/pde"), "/opt/pde");
    }
}
