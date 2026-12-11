//! Top-level state: key routing, background requests and the effects that need the terminal.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::Value;
use tuikit::{NavKeys, NavStep, ScrollPopup, next_match, smart_contains};
use whichkey::{Outcome as WkOutcome, WhichKey};

use crate::ui::tui::features::context::{Context, Row as CtxRow};
use crate::ui::tui::features::event::{Detail, Section, Target};
use crate::ui::tui::features::issues::Issues;
use crate::ui::tui::features::logs::Logs;
use crate::ui::tui::features::trace::{
    self as trace_tab, Attrs, Line as TraceLine, LogTab, Row as TraceRow, SpanItem, Trace,
    TraceOpen,
};
use sentry_core::config::{self, Auth, Config, Saved};
use sentry_core::event::Locator;
use sentry_core::issues::{Filters, SORTS};
use sentry_core::logs::{LogLine, field};
use sentry_core::sentry::{ApiResult, Client, Environment, Issue, Org, Project};
use sentry_core::trace::Span;
use sentry_core::{
    context, event as core_event, issues as core_issues, logs as core_logs, trace as core_trace,
};

use crate::ui::tui::shared::form::{Field, Form, Outcome as FormOutcome, Templates};
use crate::ui::tui::shared::input::LineInput;
use crate::ui::tui::shared::leader::{Def, act, group, keymap, palette_label};
use crate::ui::tui::shared::palette::{Outcome as PaletteOutcome, Palette};
use crate::ui::tui::shared::styled::Styled;
use crate::ui::tui::shared::{clip, theme, time};

pub const ALL_ENVIRONMENTS: &str = "All environments";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Palette,
    Issues,
    Logs,
    Trace,
    Section(Section),
    Resolve,
    Refresh,
    Find,
    Filters,
    Yank,
    Mark,
    ClearMarks,
    Send,
    OpenWeb,
    Editor,
    Help,
    Quit,
}

pub fn leader() -> Vec<Def<Action>> {
    vec![
        act(" ", "Actions", Action::Palette).also("palette command"),
        group("v", "Views"),
        act("vi", "Issues", Action::Issues),
        act("vl", "Logs", Action::Logs).also("log lines search"),
        act("vt", "Trace of the log line", Action::Trace).also("spans request span"),
        group("d", "Details sections"),
        act("ds", "Stack trace", Action::Section(Section::Stack)).also("frames exception"),
        act("db", "Breadcrumbs", Action::Section(Section::Breadcrumbs)),
        act("dt", "Tags", Action::Section(Section::Tags)),
        act("dc", "Context", Action::Section(Section::Context)),
        act("de", "Events", Action::Section(Section::Events)),
        group("i", "Issue"),
        act("is", "Resolve / Unresolve", Action::Resolve).also("fix done unresolve"),
        act("io", "Open web", Action::OpenWeb).also("browser url"),
        act("ie", "Open frame in editor", Action::Editor).also("vim code source"),
        act("r", "Refresh", Action::Refresh),
        act("f", "Find", Action::Find).also("search /"),
        act("F", "Filters", Action::Filters).also("query environment period sort"),
        act("y", "Yank", Action::Yank).also("copy clipboard"),
        group("x", "Fix in factory"),
        act("xx", "Mark / unmark", Action::Mark).also("select toggle issue log"),
        act("xs", "Send marked to factory", Action::Send).also("fix bug queue temporal"),
        act("xc", "Clear marks", Action::ClearMarks).also("unselect reset"),
        act("?", "Help", Action::Help),
        act("q", "Close / quit", Action::Quit).also("exit"),
    ]
}

/// Items read from Sentry and whether it had more.
type Cut<T> = (Vec<T>, bool);

pub enum Msg {
    Orgs(ApiResult<Vec<Org>>),
    Projects(String, ApiResult<Vec<Project>>),
    Envs(u64, ApiResult<Vec<Environment>>),
    Issues {
        seq: u64,
        append: bool,
        res: ApiResult<(Vec<Issue>, Option<String>)>,
    },
    Logs {
        seq: u64,
        append: bool,
        /// Attribute keys a text search used, kept for its next pages.
        keys: Option<Vec<String>>,
        res: ApiResult<(Vec<LogLine>, Option<String>)>,
    },
    LogItem {
        id: String,
        res: ApiResult<Vec<(String, String)>>,
    },
    Trace {
        seq: u64,
        /// Spans and log lines, each with whether Sentry had more.
        res: ApiResult<(Cut<Span>, Cut<LogLine>)>,
    },
    TraceItem {
        id: String,
        res: ApiResult<Attrs>,
    },
    SpanItem {
        id: String,
        res: ApiResult<Option<Vec<(String, String)>>>,
    },
    EventIds {
        issue: String,
        res: ApiResult<Vec<(String, String)>>,
    },
    Event {
        seq: u64,
        res: ApiResult<Value>,
    },
    Status {
        id: String,
        res: ApiResult<String>,
    },
}

pub enum Effect {
    Quit,
    Editor(String, Vec<String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Ok,
    Error,
}

pub struct Scope {
    pub org: Org,
    pub project: Project,
}

pub struct SearchInput {
    pub panel: usize,
    pub input: LineInput,
    previous: (String, usize),
}

pub struct App {
    pub text_area: std::cell::Cell<ratatui::layout::Rect>,
    client: Client,
    pub host: String,
    pub token_source: &'static str,
    config: Config,
    root: Option<PathBuf>,
    tx: Sender<Msg>,
    pub rx: Receiver<Msg>,
    seq: u64,
    pub focus: usize,
    pub context: Context,
    pub issues: Issues,
    pub logs: Logs,
    /// `[2]` shows logs instead of issues.
    pub view_logs: bool,
    /// The tab `[3]` shows for a log line.
    pub log_tab: LogTab,
    /// The last trace loaded for the Trace tab.
    pub trace: Option<Trace>,
    /// The last span loaded for the Span tab.
    pub span: Option<SpanItem>,
    /// The row of the Trace tab opened with Enter in `[3]`.
    pub trace_open: Option<TraceOpen>,
    /// When the log cursor last moved with Span or Trace in `[3]`: the tab loads once it rests.
    tab_due: Option<std::time::Instant>,
    /// Item ID of the log line `S` sends once its attributes, span and trace are loaded.
    send_due: Option<String>,
    pub detail: Option<Detail>,
    pub preview: crate::ui::tui::shared::list::Cursor,
    pub scope: Option<Scope>,
    pub filters: Filters,
    envs: Vec<String>,
    envs_seq: u64,
    pending: Option<Saved>,
    nav: NavKeys,
    pub wk: WhichKey<Action>,
    defs: Vec<Def<Action>>,
    pub palette: Option<Palette<Action>>,
    pub form: Option<Form>,
    pub help: Option<ScrollPopup>,
    pub search: [String; 3],
    pub search_input: Option<SearchInput>,
    pub message: Option<(String, Tone)>,
    /// Issues and log lines marked for Send to factory: (key, text for the fixer).
    pub marks: Vec<(String, String)>,
}

impl App {
    pub fn new(auth: Auth, config: Config, cwd: &Path) -> anyhow::Result<Self> {
        let (tx, rx) = channel();
        let root = config::git_root(cwd);
        let pending = root
            .as_ref()
            .and_then(|r| config.projects.get(&r.display().to_string()).cloned())
            .or_else(|| {
                Some(Saved {
                    org: auth.org.clone()?,
                    project: auth.project.clone()?,
                    environment: None,
                })
            });
        let defs = leader();
        let mut app = Self {
            text_area: Default::default(),
            client: Client::new(auth.token)?,
            host: auth.url,
            token_source: auth.source,
            config,
            root,
            tx,
            rx,
            seq: 0,
            focus: 0,
            context: Context::default(),
            issues: Issues::default(),
            logs: Logs::default(),
            view_logs: false,
            log_tab: LogTab::default(),
            trace: None,
            span: None,
            trace_open: None,
            tab_due: None,
            send_due: None,
            detail: None,
            preview: Default::default(),
            scope: None,
            filters: Filters {
                environment: pending.as_ref().and_then(|p| p.environment.clone()),
                ..Filters::default()
            },
            envs: Vec::new(),
            envs_seq: 0,
            pending,
            nav: NavKeys::default(),
            wk: WhichKey::new(keymap(&defs)),
            defs,
            palette: None,
            form: None,
            help: None,
            search: Default::default(),
            search_input: None,
            message: None,
            marks: Vec::new(),
        };
        app.load_orgs();
        Ok(app)
    }

    fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    fn spawn(&self, job: impl FnOnce(Client) -> Msg + Send + 'static) {
        let (tx, client) = (self.tx.clone(), self.client.clone());
        std::thread::spawn(move || {
            let _ = tx.send(job(client));
        });
    }

    fn say(&mut self, text: impl Into<String>, tone: Tone) {
        self.message = Some((text.into(), tone));
    }

    fn load_orgs(&mut self) {
        self.context.loading = true;
        let host = self.host.clone();
        self.spawn(move |c| Msg::Orgs(context::orgs(&c, &host)));
    }

    fn load_projects(&mut self, index: usize) {
        let node = &mut self.context.orgs[index];
        node.loading = true;
        node.error = None;
        let (org, host) = (node.org.clone(), self.host.clone());
        self.spawn(move |c| Msg::Projects(org.slug.clone(), context::projects(&c, &host, &org)));
    }

    fn activate(&mut self, org: Org, project: Project) {
        self.detail = None;
        self.issues = Issues::default();
        self.logs = Logs {
            query: std::mem::take(&mut self.logs.query),
            ..Logs::default()
        };
        let saved = Saved {
            org: org.slug.clone(),
            project: project.slug.clone(),
            environment: self.filters.environment.clone(),
        };
        self.scope = Some(Scope { org, project });
        self.remember(saved);
        self.envs.clear();
        self.envs_seq = self.next_seq();
        let (seq, scope) = (self.envs_seq, self.scope.as_ref().expect("just set"));
        let (org, project, host) = (
            scope.org.clone(),
            scope.project.slug.clone(),
            self.host.clone(),
        );
        self.spawn(move |c| Msg::Envs(seq, context::environments(&c, &host, &org, &project)));
        self.load_issues(false);
        if self.view_logs {
            self.load_logs(false);
        }
        self.focus = 1;
    }

    /// Remember the project for this repository so the next start opens it.
    fn remember(&mut self, saved: Saved) {
        let Some(root) = &self.root else { return };
        self.config
            .projects
            .insert(root.display().to_string(), saved);
        if let Err(e) = config::save(&self.config) {
            self.say(format!("Could not save config: {e}"), Tone::Error);
        }
    }

    fn load_issues(&mut self, append: bool) {
        let Some(scope) = &self.scope else { return };
        let cursor = if append {
            let Some(cursor) = self.issues.next.clone() else {
                return;
            };
            Some(cursor)
        } else {
            None
        };
        let (org, project, filters, host) = (
            scope.org.clone(),
            scope.project.clone(),
            self.filters.clone(),
            self.host.clone(),
        );
        let seq = self.next_seq();
        self.issues.seq = seq;
        self.issues.loading = true;
        self.spawn(move |c| {
            let res = core_issues::list(&c, &host, &org, &project, &filters, cursor);
            Msg::Issues { seq, append, res }
        });
    }

    fn load_logs(&mut self, append: bool) {
        let Some(scope) = &self.scope else { return };
        let cursor = if append {
            let Some(cursor) = self.logs.next.clone() else {
                return;
            };
            Some(cursor)
        } else {
            None
        };
        let (org, project, host) = (scope.org.clone(), scope.project.clone(), self.host.clone());
        let filters = Filters {
            query: self.logs.query.clone(),
            ..self.filters.clone()
        };
        let (text, known) = (self.logs.text.trim().to_owned(), self.logs.keys.clone());
        let seq = self.next_seq();
        self.logs.seq = seq;
        self.logs.loading = true;
        self.spawn(move |c| {
            if text.is_empty() {
                let res = core_logs::list(&c, &host, &org, &project, &filters, None, cursor);
                return Msg::Logs {
                    seq,
                    append,
                    keys: None,
                    res,
                };
            }
            // A next page searches the same keys, so its per-group cursors still fit.
            let keys = match known.filter(|_| append) {
                Some(keys) => keys,
                None => match core_logs::string_keys(&c, &host, &org, &project, &filters.period) {
                    Ok(keys) => keys,
                    Err(e) => {
                        return Msg::Logs {
                            seq,
                            append,
                            keys: None,
                            res: Err(e),
                        };
                    }
                },
            };
            let search = core_logs::TextSearch { text, keys };
            let res = core_logs::list(&c, &host, &org, &project, &filters, Some(&search), cursor);
            Msg::Logs {
                seq,
                append,
                keys: Some(search.keys),
                res,
            }
        });
    }

    /// Every attribute of the log line under the cursor, for `[3]`.
    fn load_log_item(&mut self) {
        let (Some(scope), Some(line)) = (&self.scope, self.logs.current()) else {
            return;
        };
        let id = field(line, "sentry.item_id");
        if self.logs.item.as_ref().is_some_and(|(i, _)| *i == id) {
            return;
        }
        let (org, project, host, line) = (
            scope.org.clone(),
            scope.project.slug.clone(),
            self.host.clone(),
            line.clone(),
        );
        self.logs.item = None;
        self.logs.item_loading = true;
        self.spawn(move |c| Msg::LogItem {
            id,
            res: core_logs::attributes(&c, &host, &org, &project, &line),
        });
    }

    /// Loads what the `[3]` tab needs for the log line under the cursor, unless loaded.
    fn load_log_tab(&mut self) {
        match self.log_tab {
            LogTab::Line => self.load_log_item(),
            LogTab::Span => self.load_span(false),
            LogTab::Trace => self.load_trace(false),
        }
    }

    /// Called every loop turn: loads the Span or Trace tab once the log cursor has rested,
    /// so holding j does not ask Sentry for every line passed.
    pub fn tick(&mut self) {
        const REST: std::time::Duration = std::time::Duration::from_millis(300);
        if self.tab_due.is_some_and(|t| t.elapsed() >= REST) {
            self.tab_due = None;
            if self.view_logs && self.log_tab != LogTab::Line {
                self.load_log_tab();
            }
        }
        if let Some(id) = self.send_due.clone() {
            self.try_send_log(&id);
        }
    }

    /// The spans and log lines of the log line's trace, for the Trace tab.
    fn load_trace(&mut self, again: bool) {
        let (Some(scope), Some(line)) = (&self.scope, self.logs.current()) else {
            return;
        };
        let id = field(line, "trace");
        let loaded = self
            .trace
            .as_ref()
            .is_some_and(|t| t.id == id && t.error.is_none());
        if id.is_empty() || (loaded && !again) {
            return self.land_on_line();
        }
        let (org, host, period) = (
            scope.org.clone(),
            self.host.clone(),
            self.filters.period.clone(),
        );
        let seq = self.next_seq();
        self.trace = Some(Trace::new(id.clone(), seq));
        self.trace_open = None;
        self.spawn(move |c| Msg::Trace {
            seq,
            res: core_trace::spans(&c, &host, &org, &id, &period)
                .and_then(|spans| Ok((spans, core_logs::of_trace(&c, &host, &org, &id, &period)?))),
        });
    }

    /// The request span of the log line, for the Span tab; `again` reads it even if loaded.
    fn load_span(&mut self, again: bool) {
        let (Some(scope), Some(line)) = (&self.scope, self.logs.current()) else {
            return;
        };
        let (id, trace) = (field(line, "span_id"), field(line, "trace"));
        if id.is_empty() || (!again && self.span.as_ref().is_some_and(|s| s.id == id)) {
            return;
        }
        let (org, host, period) = (
            scope.org.clone(),
            self.host.clone(),
            self.filters.period.clone(),
        );
        self.span = Some(SpanItem {
            id: id.clone(),
            attrs: None,
        });
        self.spawn(move |c| Msg::SpanItem {
            res: core_trace::request_span(&c, &host, &org, &id, &period).and_then(|found| {
                found
                    .map(|(span, project)| {
                        core_logs::item_attributes(
                            &c, &host, &org, &project, "spans", &span, &trace,
                        )
                    })
                    .transpose()
            }),
            id,
        });
    }

    /// The Trace tab of the log line under the cursor, when its trace is loaded.
    fn trace_lines(&self) -> Option<Vec<TraceLine>> {
        let (trace, line) = (self.trace.as_ref()?, self.logs.current()?);
        if trace.id != field(line, "trace") {
            return None;
        }
        let mark = trace.position_of(&field(line, "sentry.item_id"), &field(line, "span_id"));
        Some(trace.tab_lines(&self.filters.period, mark, self.trace_open.as_ref()))
    }

    /// In the Trace tab, the `[3]` cursor goes to the log line's row of the tree.
    fn land_on_line(&mut self) {
        if self.log_tab != LogTab::Trace {
            return;
        }
        if let Some(at) = self
            .trace_lines()
            .and_then(|lines| lines.iter().position(|l| l.text().starts_with('▶')))
        {
            self.preview.reset();
            self.preview.index = at;
        }
    }

