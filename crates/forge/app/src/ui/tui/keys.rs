//! Key routing in the order of the specification: dialog/help → text input →
//! pending prefix → focused widget → application. Typed text never triggers
//! an action in the background.
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::text::{Line, Span};
use tuikit::{Binding, Nav, NavStep, PINNED, ScrollPopup};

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
        // Errors stay until Esc acknowledges them; other messages give way to the next key.
        if key.code == KeyCode::Esc
            || self
                .message
                .as_ref()
                .is_some_and(|m| m.status != tuikit::Status::Error)
        {
            self.message = None;
        }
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
            self.say(
                "Ctrl+h/j/k/l needs the wide layout; use Tab or 1-4",
                Tone::Muted,
            );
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
            | Command::SendIssues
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
                        format!("Copied {label} · task text in Space A · marks kept"),
                        Tone::Good,
                    );
                }
            }
            Command::SendIssues => {
                if let Some(ws) = &self.active
                    && let Some(state) = ws.current()
                {
                    let marked = &state.list.marked;
                    let fix = fixes::Fix {
                        source: format!("gtui {} issues", ws.repo.provider.name()),
                        title: format!("{} issue(s) in {}", marked.len(), ws.repo.full()),
                        body: forge_core::features::issues::agent_task(&ws.repo, marked),
                        project: ws.local_path.clone().unwrap_or_default(),
                    };
                    match fixes::Queue::from_env().send(&fix) {
                        Ok(id) => self.say(
                            format!("Sent {} to factory as {id} · marks kept", fix.title),
                            Tone::Good,
                        ),
                        Err(error) => self.say(error, Tone::Bad),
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
        let theme = super::theme::get();
        let heading = |text: &str| Line::styled(text.to_owned(), super::theme::heading());
        let blank = Line::default;
        let mut lines = vec![
            heading(&format!(
                "Focus [{}] · {}",
                self.focus.number(),
                self.target_text()
            )),
            blank(),
            heading("Navigation"),
        ];
        let navigation = [
            Binding::new(
                "Mouse drag",
                "select active pane; y/Ctrl+c copies, Esc cancels",
            ),
            Binding::new("j/k ↑/↓", "move or scroll, no wrap"),
            Binding::new("gg/G", "first/last loaded row (G never loads all pages)"),
            Binding::new("Ctrl+u/d b/f", "half page / page"),
            Binding::new("Tab S-Tab", "next/previous panel 1→2→3→4"),
            Binding::new("1-4 h/l", "focus panel directly / previous, next"),
            Binding::new(
                "Ctrl+h/j/k/l",
                "move focus by position; wide layout only, tmux may take it",
            ),
            Binding::new("[ ]", "previous/next tab of [3]"),
            Binding::new("Enter", "open/activate; never merge, delete or rerun"),
            Binding::new(
                "Esc Ctrl+o",
                "clear highlight, then back one level; never quit",
            ),
            Binding::new("/ n N", "search loaded data (smartcase), next/previous"),
            Binding::new("F", "filters of [2], [3] or a nested list"),
            Binding::new("Space", "menu (which-key); Space Space = actions"),
            Binding::new("q", "close the opened detail, else quit"),
            Binding::new("Ctrl+c", "cancel input or loading; never quit"),
        ];
        lines.extend(tuikit::help_lines(&navigation, theme));
        if let Some(frame) = self.detail.shown().filter(|_| self.focus == Panel::Detail) {
            lines.push(blank());
            lines.push(heading("This detail"));
            let mut local = vec![if frame.is_list() {
                Binding::new("j/k Enter", "move the cursor, open the row")
            } else {
                Binding::new("j/k", "scroll; Enter does nothing")
            }];
            if !frame.wraps() && !frame.is_list() {
                local.push(Binding::new(
                    "Left/Right",
                    "scroll the lines horizontally (h/l still change panel)",
                ));
            }
            if frame.detail.log {
                local.push(Binding::new(
                    "G",
                    "follow the log; scrolling up or searching stops it",
                ));
            }
            lines.extend(tuikit::help_lines(&local, theme));
        }
        lines.push(blank());
        if self.focus == Panel::Work && self.current_list().is_some_and(|list| list.markable) {
            lines.push(heading("Issue marks"));
            for text in [
                "  > is the cursor; [x] is marked. j/k and Enter keep marks.",
                "  Y copies ALL marks, including issues hidden by filters.",
                "  Copy keeps marks; X clears them. Esc keeps its search/back meaning.",
                "  Marks survive refresh and tabs; changing repository or quitting clears them.",
                "  Task text contains titles and URLs; agents must fetch full descriptions.",
            ] {
                lines.push(Line::styled(text, super::theme::text()));
            }
            lines.push(blank());
        }
        lines.push(heading("Actions here"));
        let defs: Vec<&commands::Def> = DEFS.iter().filter(|d| d.key.is_some()).collect();
        let actions: Vec<Binding> = defs
            .iter()
            .filter_map(|d| Some(Binding::new(d.key?, d.label)))
            .collect();
        for (def, mut line) in defs.iter().zip(tuikit::help_lines(&actions, theme)) {
            if let Err(reason) = self.availability(&def.command) {
                line.push_span(Span::styled(format!(" — {reason}"), super::theme::muted()));
            }
            lines.push(line);
        }
        lines.push(blank());
        lines.push(heading("Space menu"));
        let mut space = Vec::new();
        for path in [&[][..], &['v'][..], &['n'][..]] {
            let prefix = match path.first() {
                None => "Space ".to_owned(),
                Some(group) => format!("Space {group} "),
            };
            space.extend(self.which_key.keymap().bindings(path, &prefix));
        }
        lines.extend(tuikit::help_lines(&space, theme));
        lines.push(blank());
        lines.push(Line::styled(
            "j/k scroll · Esc, ? or q close",
            super::theme::muted(),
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
            "  Theme: Catppuccin Mocha (NO_COLOR: bold/dim/reverse only) · keys follow the specification",
        ));
        lines.push(TextLine::blank());
        lines.push(TextLine::tone(
            "Editing settings (image engine, local paths) is not available yet.",
            Tone::Muted,
        ));
        self.overlays.push(Overlay::Text {
            title: " Settings ".into(),
            lines: lines.iter().map(super::render::to_line).collect(),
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
            Overlay::Quit(_) => self.quit_key(key),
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
            lines: lines.iter().map(super::render::to_line).collect(),
            popup: ScrollPopup::default(),
        });
    }

    /// Footer hints, generated from the action declarations; `tuikit::hint_line`
    /// drops the lowest priority first and always keeps `[Space] menu  [?] help`.
    pub fn hints(&self) -> Vec<Binding> {
        let b = |key: &'static str, label: &'static str| Binding::new(key, label).priority(5);
        if let Some(top) = self.overlays.last() {
            return match top {
                Overlay::Text { .. } => vec![b("j/k", "scroll"), b("Esc", "close")],
                Overlay::Palette(p) if p.browse => vec![
                    b("j/k", "move"),
                    b("Enter", "run"),
                    b("/ Tab", "edit"),
                    b("?", "help"),
                    b("Esc", "close"),
                ],
                Overlay::Palette(_) => vec![
                    b("a-z", "filter"),
                    b("↑/↓", "move"),
                    b("Tab", "browse"),
                    b("Enter", "run"),
                    b("Esc", "close"),
                ],
                Overlay::Filter { form, .. } if form.naming.is_some() => {
                    vec![
                        b("a-z", "template name"),
                        b("Enter", "save"),
                        b("Esc", "cancel"),
                    ]
                }
                Overlay::Filter { form, .. } if form.inserting => vec![
                    b("a-z", "text"),
                    b("Tab", "next"),
                    b("Enter", "next field"),
                    b("Esc", "close"),
                ],
                Overlay::Filter { .. } => vec![
                    b("Tab", "next"),
                    b("Enter", "choose/press"),
                    b("h/l", "cycle"),
                    b("?", "help"),
                    b("Esc", "discard"),
                ],
                Overlay::Activity(v) if v.viewing.is_some() => vec![
                    b("j/k", "scroll"),
                    b("c", "cancel this operation"),
                    b("Esc", "back"),
                ],
                Overlay::Activity(_) => {
                    vec![b("j/k", "move"), b("Enter", "output"), b("Esc", "back")]
                }
                Overlay::Quit(_) => vec![
                    b("Tab", "choose"),
                    b("y", "cancel and quit"),
                    b("Esc", "keep open"),
                ],
                Overlay::Action(view) => match &view.form.stage {
                    crate::ui::tui::form::Stage::Review(_) => vec![
                        b("Tab", "choose"),
                        b("Enter", "press"),
                        b("?", "help"),
                        b("Esc", "close (draft kept)"),
                    ],
                    crate::ui::tui::form::Stage::Submitting => {
                        vec![b("Space A", "activity after it closes")]
                    }
                    _ if view.form.inserting => vec![
                        b("a-z", "text"),
                        b("Tab", "next"),
                        b("Ctrl+C", "leave field"),
                        b("Esc", "close (draft kept)"),
                    ],
                    _ => vec![
                        b("Tab", "next"),
                        b("Enter", "press/edit"),
                        b("Space", "toggle"),
                        b("E", "external editor"),
                        b("?", "help"),
                        b("Esc", "close"),
                    ],
                },
            };
        }
        if self.which_key.is_open() {
            let mut hints = self.which_key.keymap().bindings(self.which_key.path(), "");
            hints.push(b("Backspace", "up"));
            hints.push(b("Esc", "cancel").priority(PINNED));
            return hints;
        }
        if self.search_editing() {
            return vec![
                b("a-z", "search loaded data"),
                b("Enter", "confirm"),
                b("Esc", "restore").priority(PINNED),
            ];
        }
        let mut hints = Vec::new();
        let enter = match self.focus {
            _ if self.focused_search().is_some_and(Search::zero_lock) => {
                Some(Binding::new("Esc", "clear search"))
            }
            Panel::Context => Some(Binding::new("Enter", "select")),
            Panel::Repos if self.repos.on_footer() => Some(Binding::new("Enter", "load more")),
            Panel::Repos => Some(Binding::new("Enter", "activate")),
            Panel::Work => match self.current_list() {
                Some(list) if list.on_footer() => Some(Binding::new("Enter", "load more")),
                Some(list) if list.selected().is_some() => Some(Binding::new("Enter", "details")),
                _ => None,
            },
            Panel::Detail => match self.detail.shown() {
                Some(f) if f.is_list() => Some(Binding::new("Enter", "open")),
                Some(_) if self.detail.stack.is_empty() => Some(Binding::new("Enter", "details")),
                _ => None,
            },
        };
        let marks = |c: &Command| {
            matches!(
                c,
                Command::MarkIssue
                    | Command::CopyIssues
                    | Command::SendIssues
                    | Command::ClearIssueMarks
            )
        };
        if self.focus == Panel::Work && self.current_list().is_some_and(|list| list.markable) {
            hints.extend(
                DEFS.iter()
                    .filter(|def| marks(&def.command))
                    .filter_map(|def| def.binding(6)),
            );
        }
        hints.extend(enter.map(|e| e.priority(9)));
        if self.availability(&Command::Tab(true)).is_ok() {
            hints.push(Binding::new("[ ]", "tabs").priority(7));
        }
        for def in DEFS {
            if marks(&def.command)
                || matches!(
                    def.command,
                    Command::Help | Command::Filters | Command::OpenWeb
                )
            {
                continue;
            }
            if self.availability(&def.command).is_ok() {
                hints.extend(def.binding(3));
            }
        }
        for command in [Command::Filters, Command::OpenWeb] {
            if self.availability(&command).is_ok()
                && let Some(def) = DEFS.iter().find(|d| d.command == command)
            {
                hints.extend(def.binding(2));
            }
        }
        if self.focus == Panel::Detail && !self.detail.stack.is_empty() {
            hints.push(Binding::new("Esc", "back").priority(8));
        }
        hints.push(Binding::new("Space", "menu").priority(PINNED));
        hints.push(Binding::new("?", "help").priority(PINNED));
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
        let hints = footer(&app, 300);
        assert!(
            hints.starts_with("[x] mark  [Y] copy marked  [S] send to factory  [X] clear marks"),
            "{hints}"
        );
    }

    fn footer(app: &App, width: usize) -> String {
        let theme = tuikit::Theme {
            depth: tuikit::Depth::Mono,
            ascii: true,
            palette: tuikit::Palette::MOCHA,
        };
        tuikit::hint_line(&app.hints(), width, &theme)
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect()
    }

    fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
        use ratatui::{Terminal, backend::TestBackend};
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| super::super::draw(f, app)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn footer_at_80x24_keeps_menu_help_and_shows_tab_switching() {
        let mut app = issue_app();
        let rows = screen(&mut app, 80, 24);
        let last = rows.last().unwrap().trim_end().to_owned();
        assert!(last.ends_with("[Space] menu  [?] help"), "{last}");
        assert!(last.contains('…'), "dropped hints are marked: {last}");
        assert!(footer(&app, 300).contains("[[ ]] tabs"));
        // The active tab carries a marker, not only colour and underline.
        assert!(rows.iter().any(|r| r.contains("▸Issues")), "{rows:?}");
        // Focused panel is rounded.
        assert!(rows.iter().any(|r| r.contains('╭')), "{rows:?}");
        for width in [40, 60, 80, 120] {
            assert!(footer(&app, width).ends_with("[Space] menu  [?] help"));
        }
    }

    #[test]
    fn bare_m_does_nothing_and_space_shift_a_opens_activity() {
        let mut app = issue_app();
        press(&mut app, KeyCode::Char('m'));
        assert!(app.overlays.is_empty() && app.message.is_none());
        assert!(app.actions.preparing.is_none());
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Char('A'));
        assert!(matches!(app.overlays.last(), Some(Overlay::Activity(_))));
    }

    #[test]
    fn errors_stay_until_esc_and_other_messages_give_way() {
        let mut app = issue_app();
        app.say("403 forbidden", Tone::Bad);
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.message.as_ref().unwrap().text, "403 forbidden");
        press(&mut app, KeyCode::Esc);
        assert!(app.message.is_none());
        app.say("Wrapped", Tone::Muted);
        press(&mut app, KeyCode::Char('k'));
        assert!(app.message.is_none());
    }

    #[test]
    fn ctrl_focus_outside_wide_layout_explains_itself() {
        let mut app = issue_app();
        app.key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL));
        assert_eq!(app.focus, Panel::Work);
        assert!(app.message.as_ref().unwrap().text.contains("wide layout"));
    }

    #[test]
    fn help_lists_changed_keys_from_the_same_tables() {
        let mut app = issue_app();
        press(&mut app, KeyCode::Char('?'));
        let Some(Overlay::Text { lines, .. }) = app.overlays.last() else {
            panic!("help is open");
        };
        let text: Vec<String> = lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert!(
            text.iter()
                .any(|l| l.starts_with("  M ") && l.contains("Merge"))
        );
        assert!(
            text.iter()
                .any(|l| l.contains("Space A") && l.contains("Activity"))
        );
        assert!(text.iter().any(|l| l.contains("[ ]") && l.contains("tab")));
    }

    #[test]
    fn quit_with_a_running_write_asks_and_starts_on_keep_open() {
        let mut app = issue_app();
        app.activity.push(super::super::ActivityEntry {
            id: 1,
            action: "Merging PR #4".into(),
            target: "team/repo".into(),
            started: 0,
            finished: None,
            state: forge_core::shared::action::OpState::Running.word(),
            output: String::new(),
            handle: None,
            write: true,
        });
        press(&mut app, KeyCode::Char('q'));
        let Some(Overlay::Quit(confirm)) = app.overlays.last() else {
            panic!("quit asks first");
        };
        assert!(confirm.target.contains("Merging PR #4"));
        // Keys held or queued while it opened are ignored.
        press(&mut app, KeyCode::Char('y'));
        assert!(!app.quit);
        std::thread::sleep(tuikit::Confirm::GUARD);
        press(&mut app, KeyCode::Enter);
        assert!(!app.quit && app.overlays.is_empty(), "Enter takes Cancel");
        press(&mut app, KeyCode::Char('q'));
        std::thread::sleep(tuikit::Confirm::GUARD);
        press(&mut app, KeyCode::Char('y'));
        assert!(app.quit);
    }
}
