//! Contextual hints and a help layer that never changes the underlying input focus.
use super::{actions, config::Config, input::Navigation, theme::Theme, ui::Mode, vim::Focus};
use crate::presentation::texts;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::{Clear, Paragraph},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Context {
    #[default]
    Startup,
    Terminal,
    Snapshot,
    List,
    Detail,
    Map,
    MapOverview,
    MapMessages,
    MapContent,
    Menu,
    Form,
    Settings,
    Workflow,
}
impl Context {
    pub fn title(self) -> &'static str {
        match self {
            Self::Startup => texts::help::OPEN_PROJECT,
            Self::Terminal => texts::help::ASSISTANT_INPUT,
            Self::Snapshot => texts::help::TERMINAL_HISTORY,
            Self::List => texts::help::RECORD_LIST,
            Self::Detail => texts::help::READ_ONLY_DETAIL,
            Self::Map => texts::help::COMMUNICATION_MAP,
            Self::MapOverview => texts::help::MAP_OVERVIEW,
            Self::MapMessages => texts::help::MAP_MESSAGES,
            Self::MapContent => texts::help::MAP_MESSAGE_CONTENT,
            Self::Menu => texts::help::ACTIONS,
            Self::Form => texts::help::CHANGE_PROJECT,
            Self::Settings => texts::help::SESSION_SETTINGS,
            Self::Workflow => texts::help::DESIGN_WORKFLOW,
        }
    }
}
pub(crate) fn context(nav: &Navigation) -> Context {
    if nav.ux.setup.form.is_some() {
        Context::Form
    } else if nav.ux.setup.settings.is_some() {
        Context::Settings
    } else if nav.ux.menu.is_some() {
        Context::Menu
    } else if nav.workflow_visible && nav.workflow.is_some() {
        Context::Workflow
    } else if nav.editor.map.active {
        match nav.editor.map.context() {
            crate::presentation::MapContext::Map => Context::Map,
            crate::presentation::MapContext::MapOverview => Context::MapOverview,
            crate::presentation::MapContext::MapMessages => Context::MapMessages,
            crate::presentation::MapContext::MapContent => Context::MapContent,
        }
    } else if !nav.has_session && !nav.inspector.open {
        Context::Startup
    } else if nav.vim {
        match nav.editor.focus {
            Focus::List => Context::List,
            Focus::Detail => Context::Detail,
            Focus::Terminal if nav.mode() == Mode::Insert => Context::Terminal,
            Focus::Terminal => Context::Snapshot,
        }
    } else if nav.inspector.main_agent.is_some() {
        Context::Detail
    } else if nav.mode() == Mode::Inspect {
        if nav.inspector.expanded {
            Context::Detail
        } else {
            Context::List
        }
    } else if nav.mode() == Mode::Insert {
        Context::Terminal
    } else {
        Context::Snapshot
    }
}

pub(crate) fn control(ch: char) -> String {
    format!("Ctrl+{}", ch.to_ascii_lowercase())
}
pub(crate) fn leader(ch: char) -> String {
    if ch == ' ' || ch == '\0' {
        "Space".into()
    } else {
        ch.to_string()
    }
}

pub(crate) fn shortcut(index: usize, config: &Config) -> String {
    if index == 13 {
        return "Alt+m".into();
    }
    if index == 4 {
        return "Alt+y".into();
    }
    if !config.ui.vim {
        return String::new();
    }
    let suffix = match index {
        0 => "r",
        1 => "a",
        2 => "g",
        3 => "t",
        5 => ",",
        8 => "n",
        14 => "s",
        15 => "k",
        _ => "",
    };
    if !suffix.is_empty() {
        format!("{} {suffix}", leader(config.ui.vim_leader))
    } else if !actions::MENU[index].command.is_empty() {
        format!(":{}", actions::MENU[index].command)
    } else {
        String::new()
    }
}

