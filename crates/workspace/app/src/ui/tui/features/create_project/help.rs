impl CreateProjectState {
    pub fn lines(&self, theme: &UiTheme) -> Vec<Line<'static>> {
        if self.field == Field::Layout && self.confirm == ConfirmState::Editing {
            let mut lines = vec![
                Line::from(Span::styled("Edit layout", theme.help_title())),
                theme.shortcut_line(""),
            ];
            lines.extend(self.layout_lines(theme));
            return lines;
        }
        let mut lines = vec![
            Line::from(Span::styled(self.title(), theme.help_title())),
            theme.shortcut_line(""),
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
            theme.shortcut_line(""),
        ];
        lines.extend(self.layout_lines(theme));
        if self.confirm == ConfirmState::ConfirmCreate {
            lines.extend([
                theme.shortcut_line(""),
                Line::from(Span::styled(
                    if self.edit_slug.is_some() { "Save project changes?" } else { "Create this project?" },
                    theme.help_title(),
                )),
            ]);
        }
        lines
    }

    /// Appends the dimmed rest of the suggestion after the typed value of the active field.
    fn ghost(&self, mut line: Line<'static>, field: Field, value: &str, theme: &UiTheme) -> Line<'static> {
        if let Some(rest) = self.suggestion.as_deref().and_then(|full| full.strip_prefix(value))
            && self.field == field
        {
            line.push_span(Span::styled(rest.to_string(), theme.muted()));
        }
        line
    }

    pub fn footer_help(&self) -> &'static str {
        if self.confirm == ConfirmState::ConfirmCreate {
            return if self.edit_slug.is_some() { "Save changes? [y]es / [n]o • [?] help" } else { "Create project? [y]es / [n]o • [?] help" };
        }
        if self.confirm == ConfirmState::ConfirmDiscard {
            return "Discard unsaved changes? [y]es / [n]o";
        }
        if self.pending_n {
            return "Add: [p]ane / [r]ow • [Esc] cancel";
        }
        if self.pending_delete {
            return "Delete: [p]ane / [r]ow / [w] whole tab • [Esc] cancel";
        }
        if let Some(picker) = &self.new_pane_picker {
            return if picker.search.input().is_some() {
                "Type search • [Enter] find • [Esc] cancel search"
            } else {
                "[Enter] add preset • [j/k/↑/↓] select • [/] search • [n/N] matches • [Esc] back • [?] help"
            };
        }
        if let Some(finder) = &self.finder {
            return finder.footer_help();
        }
        if self.field == Field::Path {
            return "Type path • [→] accept suggestion • [Ctrl+F] browse folders • [Enter/Tab] next • [Shift+Tab] previous • [Esc] cancel";
        }
        if self.field == Field::BaseBranch {
            return "Type branch • [→] accept suggestion • [Ctrl+F] pick branch • [Enter/Tab] next • [Shift+Tab] previous • [Esc] cancel";
        }
        if self.field == Field::Layout {
            return match self.layout_mode {
                LayoutEditMode::Navigate => "[Tab] next • [Shift+Tab] back • [Enter] review • [?] help • [Esc] cancel",
                LayoutEditMode::EditCommand => "Type pane command • [Enter/Esc] finish",
            };
        }
        if self.in_text_field() {
            return "Type value • [Enter/Tab] next • [Shift+Tab] previous • [Esc] cancel";
        }
        "[Enter/Tab] next • [Shift+Tab] previous • [?] help • [Esc] cancel"
    }

    pub fn active_help_lines(&self, theme: &UiTheme) -> Vec<Line<'static>> {
        if self.finder.is_some() {
            return vec![
                Line::from(Span::styled("Finder", theme.help_title())),
                theme.shortcut_line(self.footer_help()),
                theme.shortcut_line("[/] search names (smartcase); [n/N] visits matches and wraps."),
                theme.shortcut_line("[Esc] leaves search first, then closes the picker unchanged."),
            ];
        }
        if self.new_pane_picker.is_some() {
            return vec![
                Line::from(Span::styled("Tab preset picker", theme.help_title())),
                theme.shortcut_line(self.footer_help()),
                theme.shortcut_line("[/] search preset names and descriptions; [Enter] finds a match."),
                theme.shortcut_line("Search uses smartcase; [n/N] visits matches and wraps at either end."),
                theme.shortcut_line("[Esc] leaves search first, then closes the picker."),
                theme.shortcut_line("Outside search, a preset's shortcut adds it immediately."),
            ];
        }
        if self.confirm == ConfirmState::ConfirmCreate {
            return vec![
                Line::from(Span::styled(if self.edit_slug.is_some() { "Save project changes?" } else { "Create project?" }, theme.help_title())),
                theme.shortcut_line(if self.edit_slug.is_some() { "[y]es — save changes" } else { "[y]es — create project" }),
                theme.shortcut_line("[n]o — return to editing"),
                theme.shortcut_line("[?] toggle help"),
            ];
        }
        if self.edit_slug.is_some() {
            return vec![
                Line::from(Span::styled("Edit project shortcuts", theme.help_title())),
                theme.shortcut_line("[Enter/Tab] next field; review from Layout"),
                theme.shortcut_line("[Shift+Tab] previous field • [Esc] cancel • [?] help"),
                theme.shortcut_line("[Ctrl+F] in Path / Base branch: browse and search • [→] accept suggestion"),
                theme.shortcut_line("[←/→] / [Space] choose multiplexer"),
                theme.shortcut_line("[Space] toggle capability • [h/l] select • [r]tui / [p]antsui"),
                theme.shortcut_line("Layout changes apply when you start a new session."),
            ];
        }
        vec![
            Line::from(Span::styled("Create project shortcuts", theme.help_title())),
            theme.shortcut_line(""),
            theme.shortcut_line("[Enter/Tab] next field; review from Layout"),
            theme.shortcut_line("[Shift+Tab] previous field"),
            theme.shortcut_line("[Ctrl+F] in Path / Base branch: browse and search • [→] accept suggestion"),
            theme.shortcut_line("[Esc] cancel / finish editing"),
            theme.shortcut_line("[?] toggle help"),
            theme.shortcut_line("[←/→] / [Space] choose installed multiplexer"),
            theme.shortcut_line("[Space] toggle capability • [h/l] select • [r]tui / [p]antsui"),
            theme.shortcut_line(""),
            Line::from(Span::styled("Layout editor", theme.title())),
            theme.shortcut_line("[o]pen tab presets"),
            theme.shortcut_line("[n]ew [r]ow inside current tab"),
            theme.shortcut_line("[n]ew [p]ane in current row"),
            theme.shortcut_line("[d]elete selected [w] whole tab"),
            theme.shortcut_line("[d]elete selected [r]ow"),
            theme.shortcut_line("[d]elete selected [p]ane"),
            theme.shortcut_line("Presets: editor, ide, git, docker, rtui, pantsui, k9s, monitor"),
            theme.shortcut_line("[o] then [f]: full-development (replaces layout with 7 tabs by role)"),
            theme.shortcut_line("[h/l] previous/next pane"),
            theme.shortcut_line("[j/k] next/previous row"),
            theme.shortcut_line("[Left bracket/Right bracket] previous/next tab"),
            theme.shortcut_line("[i]nsert/edit selected pane command"),
            theme.shortcut_line("type              In edit mode: write pane command"),
            theme.shortcut_line("[Backspace] delete command character in edit mode"),
            theme.shortcut_line("[+/-] increase/decrease selected pane ratio"),
            theme.shortcut_line("[{/}] decrease/increase selected row ratio"),
            theme.shortcut_line(""),
            Line::from(Span::styled("Model", theme.title())),
            theme.shortcut_line("Tab = screen (tmux window); row = horizontal band; pane = terminal."),
            theme.shortcut_line("Commands are started in their pane; blank command opens a shell."),
        ]
    }

    fn layout_lines(&self, theme: &UiTheme) -> Vec<Line<'static>> {
        let mut lines = vec![];
        if self.layout_unknown {
            lines.extend([
                Line::from(Span::styled("The current layout file could not be read.", theme.help_title())),
                theme.shortcut_line("It is kept unless you change the layout here."),
                theme.shortcut_line(""),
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
                "{} {:>2} {:<16} {}",
                if selected { ">" } else { " " },
                index + 1,
                tab.name,
                tab_summary(tab)
            );
            lines.push(if selected { Line::from(Span::styled(text, theme.selected())) } else { Line::from(text) });
        }
        if self.field == Field::Layout && self.confirm == ConfirmState::Editing {
            lines.push(theme.shortcut_line(""));
            let hints: &[&str] = if self.layout_mode == LayoutEditMode::EditCommand {
                &["Editing selected pane command", "Type a command; leave blank for a shell."]
            } else if self.pending_n {
                &["Add a terminal at the end of this row", "or a new row at the bottom of this tab."]
            } else if self.pending_delete {
                &["Delete the selected pane, its row,", "or the whole tab."]
            } else {
                &[
                    "Move: [←/→] pane • [↑/↓] row",
                    "Tabs: left/right bracket keys",
                    "Add: [o]pen tab presets",
                    "     [n]ew [p]ane / [n]ew [r]ow",
                    "Edit: [i]nsert pane command",
                    "Remove: [d]elete [p]ane/[r]ow/[w] tab",
                    "Size: [+/-] pane width • [{/}] row height",
                ]
            };
            lines.extend(hints.iter().map(|hint| theme.shortcut_line(hint)));
        }
        lines
    }

}