    /// Enter on a row of the Trace tab: lists its attributes under it, or hides them.
    fn toggle_trace_row(&mut self) {
        let Some(row) = self
            .trace_lines()
            .and_then(|lines| lines.get(self.preview.index).and_then(|l| l.row))
        else {
            return;
        };
        let opening = !self.trace_open.as_ref().is_some_and(|o| o.row == row);
        if !opening {
            self.trace_open = None;
        } else {
            let (Some(scope), Some(trace)) = (&self.scope, &self.trace) else {
                return;
            };
            let (kind, id, project) = match row {
                TraceRow::Span(i) => (
                    "spans",
                    trace.spans[i].id.clone(),
                    trace.spans[i].project.clone(),
                ),
                TraceRow::Log(j) => (
                    "logs",
                    field(&trace.logs[j], "sentry.item_id"),
                    field(&trace.logs[j], "project"),
                ),
            };
            let (org, host, trace_id) = (scope.org.clone(), self.host.clone(), trace.id.clone());
            self.trace_open = Some(TraceOpen {
                row,
                id: id.clone(),
                attrs: None,
            });
            self.spawn(move |c| Msg::TraceItem {
                res: core_logs::item_attributes(&c, &host, &org, &project, kind, &id, &trace_id),
                id,
            });
        }
        // Keep the cursor on the row: opening or closing one above moves it.
        if let Some(at) = self
            .trace_lines()
            .and_then(|lines| lines.iter().position(|l| l.row == Some(row)))
        {
            self.preview.index = at;
        }
        // An opened row goes to the top, so its attributes below are in view.
        if opening {
            self.preview.to_top();
        }
    }

    /// The Span tab's lines with what `y` copies on each.
    fn span_tab_lines(&self) -> Vec<Styled> {
        let id = self
            .logs
            .current()
            .map(|l| field(l, "span_id"))
            .unwrap_or_default();
        let note = |text: &str| Styled::plain(text, theme::muted());
        match &self.span {
            _ if id.is_empty() => vec![
                note("This log line was written outside any span: its service sends"),
                note("logs without tracing, so Sentry has no request for it."),
            ],
            Some(span) if span.id == id => trace_tab::span_lines(span),
            _ => vec![note(&format!("Loading span {id}…"))],
        }
    }

    /// `[3]` in Logs, colored: the tab of the log line under the cursor.
    pub fn log_tab_lines(&self) -> Vec<Styled> {
        let Some(line) = self.logs.current() else {
            return self.logs.detail_lines();
        };
        match self.log_tab {
            LogTab::Line => self.logs.detail_lines(),
            LogTab::Span => self.span_tab_lines(),
            LogTab::Trace => match self.trace_lines() {
                Some(lines) => lines.into_iter().map(|l| l.styled).collect(),
                None => vec![Styled::plain(
                    format!("Loading trace {}…", field(line, "trace")),
                    theme::muted(),
                )],
            },
        }
    }

    /// What `y` copies in `[3]` of a log line: the row or value under the cursor.
    fn tab_yank(&self) -> Option<String> {
        let at = self.preview.index;
        match self.log_tab {
            // The message, unless the cursor is on an attribute.
            LogTab::Line => self
                .logs
                .detail_lines()
                .into_iter()
                .nth(at)
                .and_then(|l| l.yank)
                .or_else(|| self.logs.current().map(|l| field(l, "message"))),
            _ => self
                .log_tab_lines()
                .into_iter()
                .nth(at)
                .and_then(|l| l.yank),
        }
    }

    fn open_issue(&mut self, issue: Issue) {
        let Some(scope) = &self.scope else { return };
        let (org, host) = (scope.org.clone(), self.host.clone());
        let seq = self.next_seq();
        let id = issue.id.clone();
        self.detail = Some(Detail::new(issue, seq));
        self.focus = 2;
        // Two threads, as before: the event list does not wait for the newest event.
        let (org2, host2, issue) = (org.clone(), host.clone(), id.clone());
        self.spawn(move |c| Msg::Event {
            seq,
            res: core_event::latest(&c, &host, &org, &id),
        });
        self.spawn(move |c| {
            let res = core_event::ids(&c, &host2, &org2, &issue);
            Msg::EventIds { issue, res }
        });
    }

    fn load_event(&mut self, index: usize) {
        let Some(scope) = &self.scope else { return };
        let (org, project, host) = (
            scope.org.clone(),
            scope.project.slug.clone(),
            self.host.clone(),
        );
        let seq = self.next_seq();
        let Some(detail) = self.detail.as_mut() else {
            return;
        };
        let Some((id, _)) = detail.events.get(index).cloned() else {
            return;
        };
        detail.index = index;
        detail.seq = seq;
        detail.loading = true;
        self.spawn(move |c| Msg::Event {
            seq,
            res: core_event::get(&c, &host, &org, &project, &id),
        });
    }

    pub fn receive(&mut self, msg: Msg) {
        match msg {
            Msg::Orgs(res) => {
                self.context.loading = false;
                match res {
                    Ok(orgs) => {
                        self.context.set_orgs(orgs);
                        let wanted = self
                            .pending
                            .as_ref()
                            .and_then(|p| self.context.org_index(&p.org));
                        let expand: Vec<usize> = (0..self.context.orgs.len())
                            .filter(|&i| self.context.orgs[i].expanded || Some(i) == wanted)
                            .collect();
                        for i in expand {
                            self.context.orgs[i].expanded = true;
                            self.load_projects(i);
                        }
                    }
                    Err(e) => self.context.error = Some(e.to_string()),
                }
            }
            Msg::Projects(slug, res) => {
                let Some(i) = self.context.org_index(&slug) else {
                    return;
                };
                let node = &mut self.context.orgs[i];
                node.loading = false;
                match res {
                    Ok(projects) => node.projects = Some(projects),
                    Err(e) => node.error = Some(e.to_string()),
                }
                let pick = self
                    .pending
                    .as_ref()
                    .filter(|p| p.org == slug)
                    .and_then(|p| {
                        let node = &self.context.orgs[i];
                        node.projects
                            .as_ref()?
                            .iter()
                            .find(|x| x.slug == p.project)
                            .map(|x| (node.org.clone(), x.clone()))
                    });
                if let Some((org, project)) = pick {
                    self.pending = None;
                    self.activate(org, project);
                }
            }
            Msg::Envs(seq, res) if seq == self.envs_seq => {
                if let Ok(envs) = res {
                    self.envs = envs.into_iter().map(|e| e.name).collect();
                }
            }
            Msg::Envs(..) => {}
            Msg::Issues { seq, append, res } if seq == self.issues.seq => {
                self.issues.loading = false;
                match res {
                    Ok((items, next)) => {
                        self.issues.error = None;
                        self.issues.updated = Some(time::clock());
                        if append {
                            self.issues.append(items, next);
                        } else if let Some(gone) = self.issues.replace(items, next) {
                            self.say(
                                format!("{gone} no longer matches {}", self.filters.query),
                                Tone::Info,
                            );
                        }
                    }
                    // Keep the rows we have; the error is shown above them.
                    Err(e) => self.issues.error = Some(e.to_string()),
                }
            }
            Msg::Issues { .. } => {}
            Msg::Logs {
                seq,
                append,
                keys,
                res,
            } if seq == self.logs.seq => {
                self.logs.loading = false;
                self.logs.keys = keys;
                match res {
                    Ok((items, next)) => {
                        self.logs.error = None;
                        self.logs.updated = Some(time::clock());
                        if append {
                            // The cursor moves to the first new line.
                            self.logs.cursor.index = self.logs.items.len();
                            self.logs.items.extend(items);
                        } else {
                            self.logs.items = items;
                            self.logs.cursor.reset();
                        }
                        self.logs.next = next;
                        self.logs.cursor.clamp(self.logs.len());
                    }
                    Err(e) => self.logs.error = Some(e.to_string()),
                }
            }
            Msg::Logs { .. } => {}
            Msg::LogItem { id, res } => {
                let current = self.logs.current().map(|l| field(l, "sentry.item_id"));
                if current.as_deref() != Some(id.as_str()) {
                    return; // the cursor moved on before it arrived
                }
                self.logs.item_loading = false;
                match res {
                    Ok(attrs) => {
                        self.logs.item = Some((id, attrs));
                        self.preview.reset();
                        // Land on the first row with the searched text.
                        let query = self.search[2].clone();
                        let rows = self.logs.detail_rows();
                        if let Some(i) = rows
                            .iter()
                            .position(|r| !query.is_empty() && smart_contains(r, &query))
                        {
                            self.preview.index = i;
                        }
                    }
                    Err(e) => self.say(format!("Log line: {e}"), Tone::Error),
                }
            }
            Msg::Trace { seq, res } => {
                let Some(trace) = self.trace.as_mut().filter(|t| t.seq == seq) else {
                    return;
                };
                trace.loading = false;
                match res {
                    Ok(((spans, cut_spans), (logs, cut_logs))) => {
                        trace.set(spans, logs);
                        trace.cut_spans = cut_spans;
                        trace.cut_logs = cut_logs;
                    }
                    Err(e) => trace.error = Some(e.to_string()),
                }
                self.land_on_line();
            }
            Msg::TraceItem { id, res } => {
                if let Some(open) = self.trace_open.as_mut().filter(|o| o.id == id) {
                    open.attrs = Some(res.map_err(|e| e.to_string()));
                    // Now that the list is longer, the opened row can go to the top.
                    self.preview.to_top();
                }
            }
            Msg::SpanItem { id, res } => {
                if let Some(span) = self.span.as_mut().filter(|s| s.id == id) {
                    span.attrs = Some(res.map_err(|e| e.to_string()));
                }
            }
            Msg::EventIds { issue, res } => {
                let Some(detail) = self.detail.as_mut().filter(|d| d.issue.id == issue) else {
                    return;
                };
                match res {
                    Ok(ids) => detail.events = ids,
                    Err(e) => self.say(format!("Events: {e}"), Tone::Error),
                }
            }
            Msg::Event { seq, res } => {
                let locator_root = self.root.clone();
                let mappings = self.config.path_mappings.clone();
                let Some(detail) = self.detail.as_mut().filter(|d| d.seq == seq) else {
                    return;
                };
                match res {
                    Ok(value) => {
                        let locator = Locator {
                            mappings: &mappings,
                            root: locator_root.as_deref(),
                        };
                        let view = core_event::parse(&value, &locator, &|p| p.is_file());
                        if let Some(i) = detail.events.iter().position(|(id, _)| *id == view.id) {
                            detail.index = i;
                        }
                        detail.set_view(view);
                    }
                    Err(e) => {
                        detail.loading = false;
                        detail.error = Some(e.to_string());
                    }
                }
            }
            Msg::Status { id, res } => match res {
                Ok(status) => {
                    let mut short = id.clone();
                    for issue in self
                        .issues
                        .items
                        .iter_mut()
                        .chain(self.detail.as_mut().map(|d| &mut d.issue))
                        .filter(|i| i.id == id)
                    {
                        issue.status = status.clone();
                        short = issue.short_id.clone();
                    }
                    let verb = if status == "resolved" {
                        "Resolved"
                    } else {
                        "Unresolved"
                    };
                    self.say(format!("{verb} {short} · s to undo"), Tone::Ok);
                }
                Err(e) => self.say(e.to_string(), Tone::Error),
            },
        }
    }