/// Drop secondary actions as whole units, keeping the way back and Help visible.
pub(crate) fn fit(mut parts: Vec<String>, width: u16) -> String {
    while Span::raw(parts.join("   ")).width() > usize::from(width) && parts.len() > 2 {
        parts.remove(parts.len() - 2);
    }
    if Span::raw(parts.join("   ")).width() <= usize::from(width) {
        parts.join("   ")
    } else {
        parts
            .last()
            .filter(|p| Span::raw(p.as_str()).width() <= usize::from(width))
            .cloned()
            .unwrap_or_default()
    }
}
/// `parts` in priority order: each is kept whole if it still fits, else skipped.
pub(crate) fn fit_priority(parts: &[String], width: u16) -> String {
    let mut line = String::new();
    for part in parts {
        let next = if line.is_empty() {
            part.clone()
        } else {
            format!("{line}  {part}")
        };
        if Span::raw(next.as_str()).width() <= usize::from(width) {
            line = next;
        }
    }
    line
}
pub(crate) fn hints(ctx: Context, config: &Config, width: u16, active: bool) -> String {
    let back = if config.ui.vim { "Ctrl+o" } else { "Esc" };
    let first = match ctx {
        Context::Startup => texts::help::ENTER_ACTIVATE_TAB_SELECT_1.into(),
        Context::Terminal if config.ui.vim => texts::fill(
            texts::help::VIM_CONTROLS_HINT,
            &[("prefix", &control(config.ui.vim_window_prefix))],
        ),
        Context::Terminal => texts::fill(
            texts::help::CONTROLS_HINT,
            &[("menu", &super::shortcuts::label(config.ui.menu_key))],
        ),
        Context::Snapshot if active && config.ui.vim => texts::help::I_TYPE_TO_ASSISTANT.into(),
        Context::Snapshot if active => texts::help::ENTER_TYPE_TO_ASSISTANT.into(),
        Context::Snapshot if config.ui.vim => texts::help::ENTER_START_THE_ASSISTANT_AGAIN.into(),
        Context::Snapshot => texts::fill(
            texts::help::NEW_SESSION_HINT,
            &[("menu", &super::shortcuts::label(config.ui.menu_key))],
        ),
        Context::List => texts::help::ENTER_OPEN_RECORD.into(),
        Context::Detail | Context::MapContent => {
            texts::fill(texts::help::BACK_HINT, &[("back", &back)])
        }
        Context::Map => texts::help::ENTER_DETAILS.into(),
        Context::MapOverview => texts::help::I_GO_TO_CHAT.into(),
        Context::MapMessages => texts::help::ENTER_INPUT_OUTPUT.into(),
        Context::Form if config.ui.vim => texts::help::I_EDIT_ENTER_APPLY_ESC.into(),
        Context::Form => texts::help::ENTER_APPLY_ESC_DISCARD.into(),
        Context::Settings => texts::help::TAB_SELECT_ENTER_CHANGE_APPLY.into(),
        Context::Menu => texts::help::ENTER_RUN_ACTION.into(),
        Context::Workflow => String::new(),
    };
    let mut parts = vec![first];
    match ctx {
        Context::Map => parts.extend([
            texts::help::I_CHAT.into(),
            texts::help::C_CONNECTIONS.into(),
        ]),
        Context::MapOverview | Context::MapMessages => {
            parts.push(texts::fill(texts::help::BACK_HINT, &[("back", &back)]))
        }
        Context::List => parts.push(texts::fill(texts::help::BACK_HINT, &[("back", &back)])),
        Context::Detail | Context::MapContent => parts.push(texts::help::J_K_SCROLL.into()),
        _ => {}
    }
    if !matches!(ctx, Context::Form | Context::Settings) && ctx != Context::Terminal {
        parts.push(texts::fill(
            texts::help::ACTIONS_HINT,
            &[("menu", &super::shortcuts::label(config.ui.menu_key))],
        ));
    }
    parts.push(texts::fill(
        texts::help::HELP_HINT,
        &[("help", &super::shortcuts::label(config.ui.help_key))],
    ));
    fit(parts, width)
}

