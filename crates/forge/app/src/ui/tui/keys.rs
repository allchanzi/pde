//! Key routing in the order of the specification: dialog/help → text input →
//! pending prefix → focused widget → application. Typed text never triggers
//! an action in the background.
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use tuikit::{Nav, NavStep, ScrollPopup};

use super::commands::{self, Command, DEFS};
use super::detail::Frame;
use super::filter_form::{FilterForm, FormOutcome};
use super::overlay::{ActivityView, FilterTarget, Overlay, Palette, PaletteEntry};
use super::{App, Layout, Panel, Scope};
use crate::ui::tui::input::Edit;
use crate::ui::tui::list::{ListState, Load, More};
use crate::ui::tui::search::Search;
use forge_core::features::context;
use forge_core::shared::doc::{RowData, TextLine, Tone, WorkView};
use forge_core::shared::form::{Field, Filters};

/// The list or text that `/`, `n/N` and Esc act on.
enum Target<'a> {
    List(&'a mut ListState),
    Text(&'a mut Frame),
}

impl App {
    pub fn key(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        self.message = None;
        if self.layout == Layout::TooSmall {
            // Hidden actions are inactive; q only asks to leave. With a running
            // write the dialog needs a larger terminal.
            if key.code == KeyCode::Char('q') && self.running_writes().is_empty() {
                self.quit = true;
            }
            return;
        }
        if !self.overlays.is_empty() {
            self.overlay_key(key);
        } else if self.which_key.is_open() {
            self.leader_key(key);
        } else if self.search_editing() {
            self.search_key(key);
        } else {
            self.normal_key(key);
        }
    }

    // ---- NORMAL ------------------------------------------------------------------

    fn normal_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl {
            match key.code {
                KeyCode::Char('c') => return self.cancel_loading(),
                KeyCode::Char('o') => {
                    if self.focus == Panel::Detail && !self.detail.stack.is_empty() {
                        self.back();
                    }
                    return;
                }
                KeyCode::Char(c @ ('h' | 'j' | 'k' | 'l')) => return self.focus_geometry(c),
                _ => {}
            }
        }
        if self.focus == Panel::Detail && self.detail_key(key) {
            return;
        }
        let was_pending = self.nav.is_pending();
        match self.nav.press(key) {
            NavStep::Move(nav) => return self.navigate(nav),
            NavStep::Pending => return,
            // An action key only cancels the pending `g`; it must be pressed again.
            NavStep::Other if was_pending => return,
            NavStep::Other => {}
        }
        if ctrl {
            return;
        }
        match key.code {
            KeyCode::Tab => self.set_focus(Panel::ALL[(self.focus as usize + 1) % 4]),
            KeyCode::BackTab => self.set_focus(Panel::ALL[(self.focus as usize + 3) % 4]),
            KeyCode::Char(c @ '1'..='4') => {
                if let Some(panel) = Panel::from_number(c as usize - '0' as usize) {
                    self.set_focus(panel);
                }
            }
            KeyCode::Char('h') | KeyCode::Left => {
                if self.focus as usize > 0 {
                    self.set_focus(Panel::ALL[self.focus as usize - 1]);
                }
            }
            KeyCode::Char('l') | KeyCode::Right => {
                if (self.focus as usize) < 3 {
                    self.set_focus(Panel::ALL[self.focus as usize + 1]);
                }
            }
            KeyCode::Enter => self.enter(),
            KeyCode::Esc => self.escape(),
            KeyCode::Char(' ') => self.which_key.open(),
            KeyCode::Char('/') => self.start_search(),
            KeyCode::Char('n') => self.next_match(false),
            KeyCode::Char('N') => self.next_match(true),
            KeyCode::Char('q') => self.close_or_quit(),
            KeyCode::Char(c) => {
                if let Some(command) = commands::for_key(c) {
                    if command == Command::MarkIssue && key.kind == KeyEventKind::Repeat {
                        return;
                    }
                    self.run_checked(command);
                }
            }
            _ => {}
        }
    }

    /// Keys whose meaning is local to the detail widget (documented in help).
    fn detail_key(&mut self, key: KeyEvent) -> bool {
        if self.nav.is_pending() {
            return false;
        }
        let Some(frame) = self.detail.shown_mut() else {
            return false;
        };
        if frame.is_list() {
            return false;
        }
        match key.code {
            // In logs G turns follow back on.
            KeyCode::Char('G') if frame.detail.log => {
                frame.follow = true;
                frame.new_lines = 0;
                frame.scroll = frame.max_scroll.get();
                true
            }
            // Diffs and logs keep their lines and scroll horizontally.
            KeyCode::Left if !frame.wraps() => {
                frame.hscroll = frame.hscroll.saturating_sub(8);
                true
            }
            KeyCode::Right if !frame.wraps() => {
                frame.hscroll += 8;
                true
            }
            _ => false,
        }
    }

    fn focus_geometry(&mut self, direction: char) {
        if self.layout != Layout::Wide {
            return;
        }
        let next = match (self.focus, direction) {
            (Panel::Context, 'j') => Panel::Repos,
            (Panel::Repos, 'k') => Panel::Context,
            (Panel::Work, 'j') => Panel::Detail,
            (Panel::Detail, 'k') => Panel::Work,
            (Panel::Context, 'l') => Panel::Work,
            (Panel::Repos, 'l') => Panel::Detail,
            (Panel::Work, 'h') => Panel::Context,
            (Panel::Detail, 'h') => Panel::Repos,
            (same, _) => same,
        };
        self.set_focus(next);
    }

    fn page(&self) -> usize {
        self.page_rows[self.focus as usize].max(1)
    }

    fn navigate(&mut self, nav: Nav) {
        let page = self.page();
        let mut cleared = false;
        match self.target() {
            Some(Target::List(list)) => {
                if list.search.zero_lock() {
                    list.search.clear();
                    cleared = true;
                }
                list.nav(nav, page);
            }
            Some(Target::Text(frame)) => {
                let delta: isize = match nav {
                    Nav::Up => -1,
                    Nav::Down => 1,
                    Nav::HalfPageUp => -((page / 2).max(1) as isize),
                    Nav::HalfPageDown => (page / 2).max(1) as isize,
                    Nav::PageUp => -(page as isize),
                    Nav::PageDown => page as isize,
                    Nav::Top => -(frame.scroll as isize),
                    Nav::Bottom => frame.max_scroll.get() as isize,
                };
                frame.scroll_by(delta);
                if matches!(nav, Nav::Top) {
                    frame.follow = false;
                }
            }
            None => {}
        }
        if cleared {
            self.say("Search cleared: it had no matches", Tone::Muted);
        }
        if self.focus == Panel::Work {
            self.schedule_preview();
        }
    }

    fn target(&mut self) -> Option<Target<'_>> {
        match self.focus {
            Panel::Context => Some(Target::List(&mut self.context)),
            Panel::Repos => Some(Target::List(&mut self.repos)),
            Panel::Work => self.current_list_mut().map(Target::List),
            Panel::Detail => {
                let frame = self.detail.shown_mut()?;
                if frame.is_list() {
                    Some(Target::List(&mut frame.list))
                } else {
                    Some(Target::Text(frame))
                }
            }
        }
    }

    fn focused_search(&self) -> Option<&Search> {
        match self.focus {
            Panel::Context => Some(&self.context.search),
            Panel::Repos => Some(&self.repos.search),
            Panel::Work => self.current_list().map(|l| &l.search),
            Panel::Detail => self.detail.shown().map(Frame::search),
        }
    }

    fn search_editing(&self) -> bool {
        self.focused_search().is_some_and(Search::is_editing)
    }

    fn enter(&mut self) {
        if self.focused_search().is_some_and(Search::zero_lock) {
            self.say(
                "0 matches: Enter does nothing · Esc clears the search",
                Tone::Warn,
            );
            return;
        }
        match self.focus {
            Panel::Context => {
                let Some(RowData::Context(i)) = self.context.selected().map(|r| r.data.clone())
                else {
                    return;
                };
                if let Some(scope) = self.context_items.get(i).cloned() {
                    self.set_scope(scope);
                    self.set_focus(Panel::Repos);
                }
            }
            Panel::Repos => {
                if self.repos.on_footer() {
                    if self.repos.more != More::Loading {
                        self.refresh_repos(true);
                    }
                    return;
                }
                match self.repos.selected().map(|r| r.data.clone()) {
                    Some(RowData::Repo(repo)) => self.activate(repo),
                    Some(RowData::UnknownHost(host)) => self.say(
                        format!("{host} has no known provider: Space Space → Assign host to GitHub / GitLab"),
                        Tone::Warn,
                    ),
                    _ => {}
                }
            }
            Panel::Work => {
                let Some(list) = self.current_list() else {
                    self.say(
                        "No active repository: choose one in [2] with Enter",
                        Tone::Warn,
                    );
                    return;
                };
                if list.on_footer() {
                    if list.more != More::Loading {
                        self.load_view(true);
                    }
                    return;
                }
                if let Some(row) = list.selected().cloned() {
                    self.open_row(row, None);
                }
            }
            Panel::Detail => {
                if self.detail.stack.is_empty() {
                    // Promote the passive preview to an opened detail.
                    let Some(frame) = self.detail.preview.frame.take() else {
                        return;
                    };
                    self.detail.preview.key = None;
                    self.detail.stack.push(frame);
                    return;
                }
                let row = self
                    .detail
                    .top()
                    .filter(|f| f.is_list())
                    .and_then(|f| f.list.selected().cloned());
                if let Some(row) = row {
                    self.open_row(row, None);
                }
            }
        }
    }

    fn escape(&mut self) {
        let mut cleared = false;
        match self.target() {
            Some(Target::List(list)) if list.search.active() => {
                list.search.clear();
                cleared = true;
            }
            Some(Target::Text(frame)) if frame.search.active() => {
                frame.search.clear();
                cleared = true;
            }
            _ => {}
        }
        if cleared {
            return;
        }
        if self.focus == Panel::Detail && !self.detail.stack.is_empty() {
            self.back();
        }
    }

    fn close_or_quit(&mut self) {
        if !self.detail.stack.is_empty() && self.focus == Panel::Detail {
            self.detail.stack.clear();
            self.set_focus(Panel::Work);
            self.schedule_preview();
        } else {
            self.request_quit();
        }
    }

    fn cancel_loading(&mut self) {
        let mut cancelled = false;
        if self.detail.opening.take().is_some() {
            cancelled = true;
        }
        match self.focus {
            Panel::Repos
                if matches!(self.repos.load, Load::Loading | Load::Refreshing)
                    || self.repos.more == More::Loading =>
            {
                self.repo_load.token = 0;
                self.repos.load = if self.repos.rows.is_empty() {
                    Load::Idle
                } else {
                    Load::Ready
                };
                if self.repos.more == More::Loading {
                    self.repos.more = More::Available;
                }
                cancelled = true;
            }
            Panel::Work => {
                if let Some(state) = self.active.as_mut().and_then(|w| w.views.get_mut(&w.view))
                    && (matches!(state.list.load, Load::Loading | Load::Refreshing)
                        || state.list.more == More::Loading)
                {
                    state.token = 0;
                    state.list.load = if state.list.rows.is_empty() {
                        Load::Idle
                    } else {
                        Load::Ready
                    };
                    if state.list.more == More::Loading {
                        state.list.more = More::Available;
                    }
                    cancelled = true;
                }
            }
            Panel::Detail => {
                if self.detail.preview.loading {
                    self.detail.preview.loading = false;
                    self.detail.preview.token = 0;
                    cancelled = true;
                }
                self.detail.reload_token = 0;
            }
            _ => {}
        }
        if cancelled {
            self.say(
                "Cancelled loading (reads only; nothing remote was changed)",
                Tone::Muted,
            );
        }
    }

    // ---- search --------------------------------------------------------------------

    fn start_search(&mut self) {
        match self.target() {
            Some(Target::List(list)) => {
                let (cursor, offset) = (list.cursor, list.offset);
                list.search.start(cursor, offset);
            }
            Some(Target::Text(frame)) => {
                let (top, scroll) = (frame.top_line.get(), frame.scroll);
                frame.search.start(top, scroll);
                frame.follow = false;
            }
            None => self.say("Nothing to search here", Tone::Muted),
        }
    }

    fn search_key(&mut self, key: KeyEvent) {
        let ctrl_c =
            key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
        match self.target() {
            Some(Target::List(list)) => {
                let hay = list.haystack();
                match key.code {
                    KeyCode::Esc => cancel_list(list),
                    _ if ctrl_c => cancel_list(list),
                    KeyCode::Enter => list.search.confirm(&hay),
                    _ => {
                        let changed = list
                            .search
                            .input_mut()
                            .is_some_and(|i| i.key(key) == Edit::Changed);
                        if changed && let Some(i) = list.search.preview(&hay) {
                            list.set_cursor(i);
                        }
                    }
                }
            }
            Some(Target::Text(frame)) => {
                let hay: Vec<String> = frame.lines().iter().map(TextLine::text).collect();
                match key.code {
                    KeyCode::Esc => cancel_text(frame),
                    _ if ctrl_c => cancel_text(frame),
                    KeyCode::Enter => frame.search.confirm(&hay),
                    _ => {
                        let changed = frame
                            .search
                            .input_mut()
                            .is_some_and(|i| i.key(key) == Edit::Changed);
                        if changed && let Some(i) = frame.search.preview(&hay) {
                            frame.jump_line = Some(i);
                        }
                    }
                }
            }
            None => {}
        }
        if self.focus == Panel::Work {
            self.schedule_preview();
        }
    }

    fn next_match(&mut self, backwards: bool) {
        let mut wrapped = false;
        let mut none = false;
        match self.target() {
            Some(Target::List(list)) => {
                let hay = list.haystack();
                match list.search.next(&hay, list.cursor, backwards) {
                    Some((i, w)) => {
                        list.set_cursor(i);
                        wrapped = w;
                    }
                    None => none = list.search.active(),
                }
            }
            Some(Target::Text(frame)) => {
                let hay: Vec<String> = frame.lines().iter().map(TextLine::text).collect();
                let from = frame.jump_line.unwrap_or(frame.top_line.get());
                match frame.search.next(&hay, from, backwards) {
                    Some((i, w)) => {
                        frame.jump_line = Some(i);
                        frame.follow = false;
                        wrapped = w;
                    }
                    None => none = frame.search.active(),
                }
            }
            None => {}
        }
        if wrapped {
            self.say("Wrapped", Tone::Muted);
        } else if none {
            self.say("0 matches in loaded items", Tone::Warn);
        }
        if self.focus == Panel::Work {
            self.schedule_preview();
        }
    }

    // ---- Space leader --------------------------------------------------------------

    fn leader_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.which_key.cancel(),
            KeyCode::Backspace => {
                self.which_key.back();
            }
            KeyCode::Char(c) => match self.which_key.press(c) {
                whichkey::Outcome::Action(command) => self.run_checked(command),
                whichkey::Outcome::Unknown => self.say("Unknown key", Tone::Warn),
                _ => {}
            },
            _ => {
                self.which_key.cancel();
                self.say("Unknown key", Tone::Warn);
            }
        }
    }

    // ---- commands ------------------------------------------------------------------

    pub fn run_checked(&mut self, command: Command) {
        match self.availability(&command) {
            Ok(()) => self.run(command),
            Err(reason) => self.say(reason, Tone::Warn),
        }
    }

    fn selected_repo(&self) -> Option<forge_core::shared::identity::RepoRef> {
        match (self.focus, self.repos.selected().map(|r| &r.data)) {
            (Panel::Repos, Some(RowData::Repo(repo))) => Some(repo.clone()),
            (Panel::Repos, _) => None,
            _ => self.active.as_ref().map(|w| w.repo.clone()),
        }
    }

    /// Host for Authenticate: `[1]` host row, or the host of a failing list.
    fn auth_host(&self) -> Option<forge_core::shared::identity::HostRef> {
        if self.focus == Panel::Context {
            let RowData::Context(i) = self.context.selected()?.data else {
                return None;
            };
            if let Some(Scope::Host(host)) = self.context_items.get(i) {
                return Some(host.clone());
            }
            return None;
        }
        if let Some(repo) = self.selected_repo() {
            return Some(repo.host_ref());
        }
        match &self.scope {
            Scope::Host(host) => Some(host.clone()),
            _ => None,
        }
    }

    pub fn target_url(&self) -> Result<(String, String), String> {
        let from_row =
            |row: Option<&forge_core::shared::doc::Row>| -> Result<(String, String), String> {
                let row = row.ok_or("Nothing under the cursor")?;
                row.url
                    .clone()
                    .map(|u| (u, row.label.clone()))
                    .ok_or_else(|| {
                        format!(
                            "{} has no web page",
                            if row.label.is_empty() {
                                "This row"
                            } else {
                                &row.label
                            }
                        )
                    })
            };
        match self.focus {
            Panel::Context => Err("Context has no web page; choose a repository".into()),
            Panel::Repos => from_row(self.repos.selected()),
            Panel::Work => from_row(self.current_list().and_then(ListState::selected)),
            Panel::Detail => {
                let frame = self.detail.shown().ok_or("Nothing is open in [4]")?;
                if let Some(url) = &frame.detail.url {
                    return Ok((url.clone(), frame.detail.title.clone()));
                }
                if frame.is_list() {
                    return from_row(frame.list.selected());
                }
                Err(format!("{} has no web page", frame.detail.title))
            }
        }
    }

    /// Named copy values of the current object (row first, then detail).
    pub fn copies(&self) -> Vec<(&'static str, String)> {
        let mut out: Vec<(&'static str, String)> = Vec::new();
        let mut add = |items: &[(&'static str, String)]| {
            for (name, value) in items {
                if !out.iter().any(|(n, _)| n == name) {
                    out.push((name, value.clone()));
                }
            }
        };
        match self.focus {
            Panel::Work => {
                if let Some(row) = self.current_list().and_then(ListState::selected) {
                    add(&row.copies);
                }
            }
            Panel::Detail => {
                if let Some(frame) = self.detail.shown() {
                    if let Some(row) = frame.list.selected().filter(|_| frame.is_list()) {
                        add(&row.copies);
                    }
                    add(&frame.detail.copies);
                }
            }
            _ => {}
        }
        out
    }

    fn filters_target(&self) -> Result<FilterTarget, String> {
        match self.focus {
            Panel::Context => {
                Err("Context has no filters; F works in [2], [3] and nested lists in [4]".into())
            }
            Panel::Repos => Ok(FilterTarget::Repos),
            Panel::Work => {
                let ws = self
                    .active
                    .as_ref()
                    .ok_or("No active repository: choose one in [2]")?;
                if ws.view == WorkView::Overview {
                    Err("Overview has no filters".into())
                } else {
                    Ok(FilterTarget::Work(ws.view))
                }
            }
            Panel::Detail => match self.detail.top() {
                Some(frame) if frame.is_list() => Ok(FilterTarget::Detail),
                Some(_) => Err("Filters work on lists; this detail is text".into()),
                None => Err("Open a list in [4] first".into()),
            },
        }
    }

    fn filters_of(&self, target: FilterTarget) -> Filters {
        match target {
            FilterTarget::Repos => self.repo_filters.clone(),
            FilterTarget::Work(view) => self
                .active
                .as_ref()
                .and_then(|w| w.views.get(&view))
                .map(|v| v.filters.clone())
                .unwrap_or_default(),
            FilterTarget::Detail => {
                let mut f = Filters::new(vec![Field::text("contains", "Contains")]);
                if let Some(frame) = self.detail.top() {
                    f.set("contains", &frame.filter);
                }
                f
            }
        }
    }

    pub fn availability(&self, command: &Command) -> Result<(), String> {
        let need_repo = || -> Result<(), String> {
            self.active
                .as_ref()
                .map(|_| ())
                .ok_or_else(|| "No active repository: choose one in [2] with Enter".into())
        };
        match command {
            Command::Palette
            | Command::Help
            | Command::Quit
            | Command::Refresh
            | Command::Find
            | Command::Activity
            | Command::Settings => Ok(()),
            Command::Filters => self.filters_target().map(|_| ()),
            Command::ClearFilters => {
                let target = self.filters_target()?;
                let f = self.filters_of(target);
                if f.summary() == f.defaults().summary() {
                    Err("No filters are active".into())
                } else {
                    Ok(())
                }
            }
            Command::MarkIssue
            | Command::CopyIssues
            | Command::ShipIssues
            | Command::ClearIssueMarks => {
                let list = self
                    .current_list()
                    .filter(|list| self.focus == Panel::Work && list.markable)
                    .ok_or("Focus the Issues list in [3]")?;
                if *command == Command::MarkIssue {
                    if list.search.zero_lock() {
                        return Err("0 matches: Esc clears the search".into());
                    }
                    list.selected()
                        .filter(|row| row.is_object())
                        .map(|_| ())
                        .ok_or_else(|| "Move to an issue to mark it".into())
                } else if *command == Command::ShipIssues {
                    if list.marked.is_empty() && !list.selected().is_some_and(|r| r.is_object()) {
                        return Err("Move to an issue or mark issues with x".into());
                    }
                    let repo = &self.active.as_ref().ok_or("No active repository")?.repo;
                    self.local_path_of(repo).map(|_| ()).ok_or_else(|| {
                        format!("No local checkout of {}: clone it first", repo.full())
                    })
                } else if list.marked.is_empty() {
                    Err("No marked issues: use x to mark an issue".into())
                } else {
                    Ok(())
                }
            }
            Command::OpenWeb | Command::YankUrl => self.target_url().map(|_| ()),
            Command::View(_) => need_repo(),
            Command::Tab(_) => {
                need_repo()?;
                if self.focus == Panel::Work {
                    Ok(())
                } else {
                    Err("[ and ] switch the tabs of [3]; focus it with 3".into())
                }
            }
            Command::Diff => {
                need_repo()?;
                let on_request = match self.focus {
                    Panel::Work => {
                        self.active
                            .as_ref()
                            .is_some_and(|w| w.view == WorkView::Requests)
                            && self.current_list().and_then(ListState::selected).is_some()
                    }
                    Panel::Detail => self.sections().contains(&"Diff files"),
                    _ => false,
                };
                if on_request {
                    Ok(())
                } else {
                    Err("Diff is available on a pull/merge request in [3] or [4]".into())
                }
            }
            Command::PinRepo => self
                .selected_repo()
                .map(|_| ())
                .ok_or_else(|| "No repository under the cursor".into()),
            Command::Authenticate => {
                let host = self
                    .auth_host()
                    .ok_or("Choose a host in [1] or a repository first")?;
                let installed = self.hosts.iter().any(|h| h.host == host && h.cli_installed);
                if installed {
                    Ok(())
                } else {
                    Err(format!("{} is not installed", host.provider.cli()))
                }
            }
            Command::AssignProvider(_) => match self.repos.selected().map(|r| &r.data) {
                Some(RowData::UnknownHost(_)) if self.focus == Panel::Repos => Ok(()),
                _ => Err("Select a remote with an unknown host in [2]".into()),
            },
            Command::Section(name) => {
                if self.sections().contains(name) {
                    Ok(())
                } else {
                    Err(format!("{name} is not available for this object"))
                }
            }
            Command::Copy(name) => {
                if self.copies().iter().any(|(n, _)| n == name) {
                    Ok(())
                } else {
                    Err(format!("No {name} for this object"))
                }
            }
            Command::Named(name) => self.find_action(name).map(|_| ()),
            Command::Create => {
                let name = self.create_action_name()?;
                self.find_action(name).map(|_| ())
            }
            Command::Edit => self.find_action(self.edit_name()).map(|_| ()),
            Command::NewRepository => Ok(()),
            Command::NewRequest | Command::NewIssue => need_repo(),
        }
    }

    fn run(&mut self, command: Command) {
        match command {
            Command::Palette => {
                let entries = self.palette_entries();
                let target = self.target_text();
                self.overlays
                    .push(Overlay::Palette(Palette::new(entries, target)));
            }
            Command::Help => self.open_help(),
            Command::Quit => self.close_or_quit(),
            Command::Refresh => self.refresh_focused(),
            Command::Find => self.start_search(),
            Command::Filters => {
                let Ok(target) = self.filters_target() else {
                    return;
                };
                let filters = self.filters_of(target);
                let (title, scope) = match target {
                    FilterTarget::Repos => ("Repository filters".to_owned(), self.scope.label()),
                    FilterTarget::Work(view) => (
                        format!("{} filters", view.name()),
                        self.active
                            .as_ref()
                            .map(|w| w.repo.full())
                            .unwrap_or_default(),
                    ),
                    FilterTarget::Detail => (
                        "Filter this list".to_owned(),
                        self.detail
                            .top()
                            .map(|f| f.detail.title.clone())
                            .unwrap_or_default(),
                    ),
                };
                self.overlays.push(Overlay::Filter {
                    form: FilterForm::new(title.clone(), scope, filters).with_templates(
                        self.store
                            .filter_templates
                            .get(&title)
                            .cloned()
                            .unwrap_or_default(),
                    ),
                    target,
                });
            }
            Command::ClearFilters => {
                if let Ok(target) = self.filters_target() {
                    let defaults = self.filters_of(target).defaults();
                    self.apply_filters(target, defaults);
                }
            }
            Command::MarkIssue => {
                if let Some(list) = self.current_list_mut() {
                    list.toggle_mark();
                }
            }
            Command::ClearIssueMarks => {
                if let Some(list) = self.current_list_mut() {
                    list.marked.clear();
                }
            }
            Command::CopyIssues => {
                if let Some(ws) = &self.active
                    && let Some(state) = ws.current()
                {
                    let text =
                        forge_core::features::issues::agent_task(&ws.repo, &state.list.marked);
                    let label = format!("{} · {} issues", ws.repo.full(), state.list.marked.len());
                    self.copy_text("issue task", &text, &label);
                    self.say(
                        format!("Copied {label} · task text in Space a · marks kept"),
                        Tone::Good,
                    );
                }
            }
            Command::ShipIssues => {
                if let Some(ws) = &self.active
                    && let Some(state) = ws.current()
                    && let Some(dir) = self.local_path_of(&ws.repo)
                {
                    let rows = match &state.list.marked[..] {
                        [] => state
                            .list
                            .selected()
                            .filter(|r| r.is_object())
                            .into_iter()
                            .cloned()
                            .collect(),
                        marked => marked.to_vec(),
                    };
                    let text = forge_core::features::issues::agent_task(&ws.repo, &rows);
                    match tuikit::ship_to_factory(std::path::Path::new(&dir), &text) {
                        Ok(_) => self.say(
                            format!("Shipped {} issues to Factory in {dir}: open factory there and Draft", rows.len()),
                            Tone::Good,
                        ),
                        Err(e) => self.say(format!("Factory: {e}"), Tone::Bad),
                    }
                }
            }
            Command::OpenWeb => {
                if let Ok((url, label)) = self.target_url() {
                    self.open_web(&url, &label);
                }
            }
            Command::YankUrl => {
                if let Ok((url, label)) = self.target_url() {
                    self.copy_text("URL", &url, &label);
                }
            }
            Command::Activity => self
                .overlays
                .push(Overlay::Activity(ActivityView::default())),
            Command::Settings => self.open_settings(),
            Command::View(view) => self.switch_view(view),
            Command::Tab(forward) => {
                if let Some(ws) = &self.active {
                    self.switch_view(ws.view.cycle(forward));
                }
            }
            Command::Diff => self.open_section("Diff files"),
            Command::PinRepo => {
                if let Some(repo) = self.selected_repo() {
                    let pinned = self.store.toggle_pin(&repo);
                    self.save_store();
                    self.say(
                        format!(
                            "{} {}",
                            if pinned { "Pinned" } else { "Unpinned" },
                            repo.full()
                        ),
                        Tone::Good,
                    );
                    if self.scope == Scope::Pinned {
                        self.refresh_repos(false);
                    }
                }
            }
            Command::Authenticate => {
                if let Some(host) = self.auth_host() {
                    let (program, args) = context::login_command(&host);
                    self.handoff = Some(super::Handoff {
                        program,
                        args,
                        kind: super::HandoffKind::Login(host),
                    });
                }
            }
            Command::AssignProvider(provider) => {
                if let Some(RowData::UnknownHost(host)) =
                    self.repos.selected().map(|r| r.data.clone())
                {
                    self.store.host_provider.insert(host.clone(), provider);
                    self.save_store();
                    self.hosts = context::discover(&self.store.host_provider);
                    self.verify_accounts();
                    self.rebuild_context();
                    self.refresh_repos(false);
                    self.say(
                        format!("{host} is now treated as {}", provider.name()),
                        Tone::Good,
                    );
                }
            }
            Command::Section(name) => self.open_section(name),
            Command::Copy(name) => {
                if let Some((_, value)) = self.copies().into_iter().find(|(n, _)| *n == name) {
                    let label = self.target_text();
                    self.copy_text(name, &value, &label);
                }
            }
            Command::Named(name) => match self.find_action(name) {
                Ok(action) => self.start_action(action),
                Err(reason) => self.say(reason, Tone::Warn),
            },
            Command::Create => {
                if let Ok(action) = self.create_action_name().and_then(|n| self.find_action(n)) {
                    self.start_action(action);
                }
            }
            Command::Edit => {
                if let Ok(action) = self.find_action(self.edit_name()) {
                    self.start_action(action);
                }
            }
            Command::NewRepository => {
                if let Some(action) = forge_core::features::repositories::view_actions()
                    .into_iter()
                    .next()
                {
                    self.start_action(action);
                }
            }
            Command::NewRequest | Command::NewIssue => {
                let Some(repo) = self.active.as_ref().map(|w| w.repo.clone()) else {
                    return;
                };
                let actions = if command == Command::NewRequest {
                    forge_core::features::requests::view_actions(&repo)
                } else {
                    forge_core::features::issues::view_actions(&repo)
                };
                if let Some(action) = actions.into_iter().next() {
                    self.start_action(action);
                }
            }
        }
    }

    fn refresh_focused(&mut self) {
        match self.focus {
            Panel::Context => {
                self.verify_accounts();
                self.rebuild_context();
                self.say("Checking accounts", Tone::Muted);
            }
            Panel::Repos => self.refresh_repos(false),
            Panel::Work => {
                self.detail.cache.clear();
                self.detail.preview.key = None;
                self.load_view(false);
            }
            Panel::Detail => self.reload_detail(),
        }
    }

    fn apply_filters(&mut self, target: FilterTarget, filters: Filters) {
        match target {
            FilterTarget::Repos => {
                self.repo_filters = filters;
                self.refresh_repos(false);
            }
            FilterTarget::Work(view) => {
                if let Some(state) = self.active.as_mut().and_then(|w| w.views.get_mut(&view)) {
                    state.filters = filters;
                    state.list.cursor = 0;
                    state.list.offset = 0;
                    state.list.rows.clear();
                }
                self.detail.preview = Default::default();
                self.load_view(false);
            }
            FilterTarget::Detail => {
                if let Some(frame) = self.detail.top_mut() {
                    frame.set_filter(filters.get("contains"));
                }
            }
        }
    }

    pub fn target_text(&self) -> String {
        let repo = self
            .active
            .as_ref()
            .map(|w| w.repo.full())
            .unwrap_or_else(|| "no repository".into());
        match self.focus {
            Panel::Context => format!("Target: context · {}", self.scope.label()),
            Panel::Repos => match self.repos.selected() {
                Some(row) if !row.label.is_empty() => format!("Target: repository {}", row.label),
                _ => "Target: repository list".into(),
            },
            Panel::Work => match self.current_list().and_then(ListState::selected) {
                Some(row) => format!("Target: {} · {repo}", row.label),
                None => format!("Target: {repo}"),
            },
            Panel::Detail => match self.detail.shown() {
                Some(frame) => format!("Target: {} · {repo}", frame.detail.title),
                None => format!("Target: {repo}"),
            },
        }
    }

    fn palette_entries(&self) -> Vec<PaletteEntry> {
        let mut entries: Vec<PaletteEntry> = Vec::new();
        for name in self.sections() {
            entries.push(PaletteEntry {
                label: format!("Details: {name}"),
                synonyms: "section detail".into(),
                command: Command::Section(name),
                blocked: None,
            });
        }
        for (name, _) in self.copies() {
            entries.push(PaletteEntry {
                label: format!("Copy {name}"),
                synonyms: "yank clipboard image pull docker".into(),
                command: Command::Copy(name),
                blocked: None,
            });
        }
        // Actions of the current object first, with their exact names.
        let actions = self.current_actions();
        for action in &actions {
            entries.push(PaletteEntry {
                label: action.name.into(),
                synonyms: DEFS
                    .iter()
                    .find(|d| d.command == Command::Named(action.name))
                    .map_or("", |d| d.synonyms)
                    .into(),
                blocked: action.blocked.clone(),
                command: Command::Named(action.name),
            });
        }
        for def in DEFS {
            if def.command == Command::Palette {
                continue;
            }
            if let Command::Named(name) = def.command
                && actions.iter().any(|a| a.name == name)
            {
                continue;
            }
            entries.push(PaletteEntry {
                label: def.label.into(),
                synonyms: def.synonyms.into(),
                blocked: self.availability(&def.command).err(),
                command: def.command.clone(),
            });
        }
        entries
    }

    fn open_help(&mut self) {
        let mut lines = vec![
            TextLine::tone(
                format!("Focus [{}] · {}", self.focus.number(), self.target_text()),
                Tone::Heading,
            ),
            TextLine::blank(),
            TextLine::tone("Navigation", Tone::Heading),
        ];
        for (keys, what) in [
            (
                "Mouse drag",
                "select active pane; y/Ctrl+c copies, Esc cancels",
            ),
            ("j/k ↑/↓", "move or scroll, no wrap"),
            ("gg/G", "first/last loaded row (G never loads all pages)"),
            ("Ctrl+u/d b/f", "half page / page"),
            ("Tab S-Tab", "next/previous panel 1→2→3→4"),
            ("1-4 h/l", "focus panel directly / previous, next"),
            ("Enter", "open/activate; never merge, delete or rerun"),
            (
                "Esc Ctrl+o",
                "clear highlight, then back one level; never quit",
            ),
            ("/ n N", "search loaded data (smartcase), next/previous"),
            ("F", "filters of [2], [3] or a nested list"),
            ("Space", "menu (which-key); Space Space = actions"),
            ("q", "close the opened detail, else quit"),
            ("Ctrl+c", "cancel input or loading; never quit"),
        ] {
            lines.push(
                TextLine::tone(format!("  {keys:<14}"), Tone::Accent).push(what, Tone::Normal),
            );
        }
        if let Some(frame) = self.detail.shown().filter(|_| self.focus == Panel::Detail) {
            lines.push(TextLine::blank());
            lines.push(TextLine::tone("This detail", Tone::Heading));
            if frame.is_list() {
                lines.push(TextLine::new(
                    "  list: j/k move the cursor, Enter opens the row",
                ));
            } else {
                lines.push(TextLine::new("  text: j/k scroll, Enter does nothing"));
            }
            if !frame.wraps() && !frame.is_list() {
                lines.push(TextLine::new(
                    "  Left/Right scroll the lines horizontally (h/l still change panel)",
                ));
            }
            if frame.detail.log {
                lines.push(TextLine::new(
                    "  log: scrolling up or searching turns FOLLOW off; G turns it on",
                ));
            }
        }
        lines.push(TextLine::blank());
        if self.focus == Panel::Work && self.current_list().is_some_and(|list| list.markable) {
            lines.push(TextLine::tone("Issue marks", Tone::Heading));
            lines.push(TextLine::new(
                "  > is the cursor; [x] is marked. j/k and Enter keep marks.",
            ));
            lines.push(TextLine::new(
                "  Y copies ALL marks, including issues hidden by filters.",
            ));
            lines.push(TextLine::new(
                "  Copy keeps marks; X clears them. Esc keeps its search/back meaning.",
            ));
            lines.push(TextLine::new(
                "  Marks survive refresh and tabs; changing repository or quitting clears them.",
            ));
            lines.push(TextLine::new(
                "  Task text contains titles and URLs; agents must fetch full descriptions.",
            ));
            lines.push(TextLine::blank());
        }
        lines.push(TextLine::tone("Actions here", Tone::Heading));
        for def in DEFS.iter().filter(|d| d.key.is_some()) {
            let mut line = TextLine::tone(format!("  {:<14}", def.key.unwrap_or("")), Tone::Accent)
                .push(def.label, Tone::Normal);
            if let Err(reason) = self.availability(&def.command) {
                line = line.push(format!(" — {reason}"), Tone::Muted);
            }
            lines.push(line);
        }
        lines.push(TextLine::blank());
        lines.push(TextLine::tone("Space menu", Tone::Heading));
        for path in [&[][..], &['v'][..], &['n'][..]] {
            let prefix = if path.is_empty() {
                "Space".to_owned()
            } else {
                format!("Space {}", path[0])
            };
            lines.push(
                TextLine::tone(format!("  {prefix:<14}"), Tone::Accent)
                    .push(self.which_key.keymap().summary(path), Tone::Normal),
            );
        }
        lines.push(TextLine::blank());
        lines.push(TextLine::tone(
            "j/k scroll · Esc, ? or q close",
            Tone::Muted,
        ));
        self.overlays.push(Overlay::Text {
            title: " Help ".into(),
            lines,
            popup: ScrollPopup::default(),
        });
    }

    fn open_settings(&mut self) {
        let mut lines = vec![TextLine::tone("Hosts", Tone::Heading)];
        for entry in &self.hosts {
            lines.push(TextLine::new(format!(
                "  {} / {} · {}{}",
                entry.host.provider.name(),
                entry.host.host,
                self.account_text(&entry.host),
                if entry.cli_installed {
                    ""
                } else {
                    " · CLI missing"
                }
            )));
        }
        lines.push(TextLine::blank());
        lines.push(TextLine::tone("Local state", Tone::Heading));
        lines.push(TextLine::new(format!(
            "  {}",
            forge_core::shared::store::Store::path()
                .map_or("unavailable".into(), |p| p.display().to_string())
        )));
        lines.push(TextLine::new(format!(
            "  {} pinned · {} recent · {} remembered checkouts · {} assigned hosts",
            self.store.pinned.len(),
            self.store.recent.len(),
            self.store.checkout_remote.len(),
            self.store.host_provider.len()
        )));
        lines.push(TextLine::blank());
        lines.push(TextLine::tone("Appearance and controls", Tone::Heading));
        lines.push(TextLine::new(format!(
            "  Footer: {} (TUI_FOOTER_PLAIN)",
            if matches!(
                rustline::Separators::from_env(),
                rustline::Separators::Plain
            ) {
                "plain"
            } else {
                "powerline"
            }
        )));
        lines.push(TextLine::new(
            "  Theme: Catppuccin Mocha · keys follow the specification",
        ));
        lines.push(TextLine::blank());
        lines.push(TextLine::tone(
            "Editing settings (image engine, local paths) arrives with M1; Apply will be explicit.",
            Tone::Muted,
        ));
        self.overlays.push(Overlay::Text {
            title: " Settings ".into(),
            lines,
            popup: ScrollPopup::default(),
        });
    }

    // ---- overlays ------------------------------------------------------------------

    fn overlay_key(&mut self, key: KeyEvent) {
        let Some(top) = self.overlays.last_mut() else {
            return;
        };
        match top {
            Overlay::Text { popup, .. } => {
                if popup.key(key) {
                    self.overlays.pop();
                }
            }
            Overlay::Palette(palette) => {
                let visible = palette.visible();
                let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                match key.code {
                    // One Esc closes, also while typing; Tab switches typing and browsing.
                    KeyCode::Esc => {
                        self.overlays.pop();
                    }
                    KeyCode::Tab => palette.browse = !palette.browse,
                    KeyCode::Up => palette.selected = palette.selected.saturating_sub(1),
                    KeyCode::Down => {
                        palette.selected =
                            (palette.selected + 1).min(visible.len().saturating_sub(1))
                    }
                    KeyCode::Char('p') if ctrl => {
                        palette.selected = palette.selected.saturating_sub(1)
                    }
                    KeyCode::Char('n') if ctrl => {
                        palette.selected =
                            (palette.selected + 1).min(visible.len().saturating_sub(1))
                    }
                    KeyCode::Enter => {
                        // No result means no Enter action.
                        let Some(&index) = visible.get(palette.selected) else {
                            return;
                        };
                        let entry = &palette.entries[index];
                        if let Some(reason) = entry.blocked.clone() {
                            self.say(reason, Tone::Warn);
                            return;
                        }
                        let command = entry.command.clone();
                        self.overlays.pop();
                        self.run_checked(command);
                    }
                    _ if palette.browse => match key.code {
                        KeyCode::Char('j') => {
                            palette.selected =
                                (palette.selected + 1).min(visible.len().saturating_sub(1))
                        }
                        KeyCode::Char('k') => palette.selected = palette.selected.saturating_sub(1),
                        KeyCode::Char('/') => palette.browse = false,
                        KeyCode::Char('q') => {
                            self.overlays.pop();
                        }
                        KeyCode::Char('?') => self.open_help(),
                        _ => {}
                    },
                    _ => {
                        if palette.input.key(key) == Edit::Changed {
                            palette.selected = 0;
                        }
                        palette.clamp();
                    }
                }
            }
            Overlay::Filter { form, target } => {
                let target = *target;
                match form.key(key) {
                    FormOutcome::Apply(filters) => {
                        self.overlays.pop();
                        self.apply_filters(target, filters);
                    }
                    FormOutcome::Templates => {
                        let saved = form.templates.clone().unwrap_or_default();
                        self.store
                            .filter_templates
                            .insert(form.title.clone(), saved);
                        if let Err(e) = self.store.save() {
                            form.note = Some(format!("Could not save template: {e}"));
                        }
                    }
                    FormOutcome::Close => {
                        self.overlays.pop();
                    }
                    FormOutcome::Help => self.open_form_help(),
                    FormOutcome::None => {}
                }
            }
            Overlay::Action(_) => self.action_key(key),
            Overlay::Quit { .. } => self.quit_key(key),
            Overlay::Activity(view) => {
                if let Some((index, popup)) = &mut view.viewing {
                    // Cancel applies only to the operation opened here.
                    if key.code == KeyCode::Char('c') || App::is_ctrl_c(&key) {
                        let index = *index;
                        self.cancel_op(index);
                        return;
                    }
                    if popup.key(key) {
                        view.viewing = None;
                    }
                    return;
                }
                let len = self.activity.len();
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => {
                        self.overlays.pop();
                    }
                    KeyCode::Char('j') | KeyCode::Down => {
                        view.cursor = (view.cursor + 1).min(len.saturating_sub(1))
                    }
                    KeyCode::Char('k') | KeyCode::Up => view.cursor = view.cursor.saturating_sub(1),
                    KeyCode::Enter if len > 0 => {
                        view.viewing = Some((view.cursor, ScrollPopup::default()))
                    }
                    _ => {}
                }
            }
        }
    }

    fn edit_name(&self) -> &'static str {
        if self.focus == Panel::Repos {
            "Edit settings"
        } else {
            "Edit"
        }
    }

    fn open_form_help(&mut self) {
        let lines = vec![
            TextLine::tone("Filter form", Tone::Heading),
            TextLine::new("  Tab / Shift+Tab   next / previous field or button"),
            TextLine::new("  text field        typing is text (INSERT); Ctrl+C returns to FILTER"),
            TextLine::new("  Enter in text     next field; i or Enter edits again"),
            TextLine::new(
                "  choice            Enter opens the list, j/k choose, Enter confirms; h/l cycle",
            ),
            TextLine::new("  [Apply]           the only way changes take effect"),
            TextLine::new("  [Clear]           reset every filter and apply"),
            TextLine::new(
                "  Template          pick saved filters; they fill the form, then [Apply]",
            ),
            TextLine::new(
                "  [Save as]         save these filters under a name (same name updates)",
            ),
            TextLine::new("  [Delete]          delete the template picked in Template"),
            TextLine::new("  Esc               close and discard the draft (q too in FILTER)"),
            TextLine::blank(),
            TextLine::tone(
                "Esc, ? or q close this help and return to the same field",
                Tone::Muted,
            ),
        ];
        self.overlays.push(Overlay::Text {
            title: " Help ".into(),
            lines,
            popup: ScrollPopup::default(),
        });
    }

    /// Footer hints, generated from the action declarations.
    pub fn hints(&self) -> Vec<String> {
        let mut hints = Vec::new();
        if let Some(top) = self.overlays.last() {
            hints.push(match top {
                Overlay::Text { .. } => "[j/k] Scroll  [Esc] Close".into(),
                Overlay::Palette(p) if p.browse => {
                    "[j/k] Move  [Enter] Run  [/ Tab] Edit  [?] Help  [Esc] Close".into()
                }
                Overlay::Palette(_) => {
                    "Type to filter  [↑/↓] Move  [Tab] Browse  [Enter] Run  [Esc] Close".into()
                }
                Overlay::Filter { form, .. } if form.naming.is_some() => {
                    "Type template name  [Enter] Save  [Esc] Cancel".into()
                }
                Overlay::Filter { form, .. } if form.inserting => {
                    "Typing is text  [Tab] Next  [Enter] Next field  [Esc] Close".into()
                }
                Overlay::Filter { .. } => {
                    "[Tab] Next  [Enter] Choose/press  [h/l] Cycle  [?] Help  [Esc] Discard".into()
                }
                Overlay::Activity(v) if v.viewing.is_some() => {
                    "[j/k] Scroll  [c] Cancel this operation  [Esc] Back".into()
                }
                Overlay::Activity(_) => "[j/k] Move  [Enter] Output  [Esc] Back".into(),
                Overlay::Quit { .. } => "[Tab] Choose  [Enter] Confirm  [Esc] Keep open".into(),
                Overlay::Action(view) => match &view.form.stage {
                    crate::ui::tui::form::Stage::Review(_) => {
                        "Review what will be written  [Tab] Choose  [Enter] Press  [q] Back  [Esc] Close (draft kept)".into()
                    }
                    crate::ui::tui::form::Stage::Submitting => "Working… the result appears here and in Activity".into(),
                    _ if view.form.inserting => {
                        "Typing is text  [Tab] Next  [Ctrl+C] Leave field  [Esc] Close (draft kept)".into()
                    }
                    _ => "[Tab] Next  [Enter] Press/edit  [Space] Toggle  [E] External editor  [?] Help  [Esc] Close"
                        .into(),
                },
            });
            return hints;
        }
        if self.which_key.is_open() {
            return vec![format!(
                "{}  [Backspace] Up  [Esc] Cancel",
                self.which_key.summary()
            )];
        }
        if self.search_editing() {
            return vec!["Typing searches loaded data  [Enter] Confirm  [Esc] Restore".into()];
        }
        let enter = match self.focus {
            _ if self.focused_search().is_some_and(Search::zero_lock) => Some("[Esc] Clear search"),
            Panel::Context => Some("[Enter] Select"),
            Panel::Repos if self.repos.on_footer() => Some("[Enter] Load more"),
            Panel::Repos => Some("[Enter] Activate"),
            Panel::Work => match self.current_list() {
                Some(list) if list.on_footer() => Some("[Enter] Load more"),
                Some(list) if list.selected().is_some() => Some("[Enter] Details"),
                _ => None,
            },
            Panel::Detail => match self.detail.shown() {
                Some(f) if f.is_list() => Some("[Enter] Open"),
                Some(_) if self.detail.stack.is_empty() => Some("[Enter] Details"),
                _ => None,
            },
        };
        if self.focus == Panel::Work && self.current_list().is_some_and(|list| list.markable) {
            hints.extend(
                DEFS.iter()
                    .filter(|def| {
                        matches!(
                            def.command,
                            Command::MarkIssue
                                | Command::CopyIssues
                                | Command::ShipIssues
                                | Command::ClearIssueMarks
                        )
                    })
                    .filter_map(|def| def.hint.map(str::to_owned)),
            );
        }
        hints.extend(enter.map(str::to_owned));
        for def in DEFS {
            let Some(hint) = def.hint else { continue };
            if matches!(
                def.command,
                Command::Help
                    | Command::Filters
                    | Command::OpenWeb
                    | Command::MarkIssue
                    | Command::CopyIssues
                    | Command::ShipIssues
                    | Command::ClearIssueMarks
            ) {
                continue;
            }
            if self.availability(&def.command).is_ok() {
                hints.push(hint.into());
            }
        }
        if self.availability(&Command::Filters).is_ok() {
            hints.push("[F] Filters".into());
        }
        if self.availability(&Command::OpenWeb).is_ok() {
            hints.push("[o]pen web".into());
        }
        hints.push("[Space] menu".into());
        hints.push("[?] Help".into());
        if self.focus == Panel::Detail && !self.detail.stack.is_empty() {
            hints.push("[Esc] Back".into());
        }
        hints
    }
}

