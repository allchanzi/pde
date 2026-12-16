//! One palette for every app: the user's PDE theme (Catppuccin Mocha when none is
//! found) behind named roles, degraded to 16 colours or to bold/dim/reverse when
//! the terminal asks for it.
use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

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

/// The 24-bit colour of every role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// [`Role::Base`], from `BASE`.
    pub base: Color,
    /// [`Role::Surface`], from `SURFACE0`.
    pub surface: Color,
    /// [`Role::Text`], from `TEXT`.
    pub text: Color,
    /// [`Role::Muted`], from `SUBTLE`.
    pub muted: Color,
    /// [`Role::Primary`], from `BLUE`.
    pub primary: Color,
    /// [`Role::Accent`], from `CYAN`.
    pub accent: Color,
    /// [`Role::Success`], from `GREEN`.
    pub success: Color,
    /// [`Role::Warning`], from `YELLOW`.
    pub warning: Color,
    /// [`Role::Danger`], from `RED`.
    pub danger: Color,
    /// [`Role::Selection`], from `SURFACE1`.
    pub selection: Color,
}

impl Palette {
    /// Catppuccin Mocha, the fallback for a missing theme or key.
    pub const MOCHA: Self = Self {
        base: mocha::BASE,
        surface: mocha::SURFACE0,
        text: mocha::TEXT,
        muted: mocha::OVERLAY0,
        primary: mocha::BLUE,
        accent: mocha::CYAN,
        success: mocha::GREEN,
        warning: mocha::YELLOW,
        danger: mocha::RED,
        selection: mocha::SURFACE1,
    };

    /// The palette of a PDE theme file (`KEY="#rrggbb"` lines); Mocha for missing keys.
    pub fn parse(raw: &str) -> Self {
        let mut palette = Self::MOCHA;
        for (key, color) in theme_colors(raw) {
            let slot = match key {
                "BASE" => &mut palette.base,
                "SURFACE0" => &mut palette.surface,
                "TEXT" => &mut palette.text,
                "SUBTLE" => &mut palette.muted,
                "BLUE" => &mut palette.primary,
                "CYAN" => &mut palette.accent,
                "GREEN" => &mut palette.success,
                "YELLOW" => &mut palette.warning,
                "RED" => &mut palette.danger,
                "SURFACE1" => &mut palette.selection,
                _ => continue,
            };
            *slot = color;
        }
        palette
    }

    /// The selected PDE theme's palette, or Mocha when there is none.
    pub fn load() -> Self {
        selected_theme().map_or(Self::MOCHA, |(_, raw)| Self::parse(&raw))
    }

    fn color(&self, role: Role) -> Color {
        match role {
            Role::Base => self.base,
            Role::Surface => self.surface,
            Role::Text => self.text,
            Role::Muted => self.muted,
            Role::Primary => self.primary,
            Role::Accent => self.accent,
            Role::Success => self.success,
            Role::Warning => self.warning,
            Role::Danger => self.danger,
            Role::Selection => self.selection,
        }
    }
}

/// The `KEY="#rrggbb"` colour assignments of a PDE theme file, read as data and never
/// sourced as shell; other lines and values are skipped.
pub fn theme_colors(raw: &str) -> impl Iterator<Item = (&str, Color)> {
    raw.lines().filter_map(|line| {
        let (key, value) = line.split_once('=')?;
        Some((key.trim(), hex(value.trim().trim_matches(['\'', '"']))?))
    })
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

/// The selected PDE theme's name and file contents, from the themes directory found
/// through `PDE_THEMES_DIR`, `PDE_ROOT`, the `theme` command on `PATH`, then the
/// current directory and its ancestors (each also tried with a `pde` child).
pub fn selected_theme() -> Option<(String, String)> {
    read_selected(&themes_dir()?)
}

fn read_selected(directory: &Path) -> Option<(String, String)> {
    let name = fs::read_to_string(directory.join("current")).ok()?;
    let name = name.trim();
    // The name becomes a path: no separators or dots.
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return None;
    }
    let raw = fs::read_to_string(directory.join(format!("{name}.sh"))).ok()?;
    Some((name.to_owned(), raw))
}

fn themes_dir() -> Option<PathBuf> {
    if let Some(directory) = std::env::var_os("PDE_THEMES_DIR") {
        return Some(directory.into());
    }
    if let Some(root) = std::env::var_os("PDE_ROOT") {
        return Some(Path::new(&root).join("presets/allc/themes"));
    }
    let found = |root: &Path| {
        let directory = root.join("presets/allc/themes");
        directory.join("current").is_file().then_some(directory)
    };
    // A normal PDE installation symlinks its theme command onto PATH.
    let from_path = std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths).find_map(|path| {
            let program = path.join("theme").canonicalize().ok()?;
            found(program.parent()?.parent()?)
        })
    });
    from_path.or_else(|| {
        let cwd = std::env::current_dir().ok()?;
        cwd.ancestors()
            .find_map(|ancestor| found(ancestor).or_else(|| found(&ancestor.join("pde"))))
    })
}