#[derive(Default)]
pub(crate) struct Help {
    pub context: Context,
    pages: Vec<(&'static str, Vec<String>)>,
    topic: usize,
    pub wrapped: Vec<String>,
    pub height: usize,
    pub search: Option<String>,
    query: String,
    count: usize,
    pending_g: bool,
    backwards: bool,
    notice: String,
}
impl Help {
    pub fn open(nav: &Navigation) -> Self {
        let ctx = context(nav);
        let window = control(if nav.editor.window_prefix == '\0' {
            'w'
        } else {
            nav.editor.window_prefix
        });
        let escape = control(if nav.editor.escape_prefix == '\0' {
            '\\'
        } else {
            nav.editor.escape_prefix
        });
        let lead = leader(nav.editor.leader);
        let back = if nav.vim { "Ctrl+o" } else { "Esc" };
        let terminal = if !nav.has_session {
            texts::help::RETURN_TO_OPEN_PROJECT_USING.into()
        } else if nav.vim {
            texts::fill(
                texts::help::MENU_ACTIONS_BACK_TO_ASSISTANT,
                &[("menu", &super::shortcuts::label(nav.menu_key))],
            )
        } else {
            texts::fill(
                texts::help::MENU_ACTIONS_BACK_TO_ASSISTANT_2,
                &[("menu", &super::shortcuts::label(nav.menu_key))],
            )
        };
        let mut lines = vec![
            texts::fill(
                texts::help::FLEETUI_HELP_CONTEXT,
                &[("context", &ctx.title())],
            ),
            String::new(),
        ];
        let description = match ctx {
            Context::Startup => texts::help::CHOOSE_A_PROJECT_AND_PROVIDER,
            Context::Terminal => texts::help::KEYS_GO_TO_THE_ASSISTANT,
            Context::Snapshot => texts::help::THE_VIEW_IS_FROZEN_THE,
            Context::List => texts::help::LIST_ABOUT,
            Context::Detail => texts::help::DETAIL_ABOUT,
            Context::Map => texts::help::SELECT_AN_AGENT_SOURCE_OR,
            Context::MapOverview => texts::help::READ_THE_SELECTED_OBJECT_S,
            Context::MapMessages => texts::help::SELECT_A_CAPTURED_EVENT_ENTER,
            Context::MapContent => texts::help::CAPTURED_MESSAGE_CONTENT_IS_READ,
            Context::Menu => texts::help::FIND_AN_ACTION_BY_NAME,
            Context::Form => texts::help::ENTER_AN_EXISTING_DIRECTORY_HELP,
            Context::Settings => texts::help::PERMISSIONS_ARE_FIXED_FOR_AN,
            Context::Workflow => texts::help::DRAFT_REVIEW_DECIDE_REVISE_AND,
        };
        lines.push(description.into());
        lines.push(String::new());
        match ctx {
            Context::Terminal if nav.vim => lines.push(texts::fill(
                texts::help::RETURN_TO_FLEETUI_CTRL_N,
                &[("escape", &escape)],
            )),
            Context::Terminal => lines.push(texts::fill(
                texts::help::RETURN_TO_FLEETUI_MENU_OPENS,
                &[("menu", &super::shortcuts::label(nav.menu_key))],
            )),
            Context::Form if nav.vim => lines.push(texts::help::I_EDITS_LEFT_RIGHT_HOME.into()),
            Context::Form => lines.push(texts::help::EDIT_THE_CURRENT_PATH_WITH.into()),
            Context::Settings => lines.push(texts::help::TAB_ARROWS_SELECT_ENTER_CHANGES.into()),
            Context::Map => lines.push(texts::help::MAP_KEYS.into()),
            Context::MapMessages => lines.push(texts::fill(
                texts::help::J_K_SELECTS_AN_EVENT,
                &[("back", &back)],
            )),
            Context::MapOverview => lines.push(texts::fill(
                texts::help::I_GOES_TO_THE_AGENT,
                &[("back", &back)],
            )),
            Context::Menu => {
                if let Some(index) = nav.ux.menu
                    && super::ux::menu_matches(&nav.ux.menu_query).contains(&index)
                {
                    lines.push(texts::fill(
                        texts::help::SELECTED_ACTION_ACTION,
                        &[("action", &actions::MENU[index].title)],
                    ));
                    lines.push(actions::MENU[index].description.into());
                    if let Some(reason) = actions::reason(
                        index,
                        nav.has_session,
                        nav.process_active,
                        nav.can_resume,
                        nav.ux.detail_available,
                    ) {
                        lines.push(texts::fill(
                            texts::help::UNAVAILABLE_REASON,
                            &[("reason", &reason)],
                        ));
                    }
                }
                lines.push(texts::help::SEARCH_TYPE_OR_BACKSPACE_TO.into());
            }
            Context::Workflow => {
                if let Some(workflow) = nav.workflow.as_ref() {
                    lines.extend(workflow.help());
                }
                lines.push(texts::fill(
                    texts::help::MENU_ACTIONS_BACK_TO_ASSISTANT_3,
                    &[("menu", &super::shortcuts::label(nav.menu_key))],
                ));
            }
            Context::Startup => lines.push(texts::help::TAB_SHIFT_TAB_AND_UP.into()),
            _ => lines.push(texts::fill(
                texts::help::J_K_MOVES_SEARCHES_TEXT,
                &[("back", &back)],
            )),
        }
        lines.extend([
            String::new(),
            texts::fill(
                texts::help::BACK_TO_ASSISTANT_TERMINAL,
                &[("terminal", &terminal)],
            ),
            if matches!(ctx, Context::Form | Context::Settings) {
                texts::help::CLOSE_THIS_DIALOG_BEFORE_OPENING.into()
            } else {
                texts::fill(
                    texts::help::MENU_ACTIONS_LISTS_EVERY_ACTION,
                    &[("menu", &super::shortcuts::label(nav.menu_key))],
                )
            },
            String::new(),
            texts::help::TAB_NEXT_HELP_TOPIC_SEARCHES.into(),
            texts::help::ESC_CLOSES_HELP_AND_RESTORES.into(),
            texts::help::SCROLLING_J_K_ARROWS_CTRL.into(),
        ]);
        let mut all = Vec::new();
        for entry in actions::MENU {
            all.push(entry.title.into());
            all.push(entry.description.into());
            if !entry.command.is_empty() {
                all.push(texts::fill(
                    texts::help::VIM_COMMAND_COMMAND,
                    &[("command", &entry.command)],
                ));
            }
            all.push(String::new());
        }
        Self {
            context: ctx,
            pages: vec![
                ("Context", lines),
                (
                    "Navigation",
                    vec![
                        texts::help::NAVIGATION_AND_INPUT.into(),
                        texts::fill(
                            texts::help::ACTIVE_PROFILE_PROFILE,
                            &[(
                                "profile",
                                &if nav.vim {
                                    "Vim"
                                } else {
                                    texts::help::DIRECT_INPUT
                                },
                            )],
                        ),
                        terminal.clone(),
                        texts::fill(
                            texts::help::VIM_TERMINAL_EXIT_CTRL_N,
                            &[("window", &window), ("escape", &escape)],
                        ),
                        texts::fill(texts::help::VIM_WINDOWS_WINDOW_H_J, &[("window", &window)]),
                        texts::fill(
                            texts::help::VIM_LEADER_LEAD_THEN_WAIT,
                            &[
                                (
                                    "keys",
                                    &super::keymap::leader(nav.editor.leader).summary(&[]),
                                ),
                                ("lead", &lead),
                            ],
                        ),
                        texts::help::VIM_READ_ONLY_TEXT_J.into(),
                        texts::help::DIRECT_RECORDS_ENTER_OPENS_ESC.into(),
                        texts::help::DIRECT_CTRL_V_OR_CTRL.into(),
                        texts::fill(
                            texts::help::VIM_TERMINAL_WINDOW_SENDS_THE,
                            &[("window", &window), ("escape", &escape)],
                        ),
                        texts::help::FORM_FIELDS_TAB_ARROWS_SELECT.into(),
                    ],
                ),
                (
                    "Map",
                    vec![
                        texts::help::MAP_FIND_AN_MCP_RESULT.into(),
                        texts::help::ALT_M_TOGGLES_MAP_TERMINAL.into(),
                        texts::help::ENTER_OPENS_OVERVIEW_OPENS_MESSAGES.into(),
                        texts::help::MAP_CHAT.into(),
                        texts::help::CTRL_O_RESTORES_THE_PREVIOUS.into(),
                        texts::help::MAP_TABS.into(),
                        texts::help::A_SHORT_ARROW_PULSE_MEANS.into(),
                        texts::help::HOOK_EVENTS_AND_PROTOCOL_CAPTURES.into(),
                    ],
                ),
                (
                    "Copying",
                    vec![
                        texts::help::COPY_VISIBLE_TEXT.into(),
                        texts::help::ALT_Y_FREEZES_THE_DISPLAY.into(),
                        texts::help::DIRECT_DRAG_SELECTION_Y_OR.into(),
                        texts::help::VIM_TEXT_V_V_SELECTS.into(),
                        texts::help::VIM_PASTE_EXPLICITLY_SENDS_THE.into(),
                        texts::help::OSC_52_SUPPORT_DEPENDS_ON.into(),
                    ],
                ),
                (
                    "Session",
                    vec![
                        texts::help::INTERRUPT_STOP_AND_RESTORE.into(),
                        texts::help::CTRL_C_IN_TERMINAL_SENDS.into(),
                        texts::help::END_SESSION_STOPS_THE_PROCESS.into(),
                        texts::help::EXIT_FLEETUI_ALSO_REQUIRES_CONFIRMATION.into(),
                        texts::help::STOPPING_DOES_NOT_UNDO_EDITS.into(),
                        texts::help::NEW_SESSION_PREPARES_A_FRESH.into(),
                        texts::help::PROVIDER_CLI_AVAILABILITY_DOES_NOT.into(),
                    ],
                ),
                (texts::help::ALL_ACTIONS, all),
            ],
            ..Self::default()
        }
    }
    fn find(&mut self, scroll: &mut usize, backwards: bool) {
        self.notice.clear();
        if self.query.is_empty() || self.wrapped.is_empty() {
            return;
        }
        for offset in 1..=self.wrapped.len() {
            let index = if backwards {
                (*scroll + self.wrapped.len() - offset.min(self.wrapped.len())) % self.wrapped.len()
            } else {
                (*scroll + offset) % self.wrapped.len()
            };
            if self.wrapped[index]
                .to_lowercase()
                .contains(&self.query.to_lowercase())
            {
                *scroll = index;
                return;
            }
        }
        self.notice = texts::help::NO_MATCH_IN_THIS_TOPIC.into();
    }
    /// Returns true when help should close. No underlying event is replayed.
    pub fn key(&mut self, key: KeyEvent, scroll: &mut usize, help_key: char) -> bool {
        if super::shortcuts::matches(key, help_key) {
            return true;
        }
        if let Some(input) = self.search.as_mut() {
            match key.code {
                // One Esc closes help, also while typing a search; Ctrl+C only cancels it.
                KeyCode::Esc => {
                    self.search = None;
                    return true;
                }
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.search = None
                }
                KeyCode::Enter => {
                    self.query = self.search.take().unwrap();
                    self.find(scroll, self.backwards);
                }
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Char(ch)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                        && input.len() < 256 =>
                {
                    input.push(ch);
                }
                _ => {}
            }
            return false;
        }
        if key.code == KeyCode::Esc || super::shortcuts::matches(key, help_key) {
            return true;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if let KeyCode::Char(ch @ '0'..='9') = key.code {
            self.count = (self.count.saturating_mul(10) + usize::from(ch as u8 - b'0')).min(100000);
            return false;
        }
        let explicit = self.count > 0;
        let count = std::mem::take(&mut self.count).max(1);
        let page = self.height.max(1);
        let delta = match key.code {
            KeyCode::Char('d' | 'u') if ctrl => (page / 2).max(1),
            KeyCode::Char('b' | 'f') if ctrl => page,
            KeyCode::PageDown | KeyCode::PageUp => page,
            _ => 1,
        }
        .saturating_mul(count);
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => {
                self.topic = (self.topic
                    + if key.code == KeyCode::Tab {
                        1
                    } else {
                        self.pages.len() - 1
                    })
                    % self.pages.len();
                *scroll = 0;
                self.wrapped.clear();
                self.query.clear();
            }
            KeyCode::Char('g') => {
                if self.pending_g {
                    *scroll = 0;
                }
                self.pending_g = !self.pending_g;
                return false;
            }
            KeyCode::Home => *scroll = 0,
            KeyCode::Char('G') if explicit => *scroll = count - 1,
            KeyCode::End | KeyCode::Char('G') => *scroll = usize::MAX,
            KeyCode::Down | KeyCode::Char('j') | KeyCode::PageDown => {
                *scroll = scroll.saturating_add(delta)
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::PageUp => {
                *scroll = scroll.saturating_sub(delta)
            }
            KeyCode::Char('d' | 'f') if ctrl => *scroll = scroll.saturating_add(delta),
            KeyCode::Char('u' | 'b') if ctrl => *scroll = scroll.saturating_sub(delta),
            KeyCode::Char('/' | '?') => {
                self.backwards = key.code == KeyCode::Char('?');
                self.search = Some(String::new());
            }
            KeyCode::Char('n' | 'N') => {
                self.find(scroll, self.backwards ^ (key.code == KeyCode::Char('N')))
            }
            _ => {}
        }
        self.pending_g = false;
        false
    }
}

fn wrap(lines: &[String], width: usize) -> Vec<String> {
    let mut result = Vec::new();
    for source in lines {
        let mut line = String::new();
        for word in source.split_whitespace() {
            if !line.is_empty() && Span::raw(format!("{line} {word}")).width() > width {
                result.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            for ch in word.chars() {
                if !line.is_empty() && Span::raw(format!("{line}{ch}")).width() > width {
                    result.push(std::mem::take(&mut line));
                }
                line.push(ch);
            }
        }
        result.push(line);
    }
    result
}
pub(crate) fn draw_help(
    frame: &mut Frame<'_>,
    help: &mut Help,
    scroll: &mut usize,
    config: &Config,
    theme: &Theme,
) -> Rect {
    let area = frame.area();
    let width = area.width.min(84);
    let rect = Rect::new(
        area.x + (area.width - width) / 2,
        area.y,
        width,
        area.height.saturating_sub(1),
    );
    frame.render_widget(Clear, rect);
    let block = theme.block(
        texts::fill(
            texts::help::HELP_SCROLLABLE_CONTEXT_TOPIC,
            &[
                ("context", &help.context.title()),
                ("topic", &help.pages[help.topic].0),
            ],
        ),
        true,
    );
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    help.height = usize::from(inner.height.saturating_sub(2));
    help.wrapped = wrap(&help.pages[help.topic].1, usize::from(inner.width.max(1)));
    *scroll = (*scroll).min(help.wrapped.len().saturating_sub(help.height));
    let body = help
        .wrapped
        .iter()
        .skip(*scroll)
        .take(help.height)
        .map(|line| {
            let matched =
                !help.query.is_empty() && line.to_lowercase().contains(&help.query.to_lowercase());
            Line::styled(
                line.clone(),
                if matched {
                    Style::new().fg(theme.blue).bg(theme.surface)
                } else {
                    Style::default()
                },
            )
        })
        .collect::<Vec<_>>();
    frame.render_widget(
        Paragraph::new(body),
        Rect::new(inner.x, inner.y, inner.width, help.height as u16),
    );
    if inner.height >= 2 {
        let info = format!(
            "{}-{} / {} · {} · Tab topics",
            *scroll + 1,
            (*scroll + help.height).min(help.wrapped.len()),
            help.wrapped.len(),
            help.pages[help.topic].0
        );
        frame.render_widget(
            Paragraph::new(if help.notice.is_empty() {
                info
            } else {
                help.notice.clone()
            })
            .style(Style::new().fg(theme.subtle)),
            Rect::new(inner.x, inner.bottom() - 2, inner.width, 1),
        );
        let footer = help
            .search
            .as_ref()
            .map(|input| {
                texts::fill(
                    texts::help::SEARCH_INPUT_ENTER_FIND_ESC,
                    &[("input", &input)],
                )
            })
            .unwrap_or_else(|| {
                let mut parts = vec![texts::help::ESC_CLOSE_HELP.into()];
                if !matches!(help.context, Context::Form | Context::Settings) {
                    parts.push(texts::fill(
                        texts::help::ACTIONS_HINT,
                        &[("menu", &super::shortcuts::label(config.ui.menu_key))],
                    ));
                }
                parts.push(texts::help::SEARCH.into());
                parts.push(texts::fill(
                    texts::help::CLOSE_HELP_HINT,
                    &[("help", &super::shortcuts::label(config.ui.help_key))],
                ));
                fit(parts, inner.width)
            });
        frame.render_widget(
            Paragraph::new(footer).style(Style::new().fg(theme.blue)),
            Rect::new(inner.x, inner.bottom() - 1, inner.width, 1),
        );
    }
    Rect::new(inner.x, inner.y, inner.width, help.height as u16)
}

pub(crate) fn draw_hints(frame: &mut Frame<'_>, nav: &Navigation, config: &Config, theme: &Theme) {
    if nav.help
        || nav.copy_mode
        || nav.literal
        || nav.editor.guidance_reserved()
        || nav.editor.map.editing()
    {
        return;
    }
    let area = frame.area();
    if area.height == 0 {
        return;
    }
    let text = if nav.ux.setup.form.is_some() && config.ui.vim && nav.ux.setup.insert {
        fit(
            vec![
                texts::help::ESC_ENTER_FINISH_EDITING.into(),
                texts::fill(
                    texts::help::HELP_HINT,
                    &[("help", &super::shortcuts::label(config.ui.help_key))],
                ),
            ],
            area.width,
        )
    } else if context(nav) == Context::Workflow {
        let mut parts = nav.workflow.as_ref().map(|w| w.hints()).unwrap_or_default();
        // One help hint, always shown: `?` where the workflow takes it, else the global key.
        let help = match parts.iter().position(|p| p == "[?] Help") {
            Some(index) => parts.remove(index),
            None => texts::fill(
                texts::help::HELP_HINT,
                &[("help", &super::shortcuts::label(config.ui.help_key))],
            ),
        };
        parts.push(texts::fill(
            texts::help::ACTIONS_HINT,
            &[("menu", &super::shortcuts::label(config.ui.menu_key))],
        ));
        let reserved = u16::try_from(Span::raw(help.as_str()).width() + 2).unwrap_or(u16::MAX);
        let rest = fit_priority(&parts, area.width.saturating_sub(reserved));
        if rest.is_empty() {
            help
        } else {
            format!("{rest}  {help}")
        }
    } else if context(nav) == Context::Menu {
        let matches = super::ux::menu_matches(&nav.ux.menu_query);
        let runnable = nav.ux.menu.is_some_and(|index| {
            matches.contains(&index)
                && actions::reason(
                    index,
                    nav.has_session,
                    nav.process_active,
                    nav.can_resume,
                    nav.ux.detail_available,
                )
                .is_none()
        });
        super::ux::menu_footer(&nav.ux, config, area.width, runnable)
    } else {
        hints(context(nav), config, area.width, nav.process_active)
    };
    let rect = Rect::new(area.x, area.bottom() - 1, area.width, 1);
    frame.render_widget(Clear, rect);
    frame.render_widget(
        Paragraph::new(text).style(Style::new().fg(theme.blue)),
        rect,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use ratatui::{Terminal, backend::TestBackend};
    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
    fn config() -> Config {
        Config::parse(Vec::<std::ffi::OsString>::new()).unwrap()
    }

    #[test]
    fn help_is_above_forms_and_restores_input_without_replaying_keys() {
        for vim in [false, true] {
            let mut nav = Navigation::default();
            nav.vim = vim;
            nav.help_key = 'k';
            nav.ux.setup.form = Some("/tmp/project".into());
            nav.ux.setup.insert = true;
            let mode = nav.mode();
            nav.key(super::super::shortcuts::event('k'), 24);
            assert!(nav.help);
            assert_eq!(nav.ux.help_state.context, Context::Form);
            nav.key(key(KeyCode::Char('x')), 24);
            nav.key(key(KeyCode::Esc), 24);
            assert!(!nav.help);
            assert_eq!(nav.ux.setup.form.as_deref(), Some("/tmp/project"));
            assert!(nav.ux.setup.insert);
            assert_eq!(nav.mode(), mode);
            nav.ux.setup.form = None;
            nav.ux.setup.settings = Some(2);
            nav.key(super::super::shortcuts::event('k'), 24);
            assert_eq!(nav.ux.help_state.context, Context::Settings);
            nav.key(key(KeyCode::Tab), 24);
            nav.key(super::super::shortcuts::event('k'), 24);
            assert_eq!(nav.ux.setup.settings, Some(2));
        }
    }

    #[test]
    fn help_wraps_searches_and_scrolls_by_its_own_viewport() {
        let mut nav = Navigation::default();
        nav.vim = true;
        nav.has_session = true;
        nav.set_mode(Mode::Insert);
        nav.open_help();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let config = config();
        let theme = Theme::default();
        let render = |terminal: &mut Terminal<TestBackend>, nav: &mut Navigation| {
            terminal
                .draw(|frame| {
                    draw_help(
                        frame,
                        &mut nav.ux.help_state,
                        &mut nav.ux.help_scroll,
                        &config,
                        &theme,
                    );
                })
                .unwrap();
        };
        render(&mut terminal, &mut nav);
        assert!(
            nav.ux
                .help_state
                .wrapped
                .iter()
                .all(|line| Span::raw(line).width() <= 78)
        );
        let height = nav.ux.help_state.height;
        nav.key(
            KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
            100,
        );
        assert_eq!(nav.ux.help_scroll, height / 2);
        nav.key(key(KeyCode::Char('g')), 24);
        nav.key(key(KeyCode::Char('g')), 24);
        assert_eq!(nav.ux.help_scroll, 0);
        for _ in 0..5 {
            nav.key(key(KeyCode::Tab), 24);
        }
        render(&mut terminal, &mut nav);
        nav.key(key(KeyCode::Char('/')), 24);
        for ch in "conversation".chars() {
            nav.key(key(KeyCode::Char(ch)), 24);
        }
        nav.key(key(KeyCode::Enter), 24);
        assert!(
            nav.ux.help_state.wrapped[nav.ux.help_scroll]
                .to_lowercase()
                .contains("conversation")
        );
        nav.key(key(KeyCode::End), 24);
        render(&mut terminal, &mut nav);
        assert_eq!(
            nav.ux.help_scroll,
            nav.ux.help_state.wrapped.len() - nav.ux.help_state.height
        );
        nav.key(key(KeyCode::Esc), 24);
        assert_eq!(nav.mode(), Mode::Insert);
    }

    #[test]
    fn hints_use_configured_keys_and_never_offer_input_in_read_only_details() {
        let mut config = config();
        config.ui.vim = true;
        config.ui.vim_window_prefix = 'x';
        config.ui.help_key = 'k';
        config.ui.menu_key = 'j';
        let terminal = hints(Context::Terminal, &config, 80, true);
        assert!(terminal.contains("Ctrl+x N"));
        assert!(terminal.contains("Alt+k"));
        assert!(!terminal.contains("Ctrl+w"));
        let detail = hints(Context::Detail, &config, 80, true);
        assert!(!detail.contains("[i]"));
        assert!(detail.contains("Ctrl+o"));
        for width in [20, 40, 80, 120] {
            for ctx in [
                Context::Terminal,
                Context::Detail,
                Context::Map,
                Context::MapMessages,
                Context::Settings,
            ] {
                let text = hints(ctx, &config, width, true);
                assert!(Span::raw(&text).width() <= usize::from(width));
                assert!(text.contains("Alt+k"));
            }
        }
    }

    #[test]
    fn menu_has_no_search_and_jk_hl_navigate_and_run() {
        let mut nav = Navigation::default();
        nav.set_mode(Mode::Insert);
        nav.has_session = true;
        nav.process_active = true;
        nav.key(super::super::shortcuts::event('e'), 24);
        // Typing does not filter the list.
        for ch in "xyz".chars() {
            nav.key(key(KeyCode::Char(ch)), 24);
        }
        assert!(nav.ux.menu_query.is_empty());
        assert_eq!(nav.ux.menu, Some(0));
        // 12 steps down reach "Communication map"; l runs it.
        for _ in 0..12 {
            nav.key(key(KeyCode::Char('j')), 24);
        }
        nav.key(key(KeyCode::Char('l')), 24);
        assert!(nav.editor.map.active);
        assert!(nav.ux.menu.is_none());
        // h goes back (closes the menu).
        nav.key(super::super::shortcuts::event('e'), 24);
        assert!(nav.ux.menu.is_some());
        nav.key(key(KeyCode::Char('h')), 24);
        assert!(nav.ux.menu.is_none());
        assert!(nav.editor.map.active);
    }
}

#[cfg(test)]
mod focus_tests {
    use super::*;
    #[test]
    fn menu_navigation_has_history_and_hints_follow_the_focused_pane() {
        let mut nav = Navigation::default();
        nav.vim = true;
        nav.has_session = true;
        nav.set_mode(Mode::Normal);
        nav.open_menu();
        super::super::ux::activate(&mut nav, 2);
        assert_eq!(nav.editor.focus, Focus::List);
        nav.inspector.expanded = true;
        nav.inspector.main_agent = Some("agent:child".into());
        assert_eq!(context(&nav), Context::List);
        nav.editor.focus = Focus::Terminal;
        assert_eq!(context(&nav), Context::Snapshot);
        nav.editor.focus = Focus::Detail;
        assert_eq!(context(&nav), Context::Detail);
        nav.key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL), 24);
        assert_eq!(nav.editor.focus, Focus::Terminal);
        assert!(!nav.inspector.open);
    }
}
