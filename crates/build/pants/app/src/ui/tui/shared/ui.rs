//! Small pieces of the shared kit's look that several panels use the same way.
use ratatui::{
    style::{Modifier, Style},
    text::Span,
};
use tuikit::{Role, Status, Theme};

pub const TAB_JOINER: &str = " • ";

/// The cursor row and its gutter marker. The focused pane gets the selection
/// role and `▸`; an idle pane keeps its place in bold with `›`, so the two never
/// look alike, with or without colour.
pub fn cursor(focused: bool) -> (Style, &'static str) {
    let theme = Theme::get();
    if focused {
        (theme.style(Role::Selection), theme.glyph("▸ ", "> "))
    } else {
        (
            Style::new().add_modifier(Modifier::BOLD),
            theme.glyph("› ", "- "),
        )
    }
}

/// `✗ failed`: a status glyph and its word, coloured by the status role.
pub fn status_span(status: Status, word: &str) -> Span<'static> {
    let theme = Theme::get();
    Span::styled(
        format!("{} {word}", status.glyph(theme.ascii)),
        theme.style(status.role()),
    )
}

/// A Braille spinner, `|/-\` when the theme asks for ASCII.
pub fn spinner(tick: usize) -> &'static str {
    const BRAILLE: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    const ASCII: [&str; 4] = ["|", "/", "-", "\\"];
    if Theme::get().ascii {
        ASCII[tick % ASCII.len()]
    } else {
        BRAILLE[tick % BRAILLE.len()]
    }
}

/// `…/tests/test_x.py:tests`: keeps the end of a long spec, where the file is.
pub fn fit_left(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count <= width {
        return text.to_string();
    }
    let keep = width.saturating_sub(1);
    let tail: String = text.chars().skip(count - keep).collect();
    format!("…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_specs_keep_their_end() {
        assert_eq!(fit_left("src/api/test_x.py:tests", 12), "…_x.py:tests");
        assert_eq!(fit_left("short", 12), "short");
        assert_eq!(fit_left("abc", 0), "…");
    }

    #[test]
    fn focused_and_idle_cursors_differ() {
        assert_ne!(cursor(true), cursor(false));
    }
}
