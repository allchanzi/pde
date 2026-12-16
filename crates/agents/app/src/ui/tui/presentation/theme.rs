//! PDE palette files are read as data, never sourced as shell code.
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType},
};
use std::{
    fs,
    path::{Path, PathBuf},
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
        if let Some(directory) = std::env::var_os("PDE_THEMES_DIR") {
            return Self::from_directory(Path::new(&directory));
        }
        if let Some(root) = std::env::var_os("PDE_ROOT") {
            return Self::from_directory(&PathBuf::from(root).join("presets/allc/themes"));
        }
        // Discover a normal PDE installation through its theme command symlink.
        if let Some(paths) = std::env::var_os("PATH") {
            for path in std::env::split_paths(&paths) {
                if let Ok(program) = path.join("theme").canonicalize()
                    && let Some(root) = program.parent().and_then(Path::parent)
                {
                    let directory = root.join("presets/allc/themes");
                    if directory.join("current").is_file() {
                        return Self::from_directory(&directory);
                    }
                }
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            for ancestor in cwd.ancestors() {
                for root in [ancestor.to_path_buf(), ancestor.join("pde")] {
                    let directory = root.join("presets/allc/themes");
                    if directory.join("current").is_file() {
                        return Self::from_directory(&directory);
                    }
                }
            }
        }
        Self::default()
    }
    fn from_directory(directory: &Path) -> Self {
        let Ok(name) = fs::read_to_string(directory.join("current")) else {
            return Self::default();
        };
        let name = name.trim();
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Self::default();
        }
        let Ok(raw) = fs::read_to_string(directory.join(format!("{name}.sh"))) else {
            return Self::default();
        };
        Self::parse(name, &raw)
    }
    fn parse(name: &str, raw: &str) -> Self {
        let mut theme = Self {
            name: name.into(),
            ..Self::default()
        };
        for line in raw.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim().trim_matches(['\'', '"']);
            let Some(color) = hex(value) else {
                continue;
            };
            match key.trim() {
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
fn hex(value: &str) -> Option<Color> {
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    Some(Color::Rgb(
        u8::from_str_radix(&hex[..2], 16).ok()?,
        u8::from_str_radix(&hex[2..4], 16).ok()?,
        u8::from_str_radix(&hex[4..], 16).ok()?,
    ))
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