fn cancel_list(list: &mut ListState) {
    if let Some((cursor, offset)) = list.search.cancel() {
        list.cursor = cursor;
        list.offset = offset;
    }
}

fn cancel_text(frame: &mut Frame) {
    if let Some((_, scroll)) = frame.search.cancel() {
        frame.scroll = scroll;
        frame.jump_line = None;
    }
}

#[cfg(test)]
mod tests {
    use super::super::{DetailPane, Jobs, ViewState, Workspace};
    use super::*;
    use forge_core::shared::doc::{Cell, Detail, Open, Row};
    use forge_core::shared::identity::{Provider, RepoRef};

    fn issue_app() -> App {
        let mut list = ListState::with_rows(
            (1..=2)
                .map(|n| {
                    Row::new(
                        format!("issue:{n}"),
                        format!("issue #{n}"),
                        vec![Cell::flex(format!("#{n}")), Cell::flex("Fix payments")],
                    )
                    .open(Open::Child(Box::new(Detail::text(
                        format!("issue:{n}"),
                        "Issue",
                        vec![],
                    ))))
                })
                .collect(),
        );
        list.markable = true;
        App {
            text_area: Default::default(),
            store: Default::default(),
            hosts: vec![],
            accounts: Default::default(),
            checkout: None,
            focus: Panel::Work,
            layout: Layout::Small,
            context_items: vec![],
            context: ListState::default(),
            scope: Scope::AllHosts,
            repos: ListState::default(),
            repo_filters: Filters::default(),
            sources: vec![],
            repo_load: Default::default(),
            active: Some(Workspace {
                repo: RepoRef::new(Provider::GitHub, "github.com", "team/repo"),
                view: WorkView::Issues,
                views: [(
                    WorkView::Issues,
                    ViewState {
                        list,
                        filters: Filters::default(),
                        token: 0,
                    },
                )]
                .into(),
                branch: None,
                local_path: None,
            }),
            detail: DetailPane::default(),
            overlays: vec![],
            which_key: commands::which_key(),
            nav: Default::default(),
            message: None,
            activity: vec![],
            jobs: Jobs::new(),
            terminal_out: vec![],
            handoff: None,
            quit: false,
            flush_input: false,
            cwd: Default::default(),
            follow_up: None,
            actions: Default::default(),
            page_rows: [5; 4],
        }
    }