/// How many colours the terminal gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    /// `NO_COLOR`: only bold, dim, reverse and underline.
    Mono,
    /// The 16 ANSI colours, following the terminal's own palette.
    Ansi16,
    /// 24-bit, from the [`Palette`].
    TrueColor,
}

/// The resolved palette plus whether glyphs fall back to ASCII.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    /// Colour depth in use.
    pub depth: Depth,
    /// Status glyphs and markers use ASCII.
    pub ascii: bool,
    /// Colours used at [`Depth::TrueColor`].
    pub palette: Palette,
}

impl Theme {
    /// The theme for this process, read from the environment and the selected PDE
    /// theme once.
    pub fn get() -> &'static Theme {
        static THEME: OnceLock<Theme> = OnceLock::new();
        THEME.get_or_init(|| {
            Self::detect(
                std::env::var_os("NO_COLOR").as_deref(),
                std::env::var_os("TERM").as_deref(),
                std::env::var_os("TUI_FOOTER_PLAIN").as_deref(),
                Palette::load(),
            )
        })
    }

    /// `NO_COLOR` (non-empty) means Mono and ASCII; `TERM` linux/dumb means 16 colours,
    /// otherwise 24-bit; `TUI_FOOTER_PLAIN` (not `0`) means ASCII.
    // tmux and SSH often drop COLORTERM, and the apps always drew 24-bit, so it is the default.
    pub fn detect(
        no_color: Option<&OsStr>,
        term: Option<&OsStr>,
        plain: Option<&OsStr>,
        palette: Palette,
    ) -> Self {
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
            palette,
        }
    }

    /// The raw colour of a role; `Reset` in Mono.
    pub fn color(&self, role: Role) -> Color {
        match self.depth {
            Depth::Mono => Color::Reset,
            Depth::TrueColor => self.palette.color(role),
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
            (Depth::TrueColor, Role::Selection) => style
                .bg(self.palette.selection)
                .add_modifier(Modifier::BOLD),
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
            Palette::MOCHA,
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

    #[test]
    fn theme_file_fills_roles_and_missing_keys_stay_mocha() {
        let palette = Palette::parse(
            "THEME_NAME=\"x\"\nBASE='#102030'\n CYAN = \"#aabbcc\"\nRED=$(touch /tmp/nope)\nSUBTLE=#ééé",
        );
        assert_eq!(palette.base, Color::Rgb(16, 32, 48));
        assert_eq!(palette.accent, Color::Rgb(170, 187, 204));
        assert_eq!(palette.danger, mocha::RED, "shell is never run");
        assert_eq!(palette.muted, mocha::OVERLAY0);
        assert_eq!(palette.text, mocha::TEXT);
        assert_eq!(Palette::parse(""), Palette::MOCHA);
        let full = Theme::detect(None, None, None, palette);
        assert_eq!(full.style(Role::Base).bg, Some(Color::Rgb(16, 32, 48)));
        let ansi = Theme::detect(None, Some("linux".as_ref()), None, palette);
        assert_eq!(ansi.style(Role::Accent).fg, Some(Color::Cyan));
    }

    #[test]
    fn selected_theme_needs_current_and_a_safe_name() {
        let dir = std::env::temp_dir().join(format!("tuikit-theme-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("light.sh"), "BASE=\"#eff1f5\"\n").unwrap();
        let palette =
            |dir: &Path| read_selected(dir).map_or(Palette::MOCHA, |(_, raw)| Palette::parse(&raw));
        assert_eq!(palette(&dir), Palette::MOCHA, "no current file");
        fs::write(dir.join("current"), "../light\n").unwrap();
        assert_eq!(palette(&dir), Palette::MOCHA, "path in name");
        fs::write(dir.join("current"), "light\n").unwrap();
        assert_eq!(read_selected(&dir).unwrap().0, "light");
        assert_eq!(palette(&dir).base, Color::Rgb(0xef, 0xf1, 0xf5));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shipped_light_themes_give_light_base() {
        let themes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../presets/allc/themes");
        for name in ["catppuccin-latte", "solarized-light"] {
            let raw = fs::read_to_string(themes.join(format!("{name}.sh"))).unwrap();
            let Color::Rgb(r, g, b) = Palette::parse(&raw).base else {
                panic!("{name}: base is not RGB");
            };
            assert!(r > 200 && g > 200 && b > 200, "{name}");
        }
        assert_eq!(
            Palette::parse(&fs::read_to_string(themes.join("catppuccin-latte.sh")).unwrap())
                .selection,
            Color::Rgb(0xbc, 0xc0, 0xcc)
        );
    }
}
