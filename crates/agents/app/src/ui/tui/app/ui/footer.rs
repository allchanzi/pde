//! Factory data for the shared status line; no input or session side effects.
use super::{Mode, State, Theme};
use crate::app::config::Config;
use crate::contracts::attention::{AgentState, Rollup};
use ratatui::{Frame, layout::Rect, style::Color};
use rustline::{Palette, Rustline, Segment, Separators};

pub(crate) struct Footer<'a> {
    pub config: &'a Config,
    pub label: &'a str,
    pub accent: Color,
    pub state: Option<State>,
    /// Hook-derived rollup; shown instead of "running" while the process lives.
    pub attention: Option<Rollup>,
    pub context: &'a str,
    pub message: &'a str,
}

pub(crate) fn mode(mode: Mode, copy: bool, recorded: bool, theme: &Theme) -> (&'static str, Color) {
    if copy {
        ("COPY", theme.pink)
    } else if recorded || mode == Mode::Inspect {
        ("INSPECT", theme.yellow)
    } else {
        match mode {
            Mode::Insert => ("TERMINAL", theme.green),
            Mode::Scrollback => ("HISTORY", theme.pink),
            Mode::Overview => ("SETUP", theme.blue),
            _ => ("NORMAL", theme.blue),
        }
    }
}

fn process(state: Option<State>, compact: bool) -> &'static str {
    match (state, compact) {
        (None, _) => "Choose assistant",
        (Some(State::Idle), _) => "Not started",
        (Some(State::Starting), false) => "Process starting",
        (Some(State::Running), false) => "Process running",
        (Some(State::Stopping), false) => "Process stopping",
        (Some(State::Exited), _) => "Exited (no error)",
        (Some(State::Failed), _) => "Process failed",
        (Some(State::Cancelled), _) => "Session ended",
        (Some(State::Interrupted), _) => "Interrupted",
        (Some(State::Starting), true) => "Starting",
        (Some(State::Running), true) => "Running",
        (Some(State::Stopping), true) => "Stopping",
    }
}