    // ---- targets ---------------------------------------------------------

    /// The issue an issue action applies to: the opened one in [3], the cursor row in [2].
    fn target_issue(&self) -> Option<&Issue> {
        if self.view_logs {
            return None;
        }
        match self.focus {
            2 => self
                .detail
                .as_ref()
                .map(|d| &d.issue)
                .or_else(|| self.issues.current()),
            1 => self.issues.current(),
            _ => None,
        }
    }

    pub fn cursor_label(&self) -> String {
        // In the Trace tab, the row under the [3] cursor: a span's op, a line's time.
        if self.view_logs && self.focus == 2 && self.log_tab == LogTab::Trace {
            let row = self
                .trace_lines()
                .and_then(|lines| lines.into_iter().nth(self.preview.index))
                .and_then(|l| l.row);
            if let (Some(row), Some(trace)) = (row, &self.trace) {
                return match row {
                    TraceRow::Span(i) => trace.spans[i].op.clone(),
                    TraceRow::Log(j) => field(&trace.logs[j], "timestamp"),
                };
            }
        }
        if self.view_logs && self.focus > 0 {
            return self
                .logs
                .current()
                .map(|l| field(l, "timestamp"))
                .unwrap_or_default();
        }
        match self.focus {
            0 => self
                .context
                .current()
                .map(|r| self.ctx_text(r))
                .unwrap_or_default()
                .trim()
                .to_owned(),
            2 => match self.detail.as_ref() {
                Some(d) => match d.frame() {
                    Some(f) => format!(
                        "frame {}:{}",
                        f.file.rsplit('/').next().unwrap_or(&f.file),
                        f.line.unwrap_or(0)
                    ),
                    None => d.issue.short_id.clone(),
                },
                None => self
                    .issues
                    .current()
                    .map(|i| i.short_id.clone())
                    .unwrap_or_default(),
            },
            _ => self
                .issues
                .current()
                .map(|i| i.short_id.clone())
                .unwrap_or_default(),
        }
    }

    pub fn environment_label(&self) -> String {
        self.filters
            .environment
            .clone()
            .unwrap_or_else(|| ALL_ENVIRONMENTS.into())
    }

    pub fn ctx_text(&self, row: CtxRow) -> String {
        let active = self
            .scope
            .as_ref()
            .map(|s| (s.org.slug.as_str(), s.project.slug.as_str()));
        self.context
            .row_text(row, active, &self.environment_label(), &self.filters.period)
    }

    /// Plain text of every row in a panel, for search.
    pub fn panel_rows(&self, panel: usize) -> Vec<String> {
        match panel {
            0 => self
                .context
                .rows()
                .into_iter()
                .map(|r| self.ctx_text(r))
                .collect(),
            1 if self.view_logs => (0..self.logs.len())
                .map(|i| self.logs.row_text(i, 200))
                .collect(),
            1 => (0..self.issues.len())
                .map(|i| self.issues.row_text(i, 200))
                .collect(),
            _ => match &self.detail {
                Some(d) => d.rows().into_iter().map(|r| r.text).collect(),
                None => self.preview_rows(),
            },
        }
    }

    /// `[3]` in Logs as text, for search and paging.
    fn log_tab_rows(&self) -> Vec<String> {
        self.log_tab_lines().iter().map(Styled::text).collect()
    }

    pub fn preview_rows(&self) -> Vec<String> {
        if self.view_logs {
            return self.log_tab_rows();
        }
        let Some(issue) = self.issues.current() else {
            return vec![if self.scope.is_none() {
                "Choose a project in [1]".into()
            } else {
                String::new()
            }];
        };
        vec![
            issue.title.clone(),
            issue.culprit.clone(),
            String::new(),
            format!(
                "{} | first seen {} ago | last seen {} ago",
                crate::ui::tui::features::issues::state_label(issue),
                time::ago(&issue.first_seen),
                time::ago(&issue.last_seen)
            ),
            format!(
                "{} events | {} users | {}",
                crate::ui::tui::features::issues::count(&issue.count),
                crate::ui::tui::features::issues::count(&issue.user_count),
                issue.assignee()
            ),
            String::new(),
            "[Enter] Details  re[s]olve  [o]pen web  [y]ank".into(),
        ]
    }

    fn set_panel_cursor(&mut self, panel: usize, index: usize) {
        match panel {
            0 => self.context.cursor.index = index,
            1 if self.view_logs => self.logs.cursor.index = index,
            1 => self.issues.cursor.index = index,
            _ => match self.detail.as_mut() {
                Some(d) => d.cursor.index = index,
                None => self.preview.index = index,
            },
        }
    }

    fn panel_cursor(&self, panel: usize) -> usize {
        match panel {
            0 => self.context.cursor.index,
            1 if self.view_logs => self.logs.cursor.index,
            1 => self.issues.cursor.index,
            _ => self
                .detail
                .as_ref()
                .map_or(self.preview.index, |d| d.cursor.index),
        }
    }

    // ---- keys ------------------------------------------------------------

