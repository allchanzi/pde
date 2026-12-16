impl CreateProjectState {
    pub fn lines(&self, theme: &Theme) -> Vec<Line<'static>> {
        if self.field == Field::Layout && self.confirm == ConfirmState::Editing {
            let mut lines = vec![
                Line::from(Span::styled("Edit layout", theme.help_title())),
                Line::default(),
            ];
            lines.extend(self.layout_lines(theme));
            return lines;
        }
        let mut lines = vec![
            Line::from(Span::styled(self.title(), theme.help_title())),
            Line::default(),
            field_line("Name", &self.name, self.field == Field::Name, theme),
            self.ghost(field_line("Path", &self.path, self.field == Field::Path, theme), Field::Path, &self.path, theme),
            self.ghost(
                field_line("Base branch", &self.base_branch, self.field == Field::BaseBranch, theme),
                Field::BaseBranch,
                &self.base_branch,
                theme,
            ),
            field_line("Multiplexer", &if self.multiplexers.is_empty() {
                "None installed (tmux/zellij)".into()
            } else {
                self.multiplexers.iter().enumerate().map(|(index, name)| if index == self.selected_multiplexer { format!("[{name}]") } else { name.clone() }).collect::<Vec<_>>().join(" / ")
            }, self.field == Field::Multiplexer, theme),
            capability_line(self, theme),
            field_line(
                "Layout",
                "tabs and terminal panes",
                self.field == Field::Layout,
                theme,
            ),
            Line::default(),
        ];
        lines.extend(self.layout_lines(theme));
        if self.confirm == ConfirmState::ConfirmCreate {
            lines.extend([
                Line::default(),
                Line::from(Span::styled(
                    if self.edit_slug.is_some() { "Save project changes?" } else { "Create this project?" },
                    theme.help_title(),
                )),
            ]);
        }
        lines
    }

    /// Appends the dimmed rest of the suggestion after the typed value of the active field.
    fn ghost(&self, mut line: Line<'static>, field: Field, value: &str, theme: &Theme) -> Line<'static> {
        if let Some(rest) = self.suggestion.as_deref().and_then(|full| full.strip_prefix(value))
            && self.field == field
        {
            line.push_span(Span::styled(rest.to_string(), theme.muted()));
        }
        line
    }

    /// What to type, if anything, and the keys of the current state.
    pub fn footer_help(&self) -> (&'static str, &'static [Binding]) {
        const YES_NO: &[Binding] = &[
            Binding::new("y", "yes"),
            Binding::new("n", "no"),
            Binding::new("?", "help").priority(PINNED),
        ];
        const CLOSE: Binding = Binding::new("Esc", "close (kept)");
        if self.confirm == ConfirmState::ConfirmCreate {
            return (if self.edit_slug.is_some() { "Save changes?" } else { "Create project?" }, YES_NO);
        }
        if self.confirm == ConfirmState::ConfirmDiscard {
            return ("Discard unsaved changes?", &YES_NO[..2]);
        }
        if self.pending_n {
            return ("Add:", const { &[Binding::new("p", "pane"), Binding::new("r", "row"), Binding::new("Esc", "cancel")] });
        }
        if self.pending_delete {
            return (
                "Delete:",
                const { &[Binding::new("p", "pane"), Binding::new("r", "row"), Binding::new("w", "whole tab"), Binding::new("Esc", "cancel")] },
            );
        }
        if let Some(picker) = &self.new_pane_picker {
            return if picker.search.input().is_some() {
                ("Type search", const { &[Binding::new("Enter", "find"), Binding::new("Esc", "close")] })
            } else {
                (
                    "",
                    const { &[
                        Binding::new("Enter", "add preset"),
                        Binding::new("j/k/↑/↓", "select"),
                        Binding::new("/", "search"),
                        Binding::new("n/N", "matches"),
                        Binding::new("Esc", "close"),
                        Binding::new("?", "help"),
                    ] },
                )
            };
        }
        if let Some(finder) = &self.finder {
            return finder.footer_help();
        }
        if self.field == Field::Path {
            return (
                "Type path",
                const { &[
                    Binding::new("→", "accept suggestion"),
                    Binding::new("Ctrl+F", "browse folders"),
                    Binding::new("Enter/Tab", "next"),
                    Binding::new("Shift+Tab", "previous"),
                    CLOSE,
                ] },
            );
        }
        if self.field == Field::BaseBranch {
            return (
                "Type branch",
                const { &[
                    Binding::new("→", "accept suggestion"),
                    Binding::new("Ctrl+F", "pick branch"),
                    Binding::new("Enter/Tab", "next"),
                    Binding::new("Shift+Tab", "previous"),
                    CLOSE,
                ] },
            );
        }
        if self.field == Field::Layout {
            return match self.layout_mode {
                LayoutEditMode::Navigate => (
                    "",
                    const { &[
                        Binding::new("Tab", "next"),
                        Binding::new("Shift+Tab", "back"),
                        Binding::new("Enter", "review"),
                        Binding::new("?", "help"),
                        CLOSE,
                        Binding::new("q", "discard"),
                    ] },
                ),
                LayoutEditMode::EditCommand => ("Type pane command", const { &[Binding::new("Enter", "finish"), CLOSE] }),
            };
        }
        if self.in_text_field() {
            return ("Type value", const { &[Binding::new("Enter/Tab", "next"), Binding::new("Shift+Tab", "previous"), CLOSE] });
        }
        (
            "",
            const { &[
                Binding::new("Enter/Tab", "next"),
                Binding::new("Shift+Tab", "previous"),
                Binding::new("?", "help"),
                CLOSE,
                Binding::new("q", "discard"),
            ] },
        )
    }

    pub fn active_help_lines(&self, theme: &Theme) -> Vec<Line<'static>> {
        const FORM_KEYS: &[Binding] = &[
            Binding::new("Enter/Tab", "next field; review from Layout"),
            Binding::new("Shift+Tab", "previous field"),
            Binding::new("Ctrl+F", "in Path / Base branch: browse and search"),
            Binding::new("→", "accept suggestion"),
            Binding::new("Esc", "close; changes are kept for the next open"),
            Binding::new("q", "discard"),
            Binding::new("?", "toggle help"),
            Binding::new("←/→ Space", "choose installed multiplexer"),
            Binding::new("Space", "toggle capability"),
            Binding::new("h/l", "select capability"),
            Binding::new("r/p", "toggle rtui / pantsui"),
        ];
        const LAYOUT_KEYS: &[Binding] = &[
            Binding::new("o", "open tab presets"),
            Binding::new("o f", "full-development (replaces layout with 7 tabs by role)"),
            Binding::new("n r", "new row inside current tab"),
            Binding::new("n p", "new pane in current row"),
            Binding::new("d w", "delete whole tab"),
            Binding::new("d r", "delete selected row"),
            Binding::new("d p", "delete selected pane"),
            Binding::new("h/l", "previous/next pane"),
            Binding::new("j/k", "next/previous row"),
            Binding::new("[ / ]", "previous/next tab"),
            Binding::new("i", "edit selected pane command"),
            Binding::new("Backspace", "delete command character in edit mode"),
            Binding::new("+/-", "increase/decrease selected pane ratio"),
            Binding::new("{/}", "decrease/increase selected row ratio"),
        ];
        let heading = |text: &str| Line::from(Span::styled(text.to_string(), theme.help_title()));
        let current = |title: &str| {
            let (text, keys) = self.footer_help();
            let mut lines = vec![heading(title)];
            if !text.is_empty() {
                lines.push(prose(text, theme));
            }
            lines.extend(help_lines(keys, theme));
            lines
        };
        if self.finder.is_some() {
            let mut lines = current("Finder");
            lines.push(prose("/ searches names (smartcase); n/N visit matches and wrap.", theme));
            lines.push(prose("Esc closes the picker unchanged, also while typing a search.", theme));
            return lines;
        }
        if self.new_pane_picker.is_some() {
            let mut lines = current("Tab preset picker");
            lines.extend([
                prose("/ searches preset names and descriptions; Enter finds a match.", theme),
                prose("Search uses smartcase; n/N visit matches and wrap at either end.", theme),
                prose("Esc closes the picker, also while typing a search.", theme),
                prose("Outside search, a preset's shortcut adds it immediately.", theme),
            ]);
            return lines;
        }
        if self.confirm == ConfirmState::ConfirmCreate {
            return current(if self.edit_slug.is_some() { "Save project changes?" } else { "Create project?" });
        }
        let mut lines = vec![heading(if self.edit_slug.is_some() { "Edit project keys" } else { "Create project keys" })];
        lines.extend(help_lines(FORM_KEYS, theme));
        if self.edit_slug.is_some() {
            lines.push(prose("Layout changes apply when you start a new session.", theme));
        }
        lines.push(Line::default());
        lines.push(Line::from(Span::styled("Layout editor", theme.title())));
        lines.extend(help_lines(LAYOUT_KEYS, theme));
        lines.extend([
            prose("Presets: editor, ide, git, docker, rtui, pantsui, k9s, monitor", theme),
            Line::default(),
            Line::from(Span::styled("Model", theme.title())),
            prose("Tab = screen (tmux window); row = horizontal band; pane = terminal.", theme),
            prose("Commands are started in their pane; blank command opens a shell.", theme),
        ]);
        lines
    }

    fn layout_lines(&self, theme: &Theme) -> Vec<Line<'static>> {
        let mut lines = vec![];
        if self.layout_unknown {
            lines.extend([
                Line::from(Span::styled("The current layout file could not be read.", theme.help_title())),
                prose("It is kept unless you change the layout here.", theme),
                Line::default(),
            ]);
        }
        let count = self.layout.len();
        lines.push(Line::from(Span::styled(
            format!("Layout · {count} tab{}", if count == 1 { "" } else { "s" }),
            theme.title(),
        )));
        for (index, tab) in self.layout.iter().enumerate() {
            let selected = index == self.selected_tab;
            let text = format!(
                "{}{:>2} {:<16} {}",
                if selected { theme.marker(true) } else { "  " },
                index + 1,
                tab.name,
                tab_summary(tab)
            );
            lines.push(if selected { Line::from(Span::styled(text, theme.selected())) } else { Line::from(text) });
        }
        if self.field == Field::Layout && self.confirm == ConfirmState::Editing {
            lines.push(Line::default());
            const MOVE_KEYS: &[Binding] = &[
                Binding::new("←/→", "pane"),
                Binding::new("↑/↓", "row"),
                Binding::new("[ / ]", "tab"),
                Binding::new("o", "open tab presets"),
                Binding::new("n p / n r", "new pane / row"),
                Binding::new("i", "edit pane command"),
                Binding::new("d p/r/w", "delete pane / row / tab"),
                Binding::new("+/-", "pane width"),
                Binding::new("{/}", "row height"),
            ];
            let notes: &[&str] = if self.layout_mode == LayoutEditMode::EditCommand {
                &["Editing selected pane command", "Type a command; leave blank for a shell."]
            } else if self.pending_n {
                &["Add a terminal at the end of this row", "or a new row at the bottom of this tab."]
            } else if self.pending_delete {
                &["Delete the selected pane, its row,", "or the whole tab."]
            } else {
                lines.extend(help_lines(MOVE_KEYS, theme));
                &[]
            };
            lines.extend(notes.iter().map(|note| prose(*note, theme)));
        }
        lines
    }

}