pub(crate) fn draw(frame: &mut Frame<'_>, area: Rect, data: Footer<'_>, theme: &Theme) {
    let width = usize::from(area.width);
    let mut line = Rustline::new(
        Palette {
            base: theme.base,
            text: theme.text,
        },
        if data.config.ui.footer_plain {
            Separators::Plain
        } else {
            Separators::from_env()
        },
    )
    .left(
        Segment::new(data.label, theme.base, data.accent)
            .required()
            .max_width(12),
    );

    // Active messages take the space normally used by project/provider.
    if data.message.is_empty() {
        let cwd = &data.config.launch.cwd;
        let project = cwd.file_name().unwrap_or(cwd.as_os_str()).to_string_lossy();
        line = line.left(
            Segment::new(project, theme.base, theme.pink)
                .max_width(24)
                .min_width(3),
        );
        if let Some(provider) = data.config.launch.provider {
            let name = provider.short_name();
            line = line.left(Segment::new(name, theme.text, theme.surface).min_bar_width(80));
        }
    }
    let mut color = match data.state {
        Some(State::Failed | State::Interrupted) => theme.red,
        Some(State::Starting | State::Stopping) => theme.yellow,
        _ => theme.blue,
    };
    let mut text = process(data.state, width < 60).to_owned();
    let mut bold = false;
    if data.state == Some(State::Running)
        && let Some(rollup) = data
            .attention
            .as_ref()
            .filter(|r| r.state != AgentState::Unknown)
    {
        text = format!("{} {}", rollup.state.badge(), rollup.state.label());
        if rollup.state == AgentState::Blocked && width >= 80 && !rollup.reason.is_empty() {
            text = format!("{text} · {}", rollup.reason);
        }
        (color, bold) = match rollup.state {
            AgentState::Blocked => (theme.red, true),
            AgentState::Done => (theme.green, true),
            _ => (theme.blue, false),
        };
    }
    line.right(
        Segment::new(text, theme.base, color)
            .required()
            .max_width(40)
            .bold(bold),
    )
    .center(
        if data.message.is_empty() {
            data.context
        } else {
            data.message
        },
        if data.message.is_empty() {
            theme.text
        } else {
            theme.yellow
        },
    )
    .draw(frame, area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clients::Provider;
    use ratatui::{Terminal, backend::TestBackend, text::Span};

    fn render(width: u16, state: Option<State>, message: &str, plain: bool) -> String {
        let theme = Theme::default();
        let mut config = Config::parse(Vec::<std::ffi::OsString>::new()).unwrap();
        config.launch.cwd = "/tmp/项目e\u{301}very-long-project-name-with-more-text".into();
        config.launch.provider = Some(Provider::Codex);
        config.ui.footer_plain = plain;
        let mut terminal = Terminal::new(TestBackend::new(width, 1)).unwrap();
        terminal
            .draw(|f| {
                draw(
                    f,
                    f.area(),
                    Footer {
                        config: &config,
                        label: "NORMAL",
                        accent: theme.blue,
                        state,
                        attention: None,
                        context: "Factory controls",
                        message,
                    },
                    &theme,
                )
            })
            .unwrap();
        let mut output = String::new();
        let mut x = 0;
        while x < width {
            let symbol = terminal.backend().buffer()[(x, 0)].symbol();
            output.push_str(symbol);
            x += Span::raw(symbol).width().max(1) as u16;
        }
        output
    }

    #[test]
    fn responsive_bar_keeps_mode_and_real_state_with_unicode_project() {
        for width in [100, 60, 40] {
            let output = render(width, Some(State::Running), "", false);
            assert!(output.starts_with(" NORMAL "), "{output}");
            assert!(
                output.ends_with(if width < 60 {
                    "Running "
                } else {
                    "Process running "
                }),
                "{output}"
            );
            assert!(output.contains("项目e\u{301}"), "{output}");
            assert_eq!(output.contains("Codex"), width == 100);
        }
        for width in 0..20 {
            let _ = render(width, Some(State::Failed), "error", false);
        }
    }

    #[test]
    fn messages_displace_optional_segments_and_plain_has_no_powerline() {
        for width in [100, 60, 40] {
            let output = render(width, Some(State::Failed), "Error: PTY closed", true);
            assert!(output.contains("Error: PTY"), "{output}");
            assert!(output.ends_with("Process failed "), "{output}");
            assert!(!output.contains("Codex"));
            assert!(!output.contains(['', '']));
            assert!(!output.contains("项目"));
        }
        for (state, expected) in [
            (None, "Choose assistant"),
            (Some(State::Idle), "Not started"),
            (Some(State::Starting), "Process starting"),
            (Some(State::Stopping), "Process stopping"),
            (Some(State::Exited), "Exited (no error)"),
            (Some(State::Cancelled), "Session ended"),
            (Some(State::Interrupted), "Interrupted"),
        ] {
            assert!(render(100, state, "", false).contains(expected));
        }
    }

    #[test]
    fn running_process_shows_attention_and_blocked_reason_when_wide() {
        use crate::contracts::attention::{AgentState, Rollup};
        let theme = Theme::default();
        let config = Config::parse(Vec::<std::ffi::OsString>::new()).unwrap();
        let draw_with = |width: u16, state: AgentState| {
            let mut terminal = Terminal::new(TestBackend::new(width, 1)).unwrap();
            terminal
                .draw(|f| {
                    draw(
                        f,
                        f.area(),
                        Footer {
                            config: &config,
                            label: "NORMAL",
                            accent: theme.blue,
                            state: Some(State::Running),
                            attention: Some(Rollup {
                                state,
                                agent: "main".into(),
                                reason: "Approval: Bash".into(),
                            }),
                            context: "",
                            message: "",
                        },
                        &theme,
                    )
                })
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
        };
        assert!(draw_with(120, AgentState::Blocked).contains("Needs you · Approval: Bash"));
        let narrow = draw_with(60, AgentState::Blocked);
        assert!(
            narrow.contains("Needs you") && !narrow.contains("Approval"),
            "{narrow}"
        );
        assert!(draw_with(100, AgentState::Done).contains("Done"));
        assert!(draw_with(100, AgentState::Unknown).contains("Process running"));
    }

    #[test]
    fn copy_and_read_only_modes_override_assistant_input() {
        let theme = Theme::default();
        assert_eq!(mode(Mode::Insert, true, true, &theme), ("COPY", theme.pink));
        assert_eq!(
            mode(Mode::Insert, false, true, &theme),
            ("INSPECT", theme.yellow)
        );
        assert_eq!(
            mode(Mode::Insert, false, false, &theme),
            ("TERMINAL", theme.green)
        );
        assert_eq!(mode(Mode::Scrollback, false, false, &theme).0, "HISTORY");
    }
}