    fn press(app: &mut App, code: KeyCode) {
        app.key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn issue_marks_follow_focus_and_survive_detail_and_overlays() {
        let mut app = issue_app();
        assert!(app.availability(&Command::CopyIssues).is_err());
        press(&mut app, KeyCode::Char('x'));
        app.key(KeyEvent::new_with_kind(
            KeyCode::Char('x'),
            KeyModifiers::NONE,
            KeyEventKind::Repeat,
        ));
        assert_eq!(app.current_list().unwrap().marked.len(), 1);
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.current_list().unwrap().cursor, 1);
        press(&mut app, KeyCode::Char('x'));
        assert!(app.availability(&Command::CopyIssues).is_ok());
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.focus, Panel::Detail);
        press(&mut app, KeyCode::Char('X'));
        assert_eq!(app.current_list().unwrap().marked.len(), 2);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.focus, Panel::Work);
        press(&mut app, KeyCode::Char('?'));
        press(&mut app, KeyCode::Char('X'));
        assert_eq!(app.current_list().unwrap().marked.len(), 2);
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char(' '));
        assert!(app.which_key.is_open());
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('X'));
        assert!(app.current_list().unwrap().marked.is_empty());
        assert!(app.availability(&Command::CopyIssues).is_err());
    }

    #[test]
    fn ship_needs_a_local_checkout_of_the_repository() {
        let app = issue_app();
        let err = app.availability(&Command::ShipIssues).unwrap_err();
        assert!(err.starts_with("No local checkout of"), "{err}");
    }

    #[test]
    fn issue_shortcuts_are_text_while_searching_and_no_match_cannot_mark() {
        let mut app = issue_app();
        press(&mut app, KeyCode::Char('/'));
        for ch in "xYXjkq".chars() {
            press(&mut app, KeyCode::Char(ch));
        }
        assert_eq!(app.current_list().unwrap().search.query(), "xYXjkq");
        assert!(app.current_list().unwrap().marked.is_empty());
        assert!(app.activity.is_empty());
        assert!(!app.quit);
        press(&mut app, KeyCode::Enter);
        assert!(app.current_list().unwrap().search.zero_lock());
        press(&mut app, KeyCode::Char('x'));
        assert!(app.current_list().unwrap().marked.is_empty());
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('x'));
        assert_eq!(app.current_list().unwrap().marked.len(), 1);
        let hints = app.hints().join("  ");
        assert!(hints.starts_with("[x] Mark  [Y] Copy marked  [X] Clear"));
    }
}