/// A tab's programs in one line: `│` between side-by-side panes, `/` between rows.
fn tab_summary(tab: &LayoutTab) -> String {
    if tab.preset == Some(LayoutPreset::Ide) {
        // The IDE preset has three panes; its fourth layout slot is unused.
        let command = |row: usize, pane: usize| program_name(&tab.rows[row].panes[pane].command);
        return format!("{} │ {} / {}", command(0, 0), command(0, 1), command(1, 1));
    }
    tab.rows
        .iter()
        .map(|row| row.panes.iter().map(|pane| program_name(&pane.command)).collect::<Vec<_>>().join(" │ "))
        .collect::<Vec<_>>()
        .join(" / ")
}

fn capability_line(state: &CreateProjectState, theme: &Theme) -> Line<'static> {
    let active = state.field == Field::Capabilities;
    let prefix = if active { theme.marker(true) } else { "  " };
    let label_style = if active {
        theme.help_title()
    } else {
        theme.title()
    };
    let rtui_selected = active && state.selected_capability == CapabilityChoice::Rtui;
    let pantsui_selected = active && state.selected_capability == CapabilityChoice::Pantsui;
    let rtui_style = if rtui_selected {
        theme.selected()
    } else {
        theme.title()
    };
    let pantsui_style = if pantsui_selected {
        theme.selected()
    } else {
        theme.title()
    };
    let rtui_mark = if state.enable_rtui { "[x]" } else { "[ ]" };
    let pantsui_mark = if state.enable_pantsui { "[x]" } else { "[ ]" };
    Line::from(vec![
        Span::styled(format!("{prefix}{:<12}", "Capabilities"), label_style),
        Span::styled(format!("{rtui_mark} rtui{}", if state.available_rtui { "" } else { " (not installed)" }), rtui_style),
        Span::raw("  "),
        Span::styled(format!("{pantsui_mark} pantsui{}", if state.available_pantsui { "" } else { " (not installed)" }), pantsui_style),
    ])
}
