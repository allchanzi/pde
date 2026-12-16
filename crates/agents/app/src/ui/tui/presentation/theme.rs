//! PDE palette files are read as data, never sourced as shell code.
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType},
};

pub(crate) struct Theme {
    pub name: String,
    pub base: Color,
    pub text: Color,
    pub subtle: Color,
    pub surface: Color,
    pub blue: Color,
    pub pink: Color,
    pub green: Color,
    pub yellow: Color,
    pub red: Color,
}
impl Default for Theme {
    fn default() -> Self {
        Self {
            name: "catppuccin-mocha".into(),
            base: Color::Rgb(30, 30, 46),
            text: Color::Rgb(205, 214, 244),
            subtle: Color::Rgb(108, 112, 134),
            surface: Color::Rgb(49, 50, 68),
            blue: Color::Rgb(137, 180, 250),
            pink: Color::Rgb(245, 194, 231),
            green: Color::Rgb(166, 227, 161),
            yellow: Color::Rgb(249, 226, 175),
            red: Color::Rgb(243, 139, 168),
        }
    }
}
impl Theme {
    pub fn load() -> Self {
        tuikit::selected_theme().map_or_else(Self::default, |(name, raw)| Self::parse(&name, &raw))
    }
    fn parse(name: &str, raw: &str) -> Self {
        let mut theme = Self {
            name: name.into(),
            ..Self::default()
        };
        for (key, color) in tuikit::theme_colors(raw) {
            match key {
                "BASE" => theme.base = color,
                "TEXT" => theme.text = color,
                "SUBTLE" => theme.subtle = color,
                "SURFACE0" => theme.surface = color,
                "BLUE" => theme.blue = color,
                "PINK" => theme.pink = color,
                "GREEN" => theme.green = color,
                "YELLOW" => theme.yellow = color,
                "RED" => theme.red = color,
                _ => {}
            }
        }
        theme
    }
    pub fn block(&self, title: impl Into<String>, focused: bool) -> Block<'static> {
        // Rounded marks focus without color; unfocused panes stay plain.
        Block::bordered()
            .border_type(if focused {
                BorderType::Rounded
            } else {
                BorderType::Plain
            })
            .title(title.into())
            .border_style(Style::new().fg(if focused { self.blue } else { self.subtle }))
    }
    pub fn shortcuts(&self, text: &str) -> Line<'static> {
        let mut rest = text;
        let mut spans = Vec::new();
        while let Some(start) = rest.find('[') {
            let Some(end) = rest[start..].find(']') else {
                break;
            };
            let end = start + end + 1;
            spans.push(Span::styled(
                rest[..start].to_owned(),
                Style::new().fg(self.text),
            ));
            spans.push(Span::styled(
                rest[start..end].to_owned(),
                Style::new().fg(self.blue).add_modifier(Modifier::BOLD),
            ));
            rest = &rest[end..];
        }
        spans.push(Span::styled(rest.to_owned(), Style::new().fg(self.text)));
        Line::from(spans)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pde_palette_is_data_with_safe_fallbacks() {
        let theme = Theme::parse(
            "test",
            "BASE='#102030'\nTEXT='#010203'\nBLUE=\"#aabbcc\"\nRED=$(touch /tmp/nope)\nSUBTLE=#ééé",
        );
        assert_eq!(theme.text, Color::Rgb(1, 2, 3));
        assert_eq!(theme.base, Color::Rgb(16, 32, 48));
        assert_eq!(Theme::parse("bad", "BASE=nope").base, Theme::default().base);
        assert_eq!(theme.blue, Color::Rgb(170, 187, 204));
        assert_eq!(theme.red, Theme::default().red);
        assert_eq!(theme.subtle, Theme::default().subtle);
    }
}