    pub fn key(&mut self, key: KeyEvent, fits: bool) -> Option<Effect> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if !fits {
            return (key.code == KeyCode::Char('q')).then_some(Effect::Quit);
        }
        if let Some(help) = self.help.as_mut() {
            if help.key(key) {
                self.help = None;
            }
            return None;
        }
        if let Some(palette) = self.palette.as_mut() {
            match palette.key(key) {
                PaletteOutcome::Keep => {}
                PaletteOutcome::Close => self.palette = None,
                PaletteOutcome::Run(action) => {
                    self.palette = None;
                    return self.run(action);
                }
            }
            return None;
        }
        if self.form.is_some() {
            self.form_key(key);
            return None;
        }
        if self.search_input.is_some() {
            self.search_key(key);
            return None;
        }
        if self.wk.is_open() {
            match key.code {
                KeyCode::Esc => self.wk.cancel(),
                KeyCode::Backspace => {
                    self.wk.back();
                }
                KeyCode::Char(c) => match self.wk.press(c) {
                    WkOutcome::Action(action) => return self.run(action),
                    WkOutcome::Unknown => self.say("Unknown key", Tone::Info),
                    _ => {}
                },
                _ => self.wk.cancel(),
            }
            return None;
        }
        if ctrl && key.code == KeyCode::Char('c') {
            self.say("Ctrl+c does not quit; q closes, Esc goes back", Tone::Info);
            return None;
        }
        if ctrl && key.code == KeyCode::Char('o') {
            self.back();
            return None;
        }
        let was_pending = self.nav.is_pending();
        match self.nav.press(key) {
            NavStep::Move(nav) => {
                self.move_cursor(nav);
                return None;
            }
            NavStep::Pending => return None,
            NavStep::Other if was_pending && is_action_key(key) => return None, // a pending g only cancels
            NavStep::Other => {}
        }
        match key.code {
            KeyCode::Char(' ') => self.wk.open(),
            KeyCode::Char('?') => return self.run(Action::Help),
            KeyCode::Char('q') => return self.run(Action::Quit),
            KeyCode::Esc => self.escape(),
            KeyCode::Tab => self.focus = (self.focus + 1) % 3,
            KeyCode::BackTab => self.focus = (self.focus + 2) % 3,
            KeyCode::Char('l') | KeyCode::Right => self.focus = (self.focus + 1).min(2),
            KeyCode::Char('h') | KeyCode::Left => self.focus = self.focus.saturating_sub(1),
            KeyCode::Char(c @ '1'..='3') => {
                self.focus = panels::index_for_key(c, 3).unwrap_or(self.focus)
            }
            KeyCode::Char('/') => return self.run(Action::Find),
            KeyCode::Char('n') => self.jump_match(false),
            KeyCode::Char('N') => self.jump_match(true),
            KeyCode::Char('F') => return self.run(Action::Filters),
            KeyCode::Char('r') => return self.run(Action::Refresh),
            KeyCode::Char('s') => return self.run(Action::Resolve),
            KeyCode::Char('o') => return self.run(Action::OpenWeb),
            KeyCode::Char('t') => return self.run(Action::Trace),
            KeyCode::Char('y') => return self.run(Action::Yank),
            KeyCode::Char('x') => return self.run(Action::Mark),
            KeyCode::Char('X') => return self.run(Action::ClearMarks),
            KeyCode::Char('S') => return self.run(Action::Send),
            KeyCode::Char('e') => return self.run(Action::Editor),
            // [ ] switch the tabs of the focused panel, like gtui's: in [3] of a log line
            // Log line | Span | Trace, elsewhere the Issues | Logs view of [2].
            KeyCode::Char(c @ ('[' | ']')) if self.focus == 2 && self.view_logs => {
                self.log_tab = self.log_tab.step(c == '[');
                self.preview.reset();
                self.load_log_tab();
            }
            // [3] of an issue has no tabs; the views of [2] switch from there.
            KeyCode::Char('[' | ']') if self.focus == 2 => self.say(
                "[ ] switch Issues / Logs in [2]; Space v i / v l from anywhere",
                Tone::Info,
            ),
            KeyCode::Char('[' | ']') => {
                let action = if self.view_logs {
                    Action::Issues
                } else {
                    Action::Logs
                };
                let focus = self.focus;
                self.run(action);
                // Stay in [3] when switching from there; [1] is not affected.
                self.focus = if focus == 0 { 0 } else { focus.max(1) };
            }
            KeyCode::Char('J') => self.step_event(1),
            KeyCode::Char('K') => self.step_event(-1),
            KeyCode::Enter => self.enter(),
            _ => {}
        }
        None
    }

    fn move_cursor(&mut self, nav: tuikit::Nav) {
        match self.focus {
            0 => {
                let len = self.context.rows().len();
                self.context.cursor.nav(nav, len);
            }
            1 if self.view_logs => {
                let len = self.logs.len();
                self.logs.cursor.nav(nav, len);
                self.preview.reset();
                self.land_on_line();
                if self.log_tab != LogTab::Line {
                    self.tab_due = Some(std::time::Instant::now());
                }
            }
            1 => {
                let len = self.issues.len();
                self.issues.cursor.nav(nav, len);
                self.preview.reset();
            }
            _ => match self.detail.as_mut() {
                Some(d) => d.nav(nav),
                None => {
                    let len = self.preview_rows().len();
                    self.preview.nav(nav, len);
                }
            },
        }
    }

    fn escape(&mut self) {
        if !self.search[self.focus].is_empty() {
            self.search[self.focus].clear();
        } else if self.focus == 2 && self.view_logs && self.detail.is_none() {
            // [3] of a log line, one step at a time: close the opened row, back to the
            // Log line tab, then back to the list.
            if self.trace_open.take().is_some() {
                self.land_on_line();
            } else if self.log_tab != LogTab::Line {
                self.log_tab = LogTab::Line;
                self.preview.reset();
            } else {
                self.focus = 1;
            }
        } else if self.focus == 2 {
            self.back();
        }
    }

    /// Back in the detail: previous section first, then close it and return to the list.
    fn back(&mut self) {
        if let Some(detail) = self.detail.as_mut()
            && !detail.back()
        {
            self.detail = None;
            self.search[2].clear();
            self.focus = 1;
        }
    }

    fn enter(&mut self) {
        match self.focus {
            0 => match self.context.current() {
                Some(CtxRow::Org(i)) => {
                    let node = &mut self.context.orgs[i];
                    node.expanded = !node.expanded;
                    if node.expanded && node.projects.is_none() && !node.loading {
                        self.load_projects(i);
                    }
                }
                Some(CtxRow::Project(o, p)) => {
                    let node = &self.context.orgs[o];
                    let project = node.projects.as_ref().expect("row exists")[p].clone();
                    self.activate(node.org.clone(), project);
                }
                Some(CtxRow::Environment) => self.open_filters(1),
                Some(CtxRow::Period) => self.open_filters(2),
                None => {}
            },
            1 if self.view_logs => {
                if self.logs.on_more_row() {
                    self.load_logs(true);
                } else if self.logs.current().is_some() {
                    self.focus = 2;
                    if !self.logs.text.trim().is_empty() && self.log_tab == LogTab::Line {
                        self.search[2] = self.logs.text.trim().to_owned();
                    }
                    self.load_log_tab();
                }
            }
            1 => {
                if self.issues.on_more_row() {
                    self.load_issues(true);
                } else if let Some(issue) = self.issues.current().cloned() {
                    self.open_issue(issue);
                }
            }
            _ if self.view_logs => match self.log_tab {
                LogTab::Line => {
                    if !self.logs.text.trim().is_empty() {
                        self.search[2] = self.logs.text.trim().to_owned();
                    }
                    self.load_log_item();
                }
                LogTab::Span => self.load_span(true),
                LogTab::Trace => self.toggle_trace_row(),
            },
            _ => {
                let Some(detail) = self.detail.as_mut() else {
                    return;
                };
                match detail.current() {
                    Target::Frame(i) => {
                        if let Some(open) = detail.expanded.get_mut(i) {
                            *open = !*open;
                        }
                    }
                    Target::Libs => {
                        detail.show_libs = !detail.show_libs;
                        detail.snap();
                    }
                    Target::Event(i) => self.load_event(i),
                    Target::None => {}
                }
            }
        }
    }

    fn step_event(&mut self, delta: isize) {
        let Some(detail) = self.detail.as_ref().filter(|_| self.focus == 2) else {
            return;
        };
        let next = detail.index as isize + delta;
        if next < 0 {
            self.say("Latest event", Tone::Info);
        } else if next as usize >= detail.events.len() {
            self.say(
                if detail.events.is_empty() {
                    "Events are still loading"
                } else {
                    "Oldest loaded event"
                },
                Tone::Info,
            );
        } else {
            self.load_event(next as usize);
        }
    }