/// A tab's programs in one line: `│` between side-by-side panes, `/` between rows.
fn tab_summary(tab: &LayoutTab) -> String {
    if tab.preset == Some(LayoutPreset::Ide) {
        // The IDE preset has three panes; its fourth layout slot is unused.
        let command = |row: usize, pane: usize| program(&tab.rows[row].panes[pane].command);
        return format!("{} │ {} / {}", command(0, 0), command(0, 1), command(1, 1));
    }
    tab.rows
        .iter()
        .map(|row| row.panes.iter().map(|pane| program(&pane.command)).collect::<Vec<_>>().join(" │ "))
        .collect::<Vec<_>>()
        .join(" / ")
}

/// The program a pane command starts, for summaries: `${EDITOR:-nvim} .` -> `nvim`,
/// `if command -v htop ...` -> `htop`, blank -> `shell`.
fn program(command: &str) -> String {
    if let Some(default) = command.split(":-").nth(1).and_then(|rest| rest.split('}').next()) {
        return default.to_string();
    }
    let name = command
        .split_whitespace()
        .find(|word| !matches!(*word, "if" | "command" | "-v" | "eval" | "exec"))
        .unwrap_or("shell")
        .trim_matches(['"', '\'', ';']);
    match name.chars().count() {
        length if length > 18 => name.chars().take(17).chain(['…']).collect(),
        _ => name.to_string(),
    }
}

fn capability_line(state: &CreateProjectState, theme: &UiTheme) -> Line<'static> {
    let active = state.field == Field::Capabilities;
    let prefix = if active { "> " } else { "  " };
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
