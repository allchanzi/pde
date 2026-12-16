//! The workspace: four numbered panels, the active repository and its views,
//! background loads and the composition of the feature slices.
mod commands;
mod detail;
mod filter_form;
mod form;
mod input;
mod jobs;
mod keys;
mod list;
mod ops;
mod overlay;
mod render;
mod search;
mod system;
mod text;
mod textarea;
mod theme;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::ui::tui::list::{ListState, Load, More};
use forge_core::features::context::{self, Checkout, HostEntry};
use forge_core::features::{cicd, repositories, requests};
use forge_core::shared::cli::CliError;
use forge_core::shared::doc::{
    Cell, Detail, Jump, Loader, Open, Page, Row, RowData, TextLine, Tone, WorkView,
};
use forge_core::shared::form::Filters;
use forge_core::shared::identity::{HostRef, Provider, RepoRef};
use forge_core::shared::store::Store;
use forge_core::shared::time;
use forge_core::work;

pub use render::draw;

use detail::{DetailPane, Frame};
use jobs::{Done, Jobs, Kind, Output};
use overlay::Overlay;

const PREVIEW_DELAY: Duration = Duration::from_millis(150);
const LIVE_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Context,
    Repos,
    Work,
    Detail,
}

impl Panel {
    pub const ALL: [Self; 4] = [Self::Context, Self::Repos, Self::Work, Self::Detail];

    pub fn number(self) -> usize {
        self as usize + 1
    }

    fn from_number(n: usize) -> Option<Self> {
        Self::ALL.get(n.checked_sub(1)?).copied()
    }
}

/// Arrangement for the terminal size (section 4 of the specification).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// ≥ 110 × 28: two columns, four panels.
    Wide,
    /// ≥ 80 × 24: context and repositories collapse to title rows.
    Medium,
    /// ≥ 40 × 10: only the focused panel.
    Small,
    TooSmall,
}