    pub fn run(&mut self, action: Action) -> Option<Effect> {
        match action {
            Action::Palette => {
                let items = self
                    .defs
                    .iter()
                    .filter(|d| d.action.as_ref().is_some_and(|a| *a != Action::Palette))
                    .map(|d| {
                        (
                            palette_label(&self.defs, d),
                            d.synonyms,
                            d.action.clone().expect("filtered"),
                        )
                    })
                    .collect();
                self.palette = Some(Palette::new(items));
            }
            Action::Trace if self.view_logs => {
                self.log_tab = LogTab::Trace;
                self.focus = 2;
                self.load_trace(false);
            }
            Action::Trace => self.say("Choose a log line in Logs first", Tone::Info),
            Action::Issues => {
                self.detail = None;
                self.view_logs = false;
                self.search[1].clear();
                self.focus = 1;
            }
            Action::Logs => {
                self.detail = None;
                self.view_logs = true;
                self.search[1].clear();
                self.focus = 1;
                if self.logs.seq == 0 {
                    self.load_logs(false);
                }
            }
            Action::Section(section) => match self.detail.as_mut() {
                Some(detail) => {
                    detail.open_section(section);
                    self.focus = 2;
                }
                None => self.say("Open an issue first: Enter in [2]", Tone::Info),
            },
            Action::Resolve => self.resolve(),
            Action::Refresh => match self.focus {
                0 => self.load_orgs(),
                2 if self.view_logs && self.log_tab == LogTab::Trace => self.load_trace(true),
                2 if self.view_logs && self.log_tab == LogTab::Span => self.load_span(true),
                _ if self.view_logs => self.load_logs(false),
                1 => self.load_issues(false),
                _ => match self
                    .detail
                    .as_ref()
                    .map(|d| (d.index, d.events.is_empty(), d.issue.clone()))
                {
                    Some((_, true, issue)) => self.open_issue(issue),
                    Some((index, false, _)) => self.load_event(index),
                    None => self.load_issues(false),
                },
            },
            Action::Find => {
                let panel = self.focus;
                let previous = (self.search[panel].clone(), self.panel_cursor(panel));
                self.search_input = Some(SearchInput {
                    panel,
                    input: LineInput::new(self.search[panel].clone()),
                    previous,
                });
            }
            Action::Filters => self.open_filters(0),
            Action::Yank => self.yank(),
            Action::Mark => match self.mark_target() {
                Some((key, _)) if self.marked(&key) => self.marks.retain(|(k, _)| *k != key),
                Some(mark) => self.marks.push(mark),
                None => self.say("Move to an issue or a log line to mark it", Tone::Info),
            },
            Action::ClearMarks => self.marks.clear(),
            Action::Send => self.send_marked(),
            Action::OpenWeb => self.open_web(),
            Action::Editor => return self.editor(),
            Action::Help => self.help = Some(ScrollPopup::default()),
            Action::Quit => {
                if self.detail.is_some() && self.focus == 2 {
                    self.detail = None;
                    self.focus = 1;
                } else {
                    return Some(Effect::Quit);
                }
            }
        }
        None
    }

    fn resolve(&mut self) {
        let Some(scope) = &self.scope else { return };
        let Some(issue) = self.target_issue() else {
            self.say("No issue under the cursor", Tone::Info);
            return;
        };
        let status = if issue.status == "resolved" {
            "unresolved"
        } else {
            "resolved"
        };
        let id = issue.id.clone();
        let (org, host) = (scope.org.clone(), self.host.clone());
        self.say(
            format!(
                "{} {}…",
                if status == "resolved" {
                    "Resolving"
                } else {
                    "Unresolving"
                },
                issue.short_id
            ),
            Tone::Info,
        );
        self.spawn(move |c| {
            let res = core_issues::set_status(&c, &host, &org, &id, status);
            Msg::Status { id, res }
        });
    }

    pub fn marked(&self, key: &str) -> bool {
        self.marks.iter().any(|(k, _)| k == key)
    }

    /// The issue or log line under the cursor, as a mark.
    fn mark_target(&self) -> Option<(String, String)> {
        if self.view_logs {
            let line = self.logs.current()?;
            return Some((
                format!("log:{}", field(line, "sentry.item_id")),
                log_text(line),
            ));
        }
        let issue = self.target_issue()?;
        let view = self
            .detail
            .as_ref()
            .filter(|d| d.issue.id == issue.id)
            .and_then(|d| d.view.as_ref());
        Some((format!("issue:{}", issue.id), issue_text(issue, view)))
    }

    fn trace_url(&self, id: &str) -> Option<String> {
        let scope = self.scope.as_ref()?;
        let web = match &scope.org.links.organization_url {
            Some(u) => u.trim_end_matches('/').to_owned(),
            None => format!("{}/organizations/{}", self.host, scope.org.slug),
        };
        Some(format!("{web}/explore/traces/trace/{id}/"))
    }

    /// Queue the marked items, or the one under the cursor, as one fix for factory.
    /// An unmarked log line first loads its attributes, span and trace; `tick` sends it.
    fn send_marked(&mut self) {
        if self.marks.is_empty()
            && self.view_logs
            && let Some(line) = self.logs.current()
        {
            self.send_due = Some(field(line, "sentry.item_id"));
            self.load_log_item();
            self.load_span(false);
            self.load_trace(false);
            return self.say("Collecting the log line, its span and trace…", Tone::Info);
        }
        let items: Vec<(String, String)> = if self.marks.is_empty() {
            self.mark_target().into_iter().collect()
        } else {
            self.marks.clone()
        };
        self.send_items(items);
    }

    fn try_send_log(&mut self, id: &str) {
        let Some(line) = self.logs.current() else {
            return;
        };
        if field(line, "sentry.item_id") != id {
            self.send_due = None;
            return self.say("Not sent: the cursor left the log line", Tone::Info);
        }
        let (trace, span) = (field(line, "trace"), field(line, "span_id"));
        let ready = !self.logs.item_loading
            && (trace.is_empty()
                || self
                    .trace
                    .as_ref()
                    .is_some_and(|t| t.id == trace && !t.loading))
            && (span.is_empty()
                || self
                    .span
                    .as_ref()
                    .is_some_and(|s| s.id == span && s.attrs.is_some()));
        if ready {
            self.send_due = None;
            let item = (format!("log:{id}"), self.log_fix_text());
            self.send_items(vec![item]);
        }
    }

    /// The log line under the cursor for a fix: all its attributes, request span and trace.
    fn log_fix_text(&self) -> String {
        let Some(line) = self.logs.current() else {
            return String::new();
        };
        let text = |lines: Vec<Styled>| {
            lines
                .iter()
                .map(Styled::text)
                .collect::<Vec<_>>()
                .join("\n")
        };
        let first = log_text(line).lines().next().unwrap_or_default().to_owned();
        let mut body = format!("{first}\n");
        let trace = field(line, "trace");
        if let Some(url) = self.trace_url(&trace).filter(|_| !trace.is_empty()) {
            body.push_str(&format!("\nTrace: {url}\n"));
        }
        body.push_str(&format!(
            "\n## Log line\n\n{}\n",
            text(self.logs.detail_lines())
        ));
        body.push_str(&format!(
            "\n## Request span\n\n{}\n",
            text(self.span_tab_lines())
        ));
        if let Some(lines) = self.trace_lines() {
            let lines = lines.into_iter().map(|l| l.styled).collect();
            body.push_str(&format!(
                "\n## Trace (▶ is this log line)\n\n{}\n",
                text(lines)
            ));
        }
        body
    }

    fn send_items(&mut self, items: Vec<(String, String)>) {
        let Some((_, first)) = items.first() else {
            return self.say("Mark issues or log lines with x first", Tone::Info);
        };
        let title = match (items.len(), &self.scope) {
            (1, _) => first.lines().next().unwrap_or_default().to_owned(),
            (n, Some(s)) => format!("{n} Sentry items in {}/{}", s.org.slug, s.project.slug),
            (n, None) => format!("{n} Sentry items"),
        };
        let body: Vec<&str> = items.iter().map(|(_, text)| text.as_str()).collect();
        let fix = fixes::Fix {
            source: "sentui".into(),
            title,
            body: body.join("\n\n"),
            project: self
                .root
                .as_ref()
                .map(|r| r.display().to_string())
                .unwrap_or_default(),
        };
        match fixes::Queue::from_env().send(&fix) {
            Ok(id) => {
                self.marks.clear();
                self.say(format!("Sent to factory as {id}: {}", fix.title), Tone::Ok);
            }
            Err(error) => self.say(error, Tone::Error),
        }
    }

    fn yank(&mut self) {
        let text = match (self.focus, self.detail.as_ref()) {
            (2, _) if self.view_logs => self.tab_yank(),
            (1, _) if self.view_logs => self.logs.current().map(|l| field(l, "message")),
            (2, Some(d)) => match d.frame() {
                Some(f) => Some(match (&f.local, f.line) {
                    (Some(path), Some(line)) => format!("{}:{line}", path.display()),
                    (_, Some(line)) => format!("{}:{line}", f.file),
                    _ => f.file.clone(),
                }),
                None => d.view.as_ref().map(|v| v.id.clone()),
            },
            _ => self.target_issue().map(|i| i.short_id.clone()),
        };
        match text {
            Some(text) if clip::copy(&text) => self.say(format!("Copied {text}"), Tone::Ok),
            Some(text) => self.say(
                format!("No clipboard; select manually: {text}"),
                Tone::Error,
            ),
            None => self.say("Nothing to copy here", Tone::Info),
        }
    }

    fn open_web(&mut self) {
        let url = match (self.focus, self.detail.as_ref()) {
            (1 | 2, _) if self.view_logs => {
                let trace = self.logs.current().map(|l| field(l, "trace"));
                trace.and_then(|id| self.trace_url(&id))
            }
            (2, Some(d)) => d
                .view
                .as_ref()
                .map(|v| format!("{}events/{}/", d.issue.permalink, v.id))
                .or_else(|| Some(d.issue.permalink.clone())),
            _ => self.target_issue().map(|i| i.permalink.clone()),
        };
        match url.filter(|u| !u.is_empty()) {
            Some(url) if clip::open_url(&url) => self.say(format!("Opened {url}"), Tone::Ok),
            Some(url) => self.say(format!("Could not open browser: {url}"), Tone::Error),
            None => self.say("Nothing to open here", Tone::Info),
        }
    }

    fn editor(&mut self) -> Option<Effect> {
        let frame = self
            .detail
            .as_ref()
            .filter(|_| self.focus == 2)
            .and_then(|d| d.frame());
        match frame.map(|f| (f.local.clone(), f.line)) {
            Some((Some(path), line)) => {
                let editor = std::env::var("VISUAL")
                    .or_else(|_| std::env::var("EDITOR"))
                    .ok();
                let (program, args) = crate::ui::tui::features::event::editor_command(
                    self.config.editor_command.as_deref(),
                    editor.as_deref(),
                    &path,
                    line,
                );
                Some(Effect::Editor(program, args))
            }
            Some((None, _)) => {
                self.say("No local file for this frame", Tone::Info);
                None
            }
            None => {
                self.say("Move to a stack frame in [3] first", Tone::Info);
                None
            }
        }
    }

    // ---- filters form ----------------------------------------------------

    fn open_filters(&mut self, field: usize) {
        let Some(scope) = &self.scope else {
            self.say("Choose a project in [1] first", Tone::Info);
            return;
        };
        let mut envs = vec![ALL_ENVIRONMENTS.to_owned()];
        envs.extend(self.envs.iter().cloned());
        if let Some(current) = self
            .filters
            .environment
            .as_ref()
            .filter(|e| !envs.contains(e))
        {
            envs.push(current.clone());
        }
        let sort_label = SORTS
            .iter()
            .find(|(_, v)| *v == self.filters.sort)
            .map_or("Last seen", |(l, _)| *l);
        let fields = vec![
            Field::text("Query", self.filters.query.clone()),
            Field::choice("Environment", envs, &self.environment_label()),
            Field::choice(
                "Period",
                core_issues::PERIODS.iter().map(|p| p.to_string()).collect(),
                &self.filters.period,
            ),
            Field::choice(
                "Sort",
                SORTS.iter().map(|(l, _)| l.to_string()).collect(),
                sort_label,
            ),
        ];
        let target = format!("{} / {}", scope.org.slug, scope.project.slug);
        if self.view_logs {
            // Text, query, environment and period: logs are always newest first.
            let mut fields: Vec<Field> = fields.into_iter().take(3).collect();
            fields[0] = Field::text("Query", self.logs.query.clone());
            fields.insert(0, Field::text("Text", self.logs.text.clone()));
            let mut form = Form::new(
                "Search logs",
                target,
                fields,
                vec!["Cancel", "Clear", "Apply"],
            )
            // `field` counts issue filters: Environment is 1 there, 2 here.
            .focus_field(if field == 0 { 0 } else { field + 1 })
            .with_templates(self.saved_templates("Search logs"));
            form.note = "Text: anywhere in the line (message and every attribute), e.g. an e-mail\nQuery: Sentry search, e.g. severity:error".into();
            self.form = Some(form);
            return;
        }
        let mut form = Form::new("Filters", target, fields, vec!["Cancel", "Clear", "Apply"])
            .focus_field(field)
            .with_templates(self.saved_templates("Filters"));
        form.note = self.compose_note(&form);
        self.form = Some(form);
    }

    fn saved_templates(&self, form: &str) -> Templates {
        self.config
            .filter_templates
            .get(form)
            .cloned()
            .unwrap_or_default()
    }

    /// Persist the templates of the open form; the form already says what changed.
    fn save_templates(&mut self) {
        let Some(form) = &self.form else { return };
        let templates = form.templates().cloned().unwrap_or_default();
        self.config
            .filter_templates
            .insert(form.title.clone(), templates);
        if let Err(e) = config::save(&self.config) {
            self.say(format!("Could not save template: {e}"), Tone::Error);
        }
    }

    fn form_filters(form: &Form) -> Filters {
        let env = form.value(1);
        Filters {
            query: form.value(0).trim().to_owned(),
            environment: (env != ALL_ENVIRONMENTS).then_some(env),
            period: form.value(2),
            sort: SORTS
                .iter()
                .find(|(l, _)| *l == form.value(3))
                .map_or("date", |(_, v)| v)
                .to_owned(),
        }
    }

    fn compose_note(&self, form: &Form) -> String {
        let f = Self::form_filters(form);
        let env = f
            .environment
            .map(|e| format!(" environment={e}"))
            .unwrap_or_default();
        format!(
            "Sends: query={:?}{env} statsPeriod={} sort={}",
            f.query, f.period, f.sort
        )
    }

    fn form_key(&mut self, key: KeyEvent) {
        let Some(form) = self.form.as_mut() else {
            return;
        };
        let outcome = form.key(key);
        match outcome {
            FormOutcome::Templates => self.save_templates(),
            FormOutcome::Keep if self.view_logs => {}
            FormOutcome::Keep => {
                let form = self.form.as_ref().expect("open");
                let note = self.compose_note(form);
                self.form.as_mut().expect("open").note = note;
            }
            FormOutcome::Close | FormOutcome::Button("Cancel") => self.form = None,
            FormOutcome::Button("Clear") if self.view_logs => {
                self.form = None;
                self.logs.query.clear();
                self.logs.text.clear();
                self.apply_filters();
            }
            FormOutcome::Button(_) if self.view_logs => {
                let form = self.form.take().expect("open");
                self.logs.text = form.value(0).trim().to_owned();
                self.logs.query = form.value(1).trim().to_owned();
                let env = form.value(2);
                self.filters.environment = (env != ALL_ENVIRONMENTS).then_some(env);
                self.filters.period = form.value(3);
                self.apply_filters();
            }
            FormOutcome::Button("Clear") => {
                self.form = None;
                self.filters = Filters::default();
                self.apply_filters();
            }
            FormOutcome::Button(_) => {
                let filters = Self::form_filters(self.form.as_ref().expect("open"));
                self.form = None;
                self.filters = filters;
                self.apply_filters();
            }
        }
    }

    fn apply_filters(&mut self) {
        if let Some(scope) = &self.scope {
            let saved = Saved {
                org: scope.org.slug.clone(),
                project: scope.project.slug.clone(),
                environment: self.filters.environment.clone(),
            };
            self.remember(saved);
        }
        self.detail = None;
        self.issues.cursor.reset();
        self.load_issues(false);
        if self.view_logs {
            self.load_logs(false);
        }
        self.focus = 1;
    }

    // ---- search ----------------------------------------------------------

    pub fn matches(&self, panel: usize) -> Vec<usize> {
        let query = match &self.search_input {
            Some(s) if s.panel == panel => s.input.text.as_str(),
            _ => self.search[panel].as_str(),
        };
        if query.is_empty() {
            return Vec::new();
        }
        let rows = self.panel_rows(panel);
        (0..rows.len())
            .filter(|&i| smart_contains(&rows[i], query))
            .collect()
    }