impl Layout {
    pub fn for_size(width: u16, height: u16) -> Self {
        if width < 40 || height < 10 {
            Self::TooSmall
        } else if width >= 110 && height >= 28 {
            Self::Wide
        } else if width >= 80 && height >= 24 {
            Self::Medium
        } else {
            Self::Small
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Account {
    Checking,
    Ready(String),
    Failed(CliError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    AllHosts,
    Host(HostRef),
    Pinned,
    Recent,
    Checkout,
}

impl Scope {
    fn label(&self) -> String {
        match self {
            Self::AllHosts => "All hosts".into(),
            Self::Host(host) => format!("{} / {}", host.provider.name(), host.host),
            Self::Pinned => "Pinned repositories".into(),
            Self::Recent => "Recent repositories".into(),
            Self::Checkout => "Current directory".into(),
        }
    }
}

struct Source {
    host: HostRef,
    page: usize,
    more: bool,
}

#[derive(Default)]
struct RepoLoad {
    token: u64,
    pending: usize,
    rows: Vec<Row>,
    failures: Vec<Row>,
    first_error: Option<CliError>,
    append: bool,
}

pub struct ViewState {
    pub list: ListState,
    pub filters: Filters,
    pub token: u64,
}

pub struct Workspace {
    pub repo: RepoRef,
    pub view: WorkView,
    pub views: HashMap<WorkView, ViewState>,
    pub branch: Option<String>,
    pub local_path: Option<String>,
}

impl Workspace {
    pub fn current(&self) -> Option<&ViewState> {
        self.views.get(&self.view)
    }

    fn current_mut(&mut self) -> Option<&mut ViewState> {
        self.views.get_mut(&self.view)
    }

    /// Title of `[3]`: native names per provider and dataset.
    pub fn title(&self) -> String {
        let p = self.repo.provider;
        match self.view {
            WorkView::Overview => "Overview".into(),
            WorkView::Requests => p.requests_title().into(),
            WorkView::Issues => "Issues".into(),
            WorkView::Branches => "Branches".into(),
            WorkView::Cicd => self
                .current()
                .map_or("CI/CD".into(), |v| cicd::title(p, &v.filters).into()),
            WorkView::Registry => "Container images".into(),
        }
    }
}

/// One local operation for `Space A`.
pub struct ActivityEntry {
    /// Non-zero for operations started from a form.
    pub id: u64,
    pub action: String,
    pub target: String,
    pub started: i64,
    pub finished: Option<i64>,
    pub state: &'static str,
    pub output: String,
    /// Live output and cancellation of a running operation.
    pub handle: Option<forge_core::shared::action::OpHandle>,
    /// A remote write (quit asks first while it runs).
    pub write: bool,
}

/// A program that takes over the terminal; all input belongs to it.
pub struct Handoff {
    pub program: String,
    pub args: Vec<String>,
    pub kind: HandoffKind,
}

pub enum HandoffKind {
    Login(HostRef),
    Command(String),
    /// $VISUAL/$EDITOR on a temporary file holding a form field.
    Editor {
        path: PathBuf,
        field: usize,
    },
}

/// How gtui was started.
pub struct Start {
    pub dir: PathBuf,
    pub repo_url: Option<String>,
}

pub struct App {
    pub text_area: std::cell::Cell<ratatui::layout::Rect>,
    pub store: Store,
    pub hosts: Vec<HostEntry>,
    pub accounts: HashMap<HostRef, Account>,
    pub checkout: Option<Checkout>,

    pub focus: Panel,
    pub layout: Layout,
    context_items: Vec<Scope>,
    pub context: ListState,
    pub scope: Scope,
    pub repos: ListState,
    pub repo_filters: Filters,
    sources: Vec<Source>,
    repo_load: RepoLoad,
    pub active: Option<Workspace>,
    pub detail: DetailPane,

    pub overlays: Vec<Overlay>,
    pub which_key: whichkey::WhichKey<commands::Command>,
    nav: tuikit::NavKeys,
    /// Status-line message; errors stay until a key acknowledges them.
    pub message: Option<tuikit::Message>,
    pub activity: Vec<ActivityEntry>,
    jobs: Jobs,
    /// Escape sequences (OSC 52) to write before the next frame.
    pub terminal_out: Vec<String>,
    /// A program that needs the whole terminal (login, editor).
    pub handoff: Option<Handoff>,
    pub quit: bool,
    /// Drop queued key events before the next key (a confirmation opened).
    pub flush_input: bool,
    /// Directory gtui was started in.
    pub cwd: PathBuf,
    /// Next step offered after a partial result (Retry clone).
    pub follow_up: Option<forge_core::shared::action::Action>,
    pub actions: ops::Actions,
    /// Body rows of each panel in the last frame, for paging.
    pub page_rows: [usize; 4],
}

impl App {
    pub fn new(start: Start) -> Self {
        let store = Store::load();
        let hosts = context::discover(&store.host_provider);
        let checkout = context::checkout(&start.dir);
        let mut app = Self {
            text_area: Default::default(),
            store,
            hosts,
            accounts: HashMap::new(),
            checkout,
            focus: Panel::Repos,
            layout: Layout::Wide,
            context_items: Vec::new(),
            context: ListState::default(),
            scope: Scope::AllHosts,
            repos: ListState::default(),
            repo_filters: repositories::filters(),
            sources: Vec::new(),
            repo_load: RepoLoad::default(),
            active: None,
            detail: DetailPane::default(),
            overlays: Vec::new(),
            which_key: commands::which_key(),
            nav: tuikit::NavKeys::default(),
            message: None,
            activity: Vec::new(),
            jobs: Jobs::new(),
            terminal_out: Vec::new(),
            handoff: None,
            quit: false,
            flush_input: false,
            cwd: start.dir.clone(),
            follow_up: None,
            actions: ops::Actions::default(),
            page_rows: [10; 4],
        };
        app.mark_interrupted();
        app.verify_accounts();
        app.rebuild_context();
        app.choose_start(start.repo_url);
        app
    }

    fn choose_start(&mut self, repo_url: Option<String>) {
        if let Some(url) = repo_url {
            match self.repo_from_url(&url) {
                Ok(repo) => {
                    self.activate(repo);
                    self.set_scope(Scope::Recent);
                }
                Err(reason) => {
                    self.set_scope(Scope::AllHosts);
                    self.say(reason, Tone::Bad);
                }
            }
            return;
        }
        let Some(checkout) = &self.checkout else {
            self.set_scope(Scope::AllHosts);
            return;
        };
        let root = checkout.root.display().to_string();
        let identities: Vec<(String, String, String)> = checkout
            .identities()
            .iter()
            .map(|r| (r.url.clone(), r.host.clone(), r.path.clone()))
            .collect();
        let remembered = self.store.checkout_remote.get(&root).cloned();
        let chosen = identities
            .iter()
            .find(|(url, _, _)| Some(url) == remembered.as_ref())
            .or_else(|| (identities.len() == 1).then(|| &identities[0]))
            .cloned();
        self.set_scope(Scope::Checkout);
        match chosen {
            Some((_, host, path)) => match self.provider_for(&host) {
                Some(provider) => self.activate(RepoRef::new(provider, host, &path)),
                None => {
                    self.focus = Panel::Repos;
                    self.say(
                        format!("Unknown host {host}: assign GitHub or GitLab in Space Space"),
                        Tone::Warn,
                    );
                }
            },
            None if identities.is_empty() => {
                self.set_scope(Scope::AllHosts);
                self.say("This checkout has no GitHub/GitLab remote", Tone::Muted);
            }
            None => {
                self.focus = Panel::Repos;
                self.say(
                    "Several remote identities: choose one with Enter",
                    Tone::Warn,
                );
            }
        }
    }

    fn repo_from_url(&self, url: &str) -> Result<RepoRef, String> {
        work::repo_from_url(&self.hosts, &self.store, url)
    }

    /// Provider of a host: configured CLI hosts, explicit choice, well-known names.
    pub fn provider_for(&self, host: &str) -> Option<Provider> {
        work::provider_for(&self.hosts, &self.store, host)
    }

    pub fn say(&mut self, text: impl Into<String>, tone: Tone) {
        let status = match tone {
            Tone::Good | Tone::Added => tuikit::Status::Done,
            Tone::Bad | Tone::Removed => tuikit::Status::Error,
            Tone::Warn => tuikit::Status::Warning,
            _ => tuikit::Status::Idle,
        };
        self.message = Some(tuikit::Message::new(status, text));
    }

    fn save_store(&mut self) {
        if let Err(error) = self.store.save() {
            self.say(format!("Could not save local state: {error}"), Tone::Warn);
        }
    }

    // ---- accounts and context -------------------------------------------------

    fn verify_accounts(&mut self) {
        let hosts: Vec<HostEntry> = self.hosts.clone();
        for entry in hosts {
            if !entry.cli_installed {
                self.accounts.insert(
                    entry.host.clone(),
                    Account::Failed(CliError::Missing(format!(
                        "{} is not installed",
                        entry.host.provider.cli()
                    ))),
                );
                continue;
            }
            self.accounts.insert(entry.host.clone(), Account::Checking);
            let token = self.jobs.token();
            let host = entry.host.clone();
            self.jobs
                .spawn(token, Kind::Account(host.clone()), move || {
                    Output::Account(context::account(&host))
                });
        }
    }

    pub fn account_text(&self, host: &HostRef) -> String {
        match self.accounts.get(host) {
            Some(Account::Ready(login)) => login.clone(),
            Some(Account::Checking) => format!("{} · checking account…", host.host),
            Some(Account::Failed(error)) => format!("{} · {}", host.host, error.title()),
            None => host.host.clone(),
        }
    }

    pub fn me(&self, host: &HostRef) -> Option<String> {
        match self.accounts.get(host) {
            Some(Account::Ready(login)) => Some(login.clone()),
            _ => None,
        }
    }

    fn rebuild_context(&mut self) {
        let mut items = vec![Scope::AllHosts];
        items.extend(self.hosts.iter().map(|h| Scope::Host(h.host.clone())));
        items.push(Scope::Pinned);
        items.push(Scope::Recent);
        if self.checkout.is_some() {
            items.push(Scope::Checkout);
        }
        let rows = items
            .iter()
            .enumerate()
            .map(|(i, scope)| {
                let (text, tone) = match scope {
                    Scope::Host(host) => {
                        let tone = match self.accounts.get(host) {
                            Some(Account::Failed(_)) => Tone::Bad,
                            Some(Account::Checking) => Tone::Muted,
                            _ => Tone::Normal,
                        };
                        (
                            format!("{} / {}", host.provider.name(), self.account_text(host)),
                            tone,
                        )
                    }
                    other => (other.label(), Tone::Normal),
                };
                let mut cell = Cell::flex(text);
                cell.tone = tone;
                Row::new(
                    format!("ctx:{i}:{}", scope.label()),
                    scope.label(),
                    vec![cell],
                )
                .data(RowData::Context(i))
            })
            .collect();
        let selected = self.context.selected().map(|r| r.key.clone());
        self.context.replace(Page { rows, more: false });
        if let Some(key) = selected {
            self.context.select_key(&key);
        }
        self.context_items = items;
    }

    fn set_scope(&mut self, scope: Scope) {
        if let Some(i) = self.context_items.iter().position(|s| *s == scope) {
            self.context.set_cursor(i);
        }
        self.scope = scope;
        self.repos = ListState::default();
        self.refresh_repos(false);
    }

    // ---- repositories -----------------------------------------------------------

    fn local_path_of(&self, repo: &RepoRef) -> Option<String> {
        work::local_path_of(&self.store, self.checkout.as_ref(), repo)
    }

    fn local_rows(&self) -> Vec<Row> {
        let repo_rows = |repos: &[RepoRef]| -> Vec<Row> {
            repos
                .iter()
                .map(|r| repositories::local_row(r, None, self.local_path_of(r).as_deref()))
                .collect()
        };
        match &self.scope {
            Scope::Pinned => repo_rows(&self.store.pinned),
            Scope::Recent => repo_rows(&self.store.recent),
            Scope::Checkout => {
                let Some(checkout) = &self.checkout else {
                    return Vec::new();
                };
                let root = checkout.root.display().to_string();
                checkout
                    .identities()
                    .iter()
                    .map(|remote| match self.provider_for(&remote.host) {
                        Some(provider) => {
                            let repo = RepoRef::new(provider, remote.host.clone(), &remote.path);
                            repositories::local_row(&repo, Some(&remote.name), Some(&root))
                        }
                        None => Row::new(
                            format!("unknown:{}:{}", remote.host, remote.path),
                            format!("{} {}/{}", remote.name, remote.host, remote.path),
                            vec![
                                Cell::fixed(" ", 1, Tone::Normal),
                                Cell::fixed("??", 2, Tone::Warn),
                                Cell::middle(format!(
                                    "{}: {}/{}",
                                    remote.name, remote.host, remote.path
                                )),
                                Cell::fixed("UNKNOWN HOST", 13, Tone::Warn),
                            ],
                        )
                        .data(RowData::UnknownHost(remote.host.clone())),
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    fn refresh_repos(&mut self, append: bool) {
        let hosts: Vec<HostRef> = match &self.scope {
            Scope::AllHosts => self
                .hosts
                .iter()
                .filter(|h| h.cli_installed)
                .map(|h| h.host.clone())
                .collect(),
            Scope::Host(host) => vec![host.clone()],
            _ => {
                let rows = self.local_rows();
                let name = self.repo_filters.get("name");
                let rows = rows
                    .into_iter()
                    .filter(|r| name.is_empty() || tuikit::smart_contains(&r.haystack(), &name))
                    .collect();
                self.repos.replace(Page { rows, more: false });
                return;
            }
        };
        if !append {
            self.sources = hosts
                .into_iter()
                .map(|host| Source {
                    host,
                    page: 1,
                    more: false,
                })
                .collect();
        }
        let token = self.jobs.token();
        self.repo_load = RepoLoad {
            token,
            append,
            ..RepoLoad::default()
        };
        for index in 0..self.sources.len() {
            let source = &mut self.sources[index];
            if append {
                if !source.more {
                    continue;
                }
                source.page += 1;
            }
            let host = source.host.clone();
            let page = source.page;
            let filters = self.repo_filters.clone();
            self.repo_load.pending += 1;
            self.jobs
                .spawn(token, Kind::Repos { source: index }, move || {
                    Output::Repos(repositories::load_page(&host, &filters, page))
                });
        }
        if self.repo_load.pending == 0 {
            let rows = vec![Row::message(
                "no-hosts",
                "No host with an installed gh or glab",
                Tone::Warn,
            )];
            self.repos.replace(Page { rows, more: false });
            return;
        }
        if append {
            self.repos.more = More::Loading;
        } else {
            self.repos.load = if self.repos.rows.is_empty() {
                Load::Loading
            } else {
                Load::Refreshing
            };
        }
    }

    fn repos_done(
        &mut self,
        token: u64,
        source: usize,
        result: Result<(Vec<repositories::Listed>, bool), CliError>,
    ) {
        if token != self.repo_load.token {
            return;
        }
        let Some(src) = self.sources.get_mut(source) else {
            return;
        };
        let host = src.host.clone();
        match result {
            Ok((listed, more)) => {
                src.more = more;
                let rows: Vec<Row> = listed
                    .iter()
                    .map(|l| repositories::row(l, None, self.local_path_of(&l.repo).as_deref()))
                    .collect();
                self.repo_load.rows.extend(rows);
            }
            Err(error) => {
                src.more = false;
                self.repo_load.failures.push(Row::message(
                    format!("failed:{}", host.host),
                    format!(
                        "{} / {}: {}",
                        host.provider.name(),
                        host.host,
                        error.title()
                    ),
                    Tone::Bad,
                ));
                self.repo_load.first_error.get_or_insert(error);
            }
        }
        self.repo_load.pending -= 1;
        if self.repo_load.pending > 0 {
            return;
        }
        let more = self.sources.iter().any(|s| s.more);
        let mut rows = std::mem::take(&mut self.repo_load.failures);
        rows.extend(std::mem::take(&mut self.repo_load.rows));
        let only_failures = rows.iter().all(|r| !r.is_object());
        if self.repo_load.append {
            self.repos.append(Page { rows, more });
        } else if only_failures && self.sources.len() == 1 {
            let error = self
                .repo_load
                .first_error
                .take()
                .unwrap_or(CliError::Other("no data".into()));
            self.repos.load = Load::Failed(error);
            self.repos.more = More::End;
        } else {
            self.repos.replace(Page { rows, more });
        }
    }

    // ---- active repository and views ---------------------------------------------

    pub fn activate(&mut self, repo: RepoRef) {
        self.store.touch_recent(&repo);
        if self.scope == Scope::Checkout
            && let Some(checkout) = &self.checkout
            && let Some(remote) = checkout
                .remotes
                .iter()
                .find(|r| r.host == repo.host && r.path == repo.path)
        {
            self.store
                .checkout_remote
                .insert(checkout.root.display().to_string(), remote.url.clone());
        }
        self.save_store();
        if self.active.as_ref().is_some_and(|w| w.repo == repo) {
            self.set_focus(Panel::Work);
            return;
        }
        let local_path = self.local_path_of(&repo);
        let branch = local_path
            .as_ref()
            .and(self.checkout.as_ref())
            .and_then(|c| c.branch.clone());
        self.active = Some(Workspace {
            repo,
            view: WorkView::Requests,
            views: HashMap::new(),
            branch,
            local_path,
        });
        self.detail.reset();
        self.set_focus(Panel::Work);
        self.load_view(false);
    }

    pub fn switch_view(&mut self, view: WorkView) {
        let Some(ws) = &mut self.active else {
            self.say(
                "No active repository: choose one in [2] with Enter",
                Tone::Warn,
            );
            self.set_focus(Panel::Repos);
            return;
        };
        ws.view = view;
        self.detail.stack.clear();
        self.detail.preview = Default::default();
        self.set_focus(Panel::Work);
        let loaded = self
            .active
            .as_ref()
            .and_then(Workspace::current)
            .is_some_and(|v| v.list.load != Load::Idle);
        if loaded {
            self.schedule_preview();
        } else {
            self.load_view(false);
        }
    }

    fn overview_rows(&self, ws: &Workspace) -> Vec<Row> {
        work::overview_rows(&ws.repo, ws.local_path.as_deref())
    }

    pub fn load_view(&mut self, append: bool) {
        let Some(ws) = &self.active else { return };
        let repo = ws.repo.clone();
        let view = ws.view;
        let overview = (view == WorkView::Overview).then(|| self.overview_rows(ws));
        let me = self.me(&repo.host_ref());
        let token = self.jobs.token();
        let ws = self.active.as_mut().expect("checked above");
        let state = ws.views.entry(view).or_insert_with(|| ViewState {
            list: ListState {
                markable: view == WorkView::Issues,
                ..ListState::default()
            },
            filters: work::view_filters(repo.provider, view),
            token: 0,
        });
        if let Some(rows) = overview {
            state.list.replace(Page { rows, more: false });
            self.schedule_preview();
            return;
        }
        state.token = token;
        let page = if append { state.list.pages + 1 } else { 1 };
        if append {
            state.list.more = More::Loading;
        } else {
            state.list.load = if state.list.rows.is_empty() {
                Load::Loading
            } else {
                Load::Refreshing
            };
        }
        let filters = state.filters.clone();
        self.jobs
            .spawn(token, Kind::Work { view, append }, move || {
                let me = me.as_deref();
                Output::Page(work::load_page(view, &repo, &filters, page, me))
            });
    }

    fn work_done(
        &mut self,
        token: u64,
        view: WorkView,
        append: bool,
        result: Result<Page, CliError>,
    ) {
        let Some(ws) = &mut self.active else { return };
        let Some(state) = ws.views.get_mut(&view) else {
            return;
        };
        if state.token != token {
            return;
        }
        let summary = state.filters.summary();
        let mut gone_text = None;
        match result {
            Ok(page) if append => state.list.append(page),
            Ok(page) => {
                if let Some(gone) = state.list.replace(page) {
                    let why = if summary.is_empty() {
                        "the current list".to_owned()
                    } else {
                        summary
                    };
                    gone_text = Some(format!("{gone} no longer matches {why}"));
                }
            }
            Err(error) if append => state.list.more = More::Failed(error),
            Err(error) => state.list.load = Load::Failed(error),
        }
        let current = ws.view == view;
        if let Some(text) = gone_text {
            self.say(text, Tone::Muted);
        }
        if current {
            self.schedule_preview();
        }
    }

    pub fn current_list(&self) -> Option<&ListState> {
        self.active
            .as_ref()
            .and_then(Workspace::current)
            .map(|v| &v.list)
    }

    fn current_list_mut(&mut self) -> Option<&mut ListState> {
        self.active
            .as_mut()
            .and_then(Workspace::current_mut)
            .map(|v| &mut v.list)
    }

    // ---- preview and opened details --------------------------------------------

    pub fn schedule_preview(&mut self) {
        let key = self
            .current_list()
            .and_then(|l| l.selected())
            .map(|r| r.key.clone());
        if key.is_some()
            && key == self.detail.preview.key
            && (self.detail.preview.frame.is_some() || self.detail.preview.loading)
        {
            return;
        }
        self.detail.preview.key = key;
        self.detail.preview.due = Some(Instant::now() + PREVIEW_DELAY);
    }

    fn run_preview(&mut self) {
        self.detail.preview.due = None;
        self.detail.preview.loading = false;
        self.detail.preview.error = None;
        let Some(row) = self.current_list().and_then(|l| l.selected()).cloned() else {
            self.detail.preview.frame = None;
            self.detail.preview.key = None;
            return;
        };
        self.detail.preview.key = Some(row.key.clone());
        let frame = match &row.open {
            Open::Load(loader) => {
                if let Some(cached) = self.detail.cache.get(&row.key) {
                    Some(Frame::new(cached.clone(), Some(loader.clone())))
                } else {
                    let token = self.jobs.token();
                    self.detail.preview.token = token;
                    self.detail.preview.loading = true;
                    let loader = loader.clone();
                    self.jobs.spawn(
                        token,
                        Kind::Preview {
                            key: row.key.clone(),
                        },
                        move || Output::Detail(loader()),
                    );
                    None
                }
            }
            Open::Child(detail) => Some(Frame::new((**detail).clone(), None)),
            Open::View(view) => Some(Frame::new(
                Detail::text(
                    row.key.clone(),
                    row.label.clone(),
                    vec![
                        TextLine::tone(row.label.clone(), Tone::Heading),
                        TextLine::blank(),
                        TextLine::new(format!("Enter switches [3] to {}.", view.name())),
                    ],
                ),
                None,
            )),
            _ => Some(Frame::new(
                Detail::text(
                    row.key.clone(),
                    row.label.clone(),
                    vec![TextLine::new(row.haystack())],
                ),
                None,
            )),
        };
        self.detail.preview.frame = frame;
    }

    fn push_frame(&mut self, detail: Detail, source: Option<Loader>) {
        self.detail.stack.push(Frame::new(detail, source));
        self.set_focus(Panel::Detail);
    }

    /// Enter on a row of `[3]` or of a list detail.
    pub fn open_row(&mut self, row: Row, section: Option<&'static str>) {
        match row.open.clone() {
            Open::Load(loader) => self.open_loader(row.key, row.label, loader, section),
            Open::Child(detail) => {
                self.push_frame(*detail, None);
                if let Some(section) = section {
                    self.open_section(section);
                }
            }
            Open::View(view) => self.switch_view(view),
            Open::Web(url) => self.open_web(&url, &row.label),
            Open::Jump(jump) => self.jump(jump),
            Open::Nothing => {}
        }
    }

    fn open_loader(
        &mut self,
        key: String,
        label: String,
        loader: Loader,
        section: Option<&'static str>,
    ) {
        if let Some(cached) = self.detail.cache.get(&key).cloned() {
            self.push_frame(cached, Some(loader));
            if let Some(section) = section {
                self.open_section(section);
            }
            return;
        }
        let token = self.jobs.token();
        self.detail.opening = Some((token, label.clone(), loader.clone()));
        self.say(format!("Opening {label}…"), Tone::Muted);
        let source = loader.clone();
        self.jobs
            .spawn(token, Kind::Open { key, section }, move || {
                Output::Detail(source())
            });
    }

    fn jump(&mut self, jump: Jump) {
        let Some(ws) = &self.active else { return };
        let repo = ws.repo.clone();
        match jump {
            Jump::Run(id) => {
                let label = match repo.provider {
                    Provider::GitHub => format!("run {id}"),
                    Provider::GitLab => format!("pipeline #{id}"),
                };
                let key = match repo.provider {
                    Provider::GitHub => format!("run:{id}"),
                    Provider::GitLab => format!("pipeline:{id}"),
                };
                self.open_loader(key, label, cicd::run_detail(&repo, &id), None);
            }
            Jump::Request(n) => {
                self.open_loader(
                    requests::key(n),
                    repo.provider.request_label(n),
                    requests::detail(&repo, n),
                    None,
                );
            }
        }
    }

    /// Sections of the current object: the nearest opened level that has them,
    /// else the preview.
    pub fn sections(&self) -> Vec<&'static str> {
        // Sections belong to the object of [3]/[4], never to [1]/[2] targets.
        if !matches!(self.focus, Panel::Work | Panel::Detail) {
            return Vec::new();
        }
        self.detail
            .stack
            .iter()
            .rev()
            .chain(self.detail.preview.frame.iter())
            .find(|f| !f.detail.sections.is_empty())
            .map(|f| f.detail.sections.iter().map(|s| s.name).collect())
            .unwrap_or_default()
    }

    pub fn open_section(&mut self, name: &'static str) {
        if self.detail.stack.is_empty() {
            match self.detail.preview.frame.take() {
                Some(frame) => {
                    self.detail.stack.push(frame);
                    self.detail.preview.key = None;
                }
                None => {
                    // The object is not loaded yet: open it, then the section.
                    if let Some(row) = self.current_list().and_then(|l| l.selected()).cloned() {
                        self.open_row(row, Some(name));
                    }
                    return;
                }
            }
        }
        let Some(section) = self
            .detail
            .stack
            .iter()
            .rev()
            .find_map(|f| f.detail.sections.iter().find(|s| s.name == name))
            .cloned()
        else {
            self.say(
                format!("{name} is not available for this object"),
                Tone::Warn,
            );
            return;
        };
        let key = self
            .detail
            .top()
            .map(|f| format!("{}:{name}", f.detail.key))
            .unwrap_or_default();
        match section.open {
            Open::Child(detail) => self.push_frame(*detail, None),
            Open::Load(loader) => self.open_loader(key, name.to_owned(), loader, None),
            _ => {}
        }
        self.set_focus(Panel::Detail);
    }

    /// Esc/Ctrl+o in an opened detail: one level back, restoring focus.
    pub fn back(&mut self) {
        if self.detail.stack.pop().is_some() && self.detail.stack.is_empty() {
            self.set_focus(Panel::Work);
            self.schedule_preview();
        }
    }

    pub fn reload_detail(&mut self) {
        let Some(frame) = self.detail.shown() else {
            return;
        };
        let Some(source) = frame.source.clone().or_else(|| frame.detail.live.clone()) else {
            self.say(
                "This detail is part of its parent; refresh the parent",
                Tone::Muted,
            );
            return;
        };
        let key = frame.detail.key.clone();
        let token = self.jobs.token();
        self.detail.reload_token = token;
        if let Some(frame) = self.detail.shown_mut() {
            frame.last_reload = Instant::now();
        }
        self.jobs.spawn(
            token,
            Kind::Reload { key },
            move || Output::Detail(source()),
        );
    }

    fn reload_done(&mut self, token: u64, key: String, result: Result<Detail, CliError>) {
        if token != self.detail.reload_token {
            return;
        }
        let Some(frame) = self.detail.shown_mut() else {
            return;
        };
        if frame.detail.key != key {
            return;
        }
        match result {
            Ok(mut detail) => {
                let digest = |d: &Detail| {
                    d.copies
                        .iter()
                        .find(|(n, _)| *n == "digest reference")
                        .map(|(_, v)| v.clone())
                };
                if let (Some(old), Some(new)) = (digest(&frame.detail), digest(&detail))
                    && old != new
                {
                    detail.notice = Some(format!("Tag moved: {old} → {new}"));
                }
                frame.replace(detail);
            }
            Err(error) => self.say(format!("Refresh failed: {error}"), Tone::Bad),
        }
    }

    // ---- web, clipboard, activity --------------------------------------------------

    fn record(&mut self, action: &str, target: &str, state: &'static str, output: String) {
        let now = time::now();
        self.activity.insert(
            0,
            ActivityEntry {
                id: 0,
                handle: None,
                write: false,
                action: action.into(),
                target: target.into(),
                started: now,
                finished: Some(now),
                state,
                output,
            },
        );
        self.activity.truncate(200);
    }

    pub fn open_web(&mut self, url: &str, label: &str) {
        match system::open_web(url) {
            Ok(()) => {
                self.record("Open web", label, "SUCCEEDED", url.into());
                self.say(format!("Opened {url}"), Tone::Good);
            }
            Err(reason) => {
                self.record("Open web", label, "FAILED", format!("{reason}\n{url}"));
                self.copy_text("URL", url, label);
                self.say(format!("{reason}. URL: {url}"), Tone::Warn);
            }
        }
    }

    pub fn copy_text(&mut self, what: &str, text: &str, label: &str) {
        let (how, escape) = system::copy(text);
        if let Some(escape) = escape {
            self.terminal_out.push(escape);
        }
        let via = match how {
            system::Copied::Tool(tool) => tool.to_owned(),
            system::Copied::Terminal => {
                "terminal OSC 52 — if it did not arrive, copy the text shown".to_owned()
            }
        };
        self.record(
            &format!("Copy {what}"),
            label,
            "SUCCEEDED",
            format!("{text}\nvia {via}"),
        );
        self.say(format!("Copied {what}: {text} ({via})"), Tone::Good);
    }

    // ---- focus and ticking -----------------------------------------------------------

    pub fn set_focus(&mut self, panel: Panel) {
        if self.focus != panel {
            self.nav = tuikit::NavKeys::default();
        }
        self.focus = panel;
    }

    /// Called every loop iteration: background results, preview and live refresh.
    pub fn tick(&mut self) {
        self.message.take_if(|m| m.expired(Instant::now()));
        while let Some(done) = self.jobs.try_recv() {
            self.finish(done);
        }
        if self
            .detail
            .preview
            .due
            .is_some_and(|due| Instant::now() >= due)
        {
            self.run_preview();
        }
        let live = self.detail.shown().and_then(|f| {
            (f.detail.live.is_some() && f.last_reload.elapsed() >= LIVE_INTERVAL)
                .then(|| f.detail.key.clone())
        });
        if live.is_some() {
            self.reload_detail();
        }
    }

    fn finish(&mut self, done: Done) {
        let Done {
            token,
            kind,
            output,
        } = done;
        match (kind, output) {
            (Kind::Account(host), Output::Account(result)) => {
                let account = match result {
                    Ok(login) => Account::Ready(login),
                    Err(error) => Account::Failed(error),
                };
                self.accounts.insert(host, account);
                self.rebuild_context();
            }
            (Kind::Repos { source }, Output::Repos(result)) => {
                self.repos_done(token, source, result)
            }
            (Kind::Work { view, append }, Output::Page(result)) => {
                self.work_done(token, view, append, result)
            }
            (Kind::Preview { key }, Output::Detail(result)) => {
                if token != self.detail.preview.token
                    || self.detail.preview.key.as_ref() != Some(&key)
                {
                    return;
                }
                self.detail.preview.loading = false;
                match result {
                    Ok(detail) => {
                        self.detail.remember(&key, &detail);
                        let source = self
                            .current_list()
                            .and_then(|l| l.selected())
                            .and_then(|r| match &r.open {
                                Open::Load(loader) => Some(loader.clone()),
                                _ => None,
                            });
                        self.detail.preview.frame = Some(Frame::new(detail, source));
                    }
                    Err(error) => self.detail.preview.error = Some(error),
                }
            }
            (Kind::Open { key, section }, Output::Detail(result)) => {
                if self.detail.opening.as_ref().map(|(t, _, _)| *t) != Some(token) {
                    return;
                }
                let (_, label, loader) = self.detail.opening.take().expect("checked above");
                match result {
                    Ok(detail) => {
                        self.detail.remember(&key, &detail);
                        self.push_frame(detail, Some(loader));
                        self.message = None;
                        if let Some(section) = section {
                            self.open_section(section);
                        }
                    }
                    Err(error) => self.say(format!("Could not open {label}: {error}"), Tone::Bad),
                }
            }
            (Kind::Reload { key }, Output::Detail(result)) => self.reload_done(token, key, result),
            (Kind::Prepare { name }, Output::Spec(result)) => self.prepared(token, name, result),
            (Kind::Review, Output::Review(result)) => self.reviewed(token, result),
            (Kind::Op { id }, Output::Op(result)) => self.op_done(id, result),
            _ => {}
        }
    }

    pub fn busy(&self) -> usize {
        self.jobs.running()
    }

    /// Runs after a program that had the terminal exited.
    pub fn after_handoff(
        &mut self,
        handoff: Handoff,
        status: Result<std::process::ExitStatus, String>,
    ) {
        match handoff.kind {
            HandoffKind::Login(host) => {
                match status {
                    Ok(s) if s.success() => self.say(
                        format!("Login finished for {}; checking account", host.host),
                        Tone::Good,
                    ),
                    Ok(s) => self.say(
                        format!("Login exited with {s}; nothing changed in gtui"),
                        Tone::Warn,
                    ),
                    Err(e) => self.say(format!("Could not start login: {e}"), Tone::Bad),
                }
                let token = self.jobs.token();
                self.accounts.insert(host.clone(), Account::Checking);
                self.rebuild_context();
                self.jobs
                    .spawn(token, Kind::Account(host.clone()), move || {
                        Output::Account(context::account(&host))
                    });
            }
            HandoffKind::Command(label) => match status {
                Ok(s) if s.success() => self.say(format!("{label} finished"), Tone::Good),
                Ok(s) => self.say(format!("{label} exited with {s}"), Tone::Warn),
                Err(e) => self.say(
                    format!("Could not start {}: {e}", handoff.program),
                    Tone::Bad,
                ),
            },
            HandoffKind::Editor { path, field } => self.editor_done(&path, field, status),
        }
    }
}