    fn search_key(&mut self, key: KeyEvent) {
        let Some(search) = self.search_input.as_mut() else {
            return;
        };
        let panel = search.panel;
        match key.code {
            KeyCode::Esc => {
                let (query, cursor) = search.previous.clone();
                self.search_input = None;
                self.search[panel] = query;
                self.set_panel_cursor(panel, cursor);
            }
            KeyCode::Enter => {
                let query = search.input.text.clone();
                self.search_input = None;
                let found = self.matches_for(panel, &query);
                if found.is_empty() && !query.is_empty() {
                    let total = self.panel_rows(panel).len();
                    self.say(format!("0 matches in {total} loaded"), Tone::Info);
                    self.search[panel].clear();
                } else {
                    self.search[panel] = query;
                }
            }
            _ => {
                search.input.key(key);
                let (query, from) = (search.input.text.clone(), search.previous.1);
                let rows = self.panel_rows(panel);
                if let Some(i) = next_match(
                    rows.len(),
                    from.saturating_sub(1).min(rows.len().saturating_sub(1)),
                    false,
                    |i| !query.is_empty() && smart_contains(&rows[i], &query),
                ) {
                    self.set_panel_cursor(panel, i);
                }
            }
        }
    }

    fn matches_for(&self, panel: usize, query: &str) -> Vec<usize> {
        let rows = self.panel_rows(panel);
        (0..rows.len())
            .filter(|&i| !query.is_empty() && smart_contains(&rows[i], query))
            .collect()
    }

    fn jump_match(&mut self, backwards: bool) {
        let panel = self.focus;
        let query = self.search[panel].clone();
        if query.is_empty() {
            self.say("No search: press /", Tone::Info);
            return;
        }
        let rows = self.panel_rows(panel);
        let from = self.panel_cursor(panel);
        match next_match(rows.len(), from, backwards, |i| {
            smart_contains(&rows[i], &query)
        }) {
            Some(i) => {
                let wrapped = if backwards { i > from } else { i < from };
                self.set_panel_cursor(panel, i);
                if wrapped {
                    self.say("Wrapped", Tone::Info);
                }
            }
            None => self.say(format!("0 matches in {} loaded", rows.len()), Tone::Info),
        }
    }

    pub fn search_status(&self) -> Option<String> {
        let (panel, query) = match &self.search_input {
            Some(s) => (s.panel, s.input.text.clone()),
            None => (self.focus, self.search[self.focus].clone()),
        };
        if query.is_empty() && self.search_input.is_none() {
            return None;
        }
        let matches = self.matches(panel);
        let cursor = self.panel_cursor(panel);
        let at = matches
            .iter()
            .position(|&i| i == cursor)
            .map_or("-".into(), |p| (p + 1).to_string());
        Some(format!("/{query} [{at}/{}] loaded only", matches.len()))
    }

    pub fn help_lines(&self) -> Vec<String> {
        let mut lines = vec![
            "Drag in active pane; [y/Ctrl+c] copy selection, [Esc] cancel".into(),
            "Navigation".to_owned(),
            "  j/k  Up/Down       move     gg/G Home/End  first/last".into(),
            "  Ctrl+u/d  Ctrl+b/f  PgUp/PgDn   half page / page".into(),
            "  Tab Shift+Tab  h/l  1-3        change panel".into(),
            "  Enter  open / activate     Esc Ctrl+o  back     q  close / quit".into(),
            "  /  find in loaded rows     n/N  next / previous match".into(),
            String::new(),
            "Actions".into(),
            "  re[s]olve  toggles Resolved / Unresolved (s again undoes)".into(),
            "  [r]efresh  [F] filters  [o]pen web  [y]ank".into(),
            "  [x] mark an issue or log line, [X] clear, [S] send marked (or the current one) to factory".into(),
            "  [e]ditor  open the LOCAL frame under the cursor".into(),
            "  J/K  older / newer event of the opened issue".into(),
            "  [ ]  tabs of the focused panel: Issues / Logs in [2] (also Space v i, Space v l)".into(),
            "  in Logs: [F] searches in Sentry (Text: anywhere in the line), / in loaded".into(),
            "  in Logs: [3] has tabs Log line | Span | Trace, [ ] there; Span and Trace load by".into(),
            "    themselves once the cursor in [2] rests. In [3]: Enter opens (a Trace row lists".into(),
            "    its attributes under it), Esc steps back (row, Log line tab, [2]), y copies the".into(),
            "    row or value under the cursor (inside JSON: the whole JSON), r reloads the tab".into(),
            "    Span: the span the line was written in (a server span holds the request)".into(),
            "    Trace ([t]): the whole trace, spans as a tree, each log under its span".into(),
            "    trace = one request across services; span = one timed step in it (DB query, HTTP call)".into(),
            String::new(),
            "Space menu".into(),
        ];
        for def in &self.defs {
            let indent = "  ".repeat(def.keys.chars().count());
            let label = if def.action.is_some() {
                def.label.to_owned()
            } else {
                format!("+{}", def.label)
            };
            let key = def.keys.chars().last().map_or(String::new(), |c| {
                if c == ' ' {
                    "Space".into()
                } else {
                    c.to_string()
                }
            });
            lines.push(format!("{indent}{key:<6} {label}"));
        }
        lines.push(String::new());
        lines.push(format!(
            "Host {} · token from {}",
            self.host, self.token_source
        ));
        lines
    }
}

/// Keys that act, so a pending `g` swallows them instead of acting by accident.
fn is_action_key(key: KeyEvent) -> bool {
    matches!(
        key.code,
        KeyCode::Char('s' | 'r' | 'o' | 'e' | 'y' | 'q' | 'F' | 'J' | 'K' | '[' | ']')
            | KeyCode::Enter
    )
}

/// An issue for the fixer: summary, link and, when loaded, the event's stack trace.
fn issue_text(issue: &Issue, view: Option<&sentry_core::event::EventView>) -> String {
    let mut text = format!(
        "Sentry issue {}: {}\nCulprit: {} · level {} · {} events, {} users · last seen {}\n{}",
        issue.short_id,
        issue.title,
        issue.culprit,
        issue.level,
        issue.count,
        issue.user_count,
        issue.last_seen,
        issue.permalink,
    );
    if let Some(view) = view {
        text.push_str(&format!(
            "\nEvent {}: {} {}\nStack trace:",
            view.id, view.title, view.meta
        ));
        for frame in &view.frames {
            let file = frame
                .local
                .as_ref()
                .map_or(frame.file.clone(), |p| p.display().to_string());
            let line = frame.line.map(|l| format!(":{l}")).unwrap_or_default();
            let library = if frame.in_app { "" } else { " (library)" };
            text.push_str(&format!("\n  {file}{line} in {}{library}", frame.function));
        }
    }
    text
}

/// A log line for the fixer: its message first, then every attribute.
fn log_text(line: &LogLine) -> String {
    let mut text = format!(
        "Sentry log {} {}: {}",
        field(line, "timestamp"),
        field(line, "severity"),
        field(line, "message")
    );
    for key in line.keys() {
        text.push_str(&format!("\n  {key}: {}", field(line, key)));
    }
    text
}

#[cfg(test)]
mod fix_tests {
    use super::*;
    use sentry_core::event::{EventView, Frame};

    #[test]
    fn issue_text_carries_link_and_the_loaded_stack_trace() {
        let issue: Issue = serde_json::from_value(serde_json::json!({
            "id": "1", "shortId": "API-7", "title": "KeyError: x", "culprit": "app.view",
            "level": "error", "count": "12", "permalink": "https://sentry/issues/1/"
        }))
        .unwrap();
        let frame = |in_app| Frame {
            file: "app/view.py".into(),
            function: "get".into(),
            line: Some(42),
            in_app,
            context: Vec::new(),
            local: None,
        };
        let view = EventView {
            id: "e1".into(),
            title: "KeyError".into(),
            meta: String::new(),
            frames: vec![frame(true), frame(false)],
            breadcrumbs: Vec::new(),
            tags: Vec::new(),
            context: Vec::new(),
        };
        let text = issue_text(&issue, Some(&view));
        assert!(text.starts_with("Sentry issue API-7: KeyError: x\n"));
        assert!(text.contains("https://sentry/issues/1/"));
        assert!(text.contains("\n  app/view.py:42 in get\n  app/view.py:42 in get (library)"));
        assert!(!issue_text(&issue, None).contains("Stack trace"));
    }

    #[test]
    fn log_text_starts_with_the_message() {
        let line: LogLine = serde_json::from_value(serde_json::json!({
            "message": "db down", "severity": "error", "timestamp": "t", "trace": "abc"
        }))
        .unwrap();
        let text = log_text(&line);
        assert!(text.starts_with("Sentry log t error: db down"));
        assert!(text.contains("\n  trace: abc"));
    }
}
