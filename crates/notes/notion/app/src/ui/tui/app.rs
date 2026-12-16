//! Top-level state: key routing, one queue of Notion requests and the panels' targets.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::text::Line;
use serde_json::Value;
use tuikit::{
    Binding, Confirm, Message, NavKeys, NavStep, PINNED, ScrollPopup, Status, next_match,
    smart_contains,
};
use whichkey::{Outcome as WkOutcome, WhichKey};

use crate::ui::tui::features::capture::{self, Capture};
use crate::ui::tui::features::items::{
    self, Condition, Container, Filter, Item, Items, needs_value, operators,
};
use crate::ui::tui::features::page::{self, Page, Target};
use crate::ui::tui::features::places::{Places, Row as PlaceRow};
use crate::ui::tui::shared::clip;
use crate::ui::tui::shared::config::{self, Ref, State};
use crate::ui::tui::shared::form::{Field, Form, Outcome as FormOutcome};
use crate::ui::tui::shared::input::LineInput;
use crate::ui::tui::shared::leader::{Def, act, group, keymap, palette_label};
use crate::ui::tui::shared::notion::{ApiResult, Client};
use crate::ui::tui::shared::palette::{Outcome as PaletteOutcome, Palette};

const NONE: &str = "(none)";

/// Keys that work in every panel; help lists them under the keys of the context.
const GLOBAL_KEYS: &[Binding] = &[
    Binding::new("j/k gg/G Ctrl+u/d", "move"),
    Binding::new("Tab h/l 1-3", "change panel"),
    Binding::new("Enter", "open data source/page/child, expand toggle"),
    Binding::new("-", "parent container in [2]"),
    Binding::new("Esc Ctrl+o", "dismiss error, clear find, back in [3]"),
    Binding::new("/ n/N", "find in loaded rows, next/previous match"),
    Binding::new("a", "new item in the data source shown in [2]"),
    Binding::new("x", "toggle to-do or the only checkbox (asks first)"),
    Binding::new("p", "pin / unpin the page or data source"),
    Binding::new("F r", "filters, refresh"),
    Binding::new("o y", "open in browser, yank URL"),
    Binding::new("q", "close the open page, then quit"),
];
const PREVIEW_DELAY: Duration = Duration::from_millis(150);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Palette,
    SearchWorkspace,
    GoInbox,
    GoPinned,
    GoRecent,
    Parent,
    Children,
    NewInbox,
    Add,
    Toggle,
    Pin,
    Refresh,
    Find,
    Filters,
    SetInbox,
    OpenWeb,
    Yank,
    Help,
    Quit,
}

pub fn leader() -> Vec<Def<Action>> {
    vec![
        act(" ", "Actions", Action::Palette),
        act("s", "Search workspace", Action::SearchWorkspace).also("find page server"),
        group("g", "Go"),
        act("gi", "Inbox", Action::GoInbox),
        act("gp", "Pinned", Action::GoPinned),
        act("gr", "Recent", Action::GoRecent),
        act("gu", "Parent", Action::Parent).also("up -"),
        act("gc", "Child pages in [2]", Action::Children).also("subpages list children"),
        group("n", "New"),
        act("ni", "Inbox item", Action::NewInbox).also("capture note task todo"),
        act("na", "Item in this data source", Action::Add).also("add task row"),
        act("x", "Toggle to-do / checkbox", Action::Toggle).also("check done task todo"),
        act("p", "Pin / unpin page", Action::Pin).also("favorite"),
        act("r", "Refresh", Action::Refresh),
        act("f", "Find", Action::Find).also("search /"),
        act("F", "Filters", Action::Filters).also("query sort database"),
        act(",", "Use this data source as Inbox", Action::SetInbox).also("settings inbox capture"),
        act("o", "Open web", Action::OpenWeb).also("browser notion"),
        act("y", "Yank URL", Action::Yank).also("copy link"),
        act("?", "Help", Action::Help),
        act("q", "Close / quit", Action::Quit).also("exit"),
    ]
}

pub enum Msg {
    Items {
        seq: u64,
        append: bool,
        schema: Option<Value>,
        res: ApiResult<(Vec<Item>, Option<String>)>,
    },
    Blocks {
        seq: u64,
        parent: Option<String>,
        append: bool,
        res: ApiResult<(Vec<Value>, Option<String>)>,
    },
    PageObject {
        seq: u64,
        res: ApiResult<Value>,
    },
    Database {
        res: ApiResult<Ref>,
    },
    CaptureSchema {
        target: Ref,
        res: ApiResult<Value>,
    },
    Created {
        open: bool,
        res: ApiResult<Value>,
    },
    Toggled {
        id: String,
        res: ApiResult<(bool, String)>,
    },
    PropToggled {
        id: String,
        res: ApiResult<Value>,
    },
}

type Job = Box<dyn FnOnce(&Client) -> Msg + Send>;

pub enum Effect {
    Quit,
}

pub struct SearchInput {
    pub panel: usize,
    pub input: LineInput,
    previous: (String, usize),
}

enum FormKind {
    Capture(Capture),
    Filters,
}

pub struct App {
    pub text_area: std::cell::Cell<ratatui::layout::Rect>,
    jobs: Sender<Job>,
    pub rx: Receiver<Msg>,
    pub token_source: &'static str,
    pub state: State,
    seq: u64,
    pub focus: usize,
    pub places: Places,
    pub items: Items,
    pub page: Option<Page>,
    history: Vec<Page>,
    preview_due: Option<(Instant, String)>,
    nav: NavKeys,
    pub wk: WhichKey<Action>,
    defs: Vec<Def<Action>>,
    pub palette: Option<Palette<Action>>,
    pub form: Option<Form>,
    form_kind: Option<FormKind>,
    filter_props: [String; 2],
    submitting: bool,
    pub capture_only: bool,
    /// Set when `--capture` has created its page.
    pub quit: bool,
    pub help: Option<ScrollPopup>,
    pub server_search: Option<LineInput>,
    pub search: [String; 3],
    pub search_input: Option<SearchInput>,
    /// Errors stay until Esc; other messages expire after `Message::TTL`.
    pub message: Option<Message>,
    /// A Notion write waiting for `Confirm`; the job runs on yes.
    pub confirm: Option<(Confirm, Job)>,
}

impl App {
    pub fn new(token: String, token_source: &'static str, state: State) -> anyhow::Result<Self> {
        let client = Client::new(token)?;
        let (jobs, queue) = channel::<Job>();
        let (tx, rx) = channel();
        // One worker, so requests reach Notion one at a time and a 429 pauses all of them.
        std::thread::spawn(move || {
            for job in queue {
                if tx.send(job(&client)).is_err() {
                    break;
                }
            }
        });
        let defs = leader();
        Ok(Self {
            text_area: Default::default(),
            jobs,
            rx,
            token_source,
            state,
            seq: 0,
            focus: 0,
            places: Places::default(),
            items: Items::default(),
            page: None,
            history: Vec::new(),
            preview_due: None,
            nav: NavKeys::default(),
            wk: WhichKey::new(keymap(&defs)),
            defs,
            palette: None,
            form: None,
            form_kind: None,
            filter_props: Default::default(),
            submitting: false,
            capture_only: false,
            quit: false,
            help: None,
            server_search: None,
            search: Default::default(),
            search_input: None,
            message: None,
            confirm: None,
        })
    }

    fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    fn spawn(&self, job: impl FnOnce(&Client) -> Msg + Send + 'static) {
        let _ = self.jobs.send(Box::new(job));
    }

    pub fn say(&mut self, text: impl Into<String>, status: Status) {
        self.message = Some(Message::new(status, text));
    }

    fn save_state(&mut self) {
        if let Err(e) = config::save(&self.state) {
            self.say(format!("Could not save state: {e}"), Status::Error);
        }
    }

    // ---- containers ------------------------------------------------------

    fn open_container(&mut self, container: Container, push: bool) {
        if push {
            if let Some(current) = self.items.container.take() {
                self.items.stack.push((
                    current,
                    self.items.cursor.index,
                    std::mem::take(&mut self.items.filter),
                ));
            }
        } else {
            self.items.stack.clear();
        }
        if let Container::DataSource(r) = &container {
            self.state.visit(r.clone());
            self.save_state();
        }
        self.items.container = Some(container);
        self.items.items.clear();
        self.items.next = None;
        self.items.schema = None;
        self.items.filter = Filter::default();
        self.items.cursor.reset();
        self.search[1].clear();
        self.load_items(false);
        self.focus = 1;
    }

    fn parent(&mut self) {
        match self.items.stack.pop() {
            Some((container, cursor, filter)) => {
                self.items.container = Some(container);
                self.items.filter = filter;
                self.items.items.clear();
                self.items.schema = None;
                self.items.cursor.index = cursor;
                self.load_items(false);
                self.focus = 1;
            }
            None => {
                self.say("Already at top", Status::Idle);
                self.focus = 0;
            }
        }
    }

    fn load_items(&mut self, append: bool) {
        let Some(container) = self.items.container.clone() else {
            return;
        };
        let cursor = if append {
            self.items.next.clone()
        } else {
            None
        };
        if append && cursor.is_none() {
            return;
        }
        let filter = match self.items.filter.to_json() {
            Ok(f) => f,
            Err(e) => return self.say(e, Status::Error),
        };
        let seq = self.next_seq();
        self.items.seq = seq;
        self.items.loading = true;
        let want_schema = !append && self.items.schema.is_none();
        self.spawn(move |c| {
            let (schema, res) = items::load(c, container, cursor, filter, want_schema);
            Msg::Items {
                seq,
                append,
                schema,
                res,
            }
        });
    }

    // ---- page ------------------------------------------------------------

    fn schedule_preview(&mut self) {
        match self.items.current() {
            Some(item) => {
                self.preview_due = Some((Instant::now() + PREVIEW_DELAY, item.id.clone()))
            }
            None => {
                self.preview_due = None;
                self.page = None;
            }
        }
    }

    /// Load the preview once the cursor has rested on a row; fast `j/k` sends nothing.
    pub fn tick(&mut self) {
        self.message.take_if(|m| m.expired(Instant::now()));
        let Some((due, id)) = self.preview_due.clone() else {
            return;
        };
        if Instant::now() < due {
            return;
        }
        self.preview_due = None;
        let Some(item) = self.items.current().filter(|i| i.id == id).cloned() else {
            return;
        };
        self.history.clear();
        if item.data_source || item.database {
            let mut page = Page::new(
                item.id.clone(),
                item.title.clone(),
                item.url.clone(),
                &Value::Null,
                0,
            );
            page.loading = false;
            page.props = "Data source · [Enter] Open its rows in [2]".into();
            self.page = Some(page);
        } else {
            self.open_page(&item, false);
        }
    }

    fn open_page(&mut self, item: &Item, blocks_mode: bool) {
        let seq = self.next_seq();
        let mut page = Page::new(
            item.id.clone(),
            item.title.clone(),
            item.url.clone(),
            &item.object,
            seq,
        );
        page.blocks_mode = blocks_mode;
        self.page = Some(page);
        self.load_blocks(None, false);
        if item.object.is_null() {
            let id = item.id.clone();
            self.spawn(move |c| Msg::PageObject {
                seq,
                res: page::get(c, &id),
            });
        }
        if blocks_mode {
            self.state.visit(item.as_ref());
            self.save_state();
            self.focus = 2;
        }
    }

    fn load_blocks(&mut self, parent: Option<String>, append: bool) {
        let Some(page) = self.page.as_mut() else {
            return;
        };
        let cursor = if append { page.next.clone() } else { None };
        let (seq, id) = (page.seq, parent.clone().unwrap_or_else(|| page.id.clone()));
        page.loading = true;
        self.spawn(move |c| {
            let res = page::children(c, &id, cursor);
            Msg::Blocks {
                seq,
                parent,
                append,
                res,
            }
        });
    }

    fn resolve_database(&mut self, id: String, title: String) {
        self.say("Opening database…", Status::Idle);
        self.spawn(move |c| Msg::Database {
            res: items::resolve_database(c, &id, &title),
        });
    }

    pub fn receive(&mut self, msg: Msg) {
        match msg {
            Msg::Items {
                seq,
                append,
                schema,
                res,
            } if seq == self.items.seq => {
                self.items.loading = false;
                if schema.is_some() {
                    self.items.schema = schema;
                }
                match res {
                    Ok((items, next)) => {
                        self.items.error = None;
                        self.items.set(items, next, append);
                        self.schedule_preview();
                    }
                    Err(e) => self.items.error = Some(e.to_string()),
                }
            }
            Msg::Items { .. } => {}
            Msg::Blocks {
                seq,
                parent,
                append,
                res,
            } => {
                let Some(page) = self.page.as_mut().filter(|p| p.seq == seq) else {
                    return;
                };
                page.loading = false;
                match (res, parent) {
                    (Ok((blocks, next)), None) => page.set_blocks(blocks, next, append),
                    // shortcut: nested children load their first 100 blocks only.
                    (Ok((blocks, _)), Some(parent)) => page.insert_children(&parent, blocks),
                    (Err(e), _) => page.error = Some(e.to_string()),
                }
            }
            Msg::PageObject { seq, res } => {
                let Some(page) = self.page.as_mut().filter(|p| p.seq == seq) else {
                    return;
                };
                if let Ok(object) = res {
                    page.props = crate::ui::tui::features::page::props_line(&object);
                    page.url = object["url"].as_str().unwrap_or_default().to_owned();
                }
            }
            Msg::Database { res } => match res {
                Ok(r) => self.open_container(Container::DataSource(r), true),
                Err(e) => self.say(e.to_string(), Status::Error),
            },
            Msg::CaptureSchema { target, res } => match res {
                Ok(ds) => {
                    let draft = self.state.capture_drafts.get(&target.id).cloned();
                    let (mut form, capture) = capture::form(&ds["properties"], target);
                    if let Some(draft) = draft {
                        form.fill(&draft);
                        form.note = format!(
                            "Your unsaved draft is back · [Cancel] discards it{}",
                            if form.note.is_empty() {
                                String::new()
                            } else {
                                format!("\n{}", form.note)
                            }
                        );
                    }
                    self.form = Some(form);
                    self.form_kind = Some(FormKind::Capture(capture));
                }
                Err(e) => self.say(e.to_string(), Status::Error),
            },
            Msg::Created { open, res } => {
                self.submitting = false;
                match res {
                    Ok(page) => {
                        let (id, target) = match &self.form_kind {
                            Some(FormKind::Capture(c)) => {
                                (c.target.id.clone(), c.target.title.clone())
                            }
                            _ => Default::default(),
                        };
                        self.drop_capture_draft(&id);
                        self.form = None;
                        self.form_kind = None;
                        let item = Item::from_object(page);
                        self.say(
                            format!("Created \"{}\" in {target}", item.title),
                            Status::Done,
                        );
                        self.quit = self.capture_only;
                        if matches!(&self.items.container, Some(Container::DataSource(r)) if r.title == target)
                        {
                            self.load_items(false);
                        }
                        if open {
                            self.open_page(&item, true);
                        }
                    }
                    // The form stays open with everything typed, so nothing is lost.
                    Err(e) => match self.form.as_mut() {
                        Some(form) => form.error = Some(e.to_string()),
                        None => self.say(e.to_string(), Status::Error),
                    },
                }
            }
            Msg::Toggled { id, res } => match res {
                Ok((checked, edited)) => {
                    if let Some(page) = self.page.as_mut() {
                        page.set_checked(&id, checked, edited);
                    }
                    self.say(
                        if checked {
                            "Checked · x to undo"
                        } else {
                            "Unchecked · x to undo"
                        },
                        Status::Done,
                    );
                }
                Err(e) => self.say(e.to_string(), Status::Error),
            },
            Msg::PropToggled { id, res } => match res {
                Ok(object) => {
                    if let Some(item) = self.items.items.iter_mut().find(|i| i.id == id) {
                        item.object = object;
                    }
                    if !self.items.filter.conditions.is_empty() {
                        self.items.stale.push(id);
                    }
                    self.say("Updated · x to undo", Status::Done);
                }
                Err(e) => self.say(e.to_string(), Status::Error),
            },
        }
    }

    // ---- keys ------------------------------------------------------------

    pub fn key(&mut self, key: KeyEvent, fits: bool) -> Option<Effect> {
        if !fits {
            return (key.code == KeyCode::Char('q')).then_some(Effect::Quit);
        }
        if let Some((confirm, _)) = self.confirm.as_mut() {
            match confirm.key(key) {
                Some(true) => {
                    let (_, job) = self.confirm.take().expect("open");
                    let _ = self.jobs.send(job);
                    self.say("Saving to Notion…", Status::Loading);
                }
                Some(false) => {
                    self.confirm = None;
                    self.say("Cancelled · nothing changed", Status::Idle);
                }
                None => {}
            }
            return None;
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
            return self.form_key(key);
        }
        if let Some(input) = self.server_search.as_mut() {
            match key.code {
                KeyCode::Esc => self.server_search = None,
                KeyCode::Enter => {
                    let query = input.text.trim().to_owned();
                    self.server_search = None;
                    self.open_container(Container::Search(query), false);
                }
                _ => {
                    input.key(key);
                }
            }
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
                    WkOutcome::Unknown => self.say("Unknown key", Status::Idle),
                    _ => {}
                },
                _ => self.wk.cancel(),
            }
            return None;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            self.say(
                "Ctrl+c does not quit; q closes, Esc goes back",
                Status::Idle,
            );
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
            NavStep::Other if was_pending && !matches!(key.code, KeyCode::Esc | KeyCode::Tab) => {
                return None;
            } // a pending g only cancels
            NavStep::Other => {}
        }
        match key.code {
            KeyCode::Char(' ') => self.wk.open(),
            KeyCode::Char('?') => return self.run(Action::Help),
            KeyCode::Char('q') => return self.run(Action::Quit),
            KeyCode::Esc => {
                if self
                    .message
                    .as_ref()
                    .is_some_and(|m| m.status == Status::Error)
                {
                    self.message = None; // Esc acknowledges an error first
                } else if !self.search[self.focus].is_empty() {
                    self.search[self.focus].clear();
                } else if self.focus == 2 {
                    self.back();
                }
            }
            KeyCode::Tab => self.focus = (self.focus + 1) % 3,
            KeyCode::BackTab => self.focus = (self.focus + 2) % 3,
            KeyCode::Char('l') | KeyCode::Right => self.focus = (self.focus + 1).min(2),
            KeyCode::Char('h') | KeyCode::Left => self.focus = self.focus.saturating_sub(1),
            KeyCode::Char(c @ '1'..='3') => {
                self.focus = panels::index_for_key(c, 3).unwrap_or(self.focus)
            }
            KeyCode::Char('-') if self.focus == 1 => self.parent(),
            KeyCode::Char('/') => return self.run(Action::Find),
            KeyCode::Char('n') => self.jump_match(false),
            KeyCode::Char('N') => self.jump_match(true),
            KeyCode::Char('F') => return self.run(Action::Filters),
            KeyCode::Char('r') => return self.run(Action::Refresh),
            KeyCode::Char('a') => return self.run(Action::Add),
            KeyCode::Char('x') => return self.run(Action::Toggle),
            KeyCode::Char('o') => return self.run(Action::OpenWeb),
            KeyCode::Char('y') => return self.run(Action::Yank),
            KeyCode::Char('p') => return self.run(Action::Pin),
            KeyCode::Enter => self.enter(),
            _ => {}
        }
        None
    }

    fn move_cursor(&mut self, nav: tuikit::Nav) {
        match self.focus {
            0 => {
                let rows = Places::rows(&self.state);
                let before = self.places.cursor.index;
                self.places.cursor.nav(nav, rows.len());
                // Headers are labels, not stops: keep going the way the cursor moved.
                let i = self.places.cursor.index;
                let stop = |i: &usize| !matches!(rows[*i], PlaceRow::Header(_));
                if !stop(&i) {
                    let found = if i >= before {
                        (i..rows.len())
                            .find(stop)
                            .or_else(|| (0..i).rev().find(stop))
                    } else {
                        (0..i)
                            .rev()
                            .find(stop)
                            .or_else(|| (i..rows.len()).find(stop))
                    };
                    self.places.cursor.index = found.unwrap_or(i);
                }
            }
            1 => {
                let len = self.items.len();
                let before = self.items.cursor.index;
                self.items.cursor.nav(nav, len);
                if self.items.cursor.index != before {
                    self.schedule_preview();
                }
            }
            _ => {
                if let Some(page) = self.page.as_mut() {
                    page.nav(nav);
                }
            }
        }
    }

    /// Back in [3]: previous page first, then leave blocks mode for the list.
    fn back(&mut self) {
        if let Some(previous) = self.history.pop() {
            self.page = Some(previous);
            return;
        }
        if let Some(page) = self.page.as_mut().filter(|p| p.blocks_mode) {
            page.blocks_mode = false;
            page.cursor.reset();
        }
        self.search[2].clear();
        self.focus = 1;
    }

    fn enter(&mut self) {
        match self.focus {
            0 => match Places::rows(&self.state)
                .get(self.places.cursor.index)
                .cloned()
            {
                Some(PlaceRow::Search) => self.server_search = Some(LineInput::default()),
                Some(PlaceRow::Inbox) => {
                    let _ = self.run(Action::GoInbox);
                }
                Some(PlaceRow::Workspace) => self.open_container(Container::Workspace, false),
                Some(PlaceRow::DataSources) => self.open_container(Container::DataSources, false),
                Some(PlaceRow::Saved(r)) if r.data_source => {
                    self.open_container(Container::DataSource(r), false)
                }
                Some(PlaceRow::Saved(r)) => {
                    let item = Item {
                        id: r.id,
                        title: r.title,
                        data_source: false,
                        database: false,
                        url: String::new(),
                        object: Value::Null,
                    };
                    self.open_page(&item, true);
                }
                Some(PlaceRow::Header(_)) | None => {}
            },
            1 => {
                if self.items.on_more_row() {
                    return self.load_items(true);
                }
                let Some(item) = self.items.current().cloned() else {
                    return;
                };
                if item.data_source {
                    self.open_container(Container::DataSource(item.as_ref()), true);
                } else if item.database {
                    self.resolve_database(item.id, item.title);
                } else if self
                    .page
                    .as_ref()
                    .is_some_and(|p| p.id == item.id && p.seq != 0)
                {
                    let page = self.page.as_mut().expect("checked");
                    page.blocks_mode = true;
                    page.snap();
                    self.state.visit(item.as_ref());
                    self.save_state();
                    self.focus = 2;
                } else {
                    self.open_page(&item, true);
                }
            }
            _ => self.enter_page(),
        }
    }

    fn enter_page(&mut self) {
        let Some(page) = self.page.as_mut() else {
            return;
        };
        if !page.blocks_mode {
            page.blocks_mode = true;
            page.snap();
            return;
        }
        match page.current() {
            Target::More => self.load_blocks(None, true),
            Target::Block(i) => {
                let block = page.blocks[i].clone();
                if let Some((id, database)) = block.link {
                    let title = block.text.trim_start_matches("> ").to_owned();
                    if database {
                        self.resolve_database(id, title);
                    } else {
                        let item = Item {
                            id,
                            title,
                            data_source: false,
                            database: false,
                            url: String::new(),
                            object: Value::Null,
                        };
                        if let Some(current) = self.page.take() {
                            self.history.push(current);
                        }
                        self.open_page(&item, true);
                    }
                } else if block.has_children && block.expanded {
                    page.collapse(i);
                } else if block.has_children {
                    self.load_blocks(Some(block.id), false);
                } else if let Some(url) = block.url {
                    self.open(&url);
                }
            }
            Target::None => {}
        }
    }

    // ---- actions ---------------------------------------------------------

    fn current_ref(&self) -> Option<Ref> {
        match self.focus {
            0 => match Places::rows(&self.state).get(self.places.cursor.index) {
                Some(PlaceRow::Saved(r)) => Some(r.clone()),
                _ => None,
            },
            1 => self.items.current().map(Item::as_ref),
            _ => self.page.as_ref().map(|p| Ref {
                id: p.id.clone(),
                title: p.title.clone(),
                data_source: false,
            }),
        }
    }

    fn current_url(&self) -> Option<String> {
        match (self.focus, self.page.as_ref()) {
            (2, Some(page)) => match page.block().filter(|_| page.blocks_mode) {
                Some(b) if b.url.is_some() => b.url.clone(),
                Some(b) if !page.url.is_empty() => {
                    Some(format!("{}#{}", page.url, b.id.replace('-', "")))
                }
                _ => Some(page.url.clone()),
            },
            (1, _) => self.items.current().map(|i| i.url.clone()),
            _ => None,
        }
        .filter(|u| !u.is_empty())
    }

    fn open(&mut self, url: &str) {
        if clip::open_url(url) {
            self.say(format!("Opened {url}"), Status::Done);
        } else {
            self.say(format!("Could not open browser: {url}"), Status::Error);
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
            Action::SearchWorkspace => self.server_search = Some(LineInput::default()),
            Action::GoInbox => match self.state.inbox.clone() {
                Some(inbox) => self.open_container(Container::DataSource(inbox), false),
                None => self.say(
                    "Inbox not set: open a data source and press Space ,",
                    Status::Idle,
                ),
            },
            Action::GoPinned | Action::GoRecent => {
                self.places.cursor.index = Places::header_index(
                    &self.state,
                    if action == Action::GoPinned {
                        "Pinned"
                    } else {
                        "Recent"
                    },
                );
                self.focus = 0;
            }
            Action::Parent => self.parent(),
            Action::Children => match self.current_ref().filter(|r| !r.data_source) {
                Some(r) => self.open_container(Container::Children(r), true),
                None => self.say("Move to a page first", Status::Idle),
            },
            Action::NewInbox => match self.state.inbox.clone() {
                Some(inbox) => self.start_capture(inbox),
                None => self.say(
                    "Inbox not set: open a data source and press Space ,",
                    Status::Idle,
                ),
            },
            Action::Add => match &self.items.container {
                Some(Container::DataSource(r)) if self.focus != 2 => self.start_capture(r.clone()),
                _ => self.say(
                    "[a]dd needs a data source in [2]; Space n i adds to Inbox",
                    Status::Idle,
                ),
            },
            Action::Toggle => self.toggle(),
            Action::Pin => match self.current_ref() {
                Some(r) => {
                    let title = r.title.clone();
                    let pinned = self.state.toggle_pin(r);
                    self.save_state();
                    self.say(
                        format!("{} {title}", if pinned { "Pinned" } else { "Unpinned" }),
                        Status::Done,
                    );
                }
                None => self.say("Nothing to pin here", Status::Idle),
            },
            Action::Refresh => match self.focus {
                2 => {
                    let seq = self.next_seq();
                    if let Some(page) = self.page.as_mut() {
                        page.seq = seq;
                    }
                    self.load_blocks(None, false);
                }
                _ => self.load_items(false),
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
            Action::Filters => self.open_filters(),
            Action::SetInbox => match &self.items.container {
                Some(Container::DataSource(r)) => {
                    let title = r.title.clone();
                    self.state.inbox = Some(r.clone());
                    self.save_state();
                    self.say(format!("Inbox is now {title}"), Status::Done);
                }
                _ => self.say("Open a data source in [2] first", Status::Idle),
            },
            Action::OpenWeb => match self.current_url() {
                Some(url) => self.open(&url),
                None => self.say("No URL here", Status::Idle),
            },
            Action::Yank => match self.current_url() {
                Some(url) if clip::copy(&url) => self.say(format!("Copied {url}"), Status::Done),
                Some(url) => self.say(
                    format!("No clipboard; select manually: {url}"),
                    Status::Error,
                ),
                None => self.say("No URL here", Status::Idle),
            },
            Action::Help => self.help = Some(ScrollPopup::default()),
            Action::Quit => {
                if self.focus == 2 && self.page.as_ref().is_some_and(|p| p.blocks_mode) {
                    self.back();
                } else {
                    return Some(Effect::Quit);
                }
            }
        }
        None
    }

    pub fn start_capture(&mut self, target: Ref) {
        self.say(format!("Loading {}…", target.title), Status::Idle);
        self.spawn(move |c| {
            let res = capture::data_source(c, &target.id);
            Msg::CaptureSchema { target, res }
        });
    }

    /// Checks Notion's last edit first, so a stale screen never overwrites someone's change.
    fn toggle(&mut self) {
        if self.focus == 2 {
            let Some(block) = self
                .page
                .as_ref()
                .filter(|p| p.blocks_mode)
                .and_then(Page::block)
                .cloned()
            else {
                return;
            };
            let Some(checked) = block.checked else {
                return self.say("x toggles to-do blocks", Status::Idle);
            };
            let page = self.page.as_ref().map_or("", |p| p.title.as_str());
            let confirm = Confirm::new(
                if checked {
                    "Uncheck to-do?"
                } else {
                    "Check to-do?"
                },
                format!("{} · in {page}", block.text.trim()),
                format!(
                    "writes to Notion: {} · x again undoes it",
                    check_change(checked)
                ),
            );
            self.confirm = Some((
                confirm,
                Box::new(move |c: &Client| {
                    let res = page::toggle_todo(c, &block.id, &block.last_edited, checked);
                    Msg::Toggled { id: block.id, res }
                }),
            ));
            return;
        }
        let columns = self.items.checkbox_columns();
        let Some(item) = self.items.current().cloned().filter(|_| self.focus == 1) else {
            return;
        };
        if columns.len() != 1 {
            return self.say(
                format!(
                    "x needs exactly one checkbox property here ({} found)",
                    columns.len()
                ),
                Status::Idle,
            );
        }
        let name = columns[0].clone();
        let checked = item.object["properties"][name.as_str()]["checkbox"] == true;
        let edited = item.object["last_edited_time"].clone();
        let confirm = Confirm::new(
            format!("{} {name}?", if checked { "Uncheck" } else { "Check" }),
            item.title.clone(),
            format!(
                "writes to Notion: {name} {} · x again undoes it",
                check_change(checked)
            ),
        );
        self.confirm = Some((
            confirm,
            Box::new(move |c: &Client| {
                let res = items::toggle_checkbox(c, &item.id, &name, checked, &edited);
                Msg::PropToggled { id: item.id, res }
            }),
        ));
    }

    // ---- forms -----------------------------------------------------------

    fn open_filters(&mut self) {
        let Some(schema) = self
            .items
            .schema
            .as_ref()
            .filter(|_| matches!(self.items.container, Some(Container::DataSource(_))))
        else {
            return self.say("Filters work on a data source in [2]", Status::Idle);
        };
        let names: Vec<String> = std::iter::once(NONE.to_owned())
            .chain(
                schema
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(n, _)| n.clone()),
            )
            .collect();
        let f = &self.items.filter;
        let cond = |i: usize| f.conditions.get(i).cloned().unwrap_or_default();
        let (c1, c2) = (cond(0), cond(1));
        let prop = |c: &Condition| {
            if c.property.is_empty() {
                NONE.to_owned()
            } else {
                c.property.clone()
            }
        };
        let fields = vec![
            Field::choice("Property", names.clone(), &prop(&c1)),
            Field::choice("Operator", self.ops_for(&prop(&c1)), &c1.op),
            Field::text("Value", c1.value.clone()),
            Field::choice(
                "Join",
                vec!["and".into(), "or".into()],
                if f.or { "or" } else { "and" },
            ),
            Field::choice("Property 2", names.clone(), &prop(&c2)),
            Field::choice("Operator 2", self.ops_for(&prop(&c2)), &c2.op),
            Field::text("Value 2", c2.value.clone()),
            Field::choice("Sort by", names, f.sort.as_ref().map_or(NONE, |(p, _)| p)),
            Field::choice(
                "Direction",
                vec!["ascending".into(), "descending".into()],
                if f.sort.as_ref().is_some_and(|(_, a)| !a) {
                    "descending"
                } else {
                    "ascending"
                },
            ),
        ];
        let target = self
            .items
            .container
            .as_ref()
            .map(Container::label)
            .unwrap_or_default();
        // Templates belong to one data source: property names differ between databases.
        let saved = self
            .template_scope()
            .and_then(|id| self.state.filter_templates.get(&id).cloned())
            .unwrap_or_default();
        let mut form = Form::new("Filters", target, fields, vec!["Cancel", "Clear", "Apply"])
            .with_templates(saved);
        form.note = format!("Now: {}", self.items.filter.describe());
        self.filter_props = [prop(&c1), prop(&c2)];
        self.form = Some(form);
        self.form_kind = Some(FormKind::Filters);
    }

    fn drop_capture_draft(&mut self, id: &str) {
        if self.state.capture_drafts.remove(id).is_some() {
            self.save_state();
        }
    }

    fn template_scope(&self) -> Option<String> {
        match &self.items.container {
            Some(Container::DataSource(r)) => Some(r.id.clone()),
            _ => None,
        }
    }

    fn kind_of(&self, property: &str) -> String {
        self.items
            .schema
            .as_ref()
            .and_then(|s| s[property]["type"].as_str())
            .unwrap_or_default()
            .to_owned()
    }

    fn ops_for(&self, property: &str) -> Vec<String> {
        if property == NONE {
            return vec![NONE.into()];
        }
        operators(&self.kind_of(property))
            .iter()
            .map(|o| o.to_string())
            .collect()
    }

    fn filter_from_form(&self, form: &Form) -> Filter {
        let mut conditions = Vec::new();
        for (p, o, v) in [(0, 1, 2), (4, 5, 6)] {
            let property = form.value(p);
            if property != NONE {
                let op = form.value(o);
                conditions.push(Condition {
                    kind: self.kind_of(&property),
                    property,
                    value: if needs_value(&op) {
                        form.value(v)
                    } else {
                        String::new()
                    },
                    op,
                });
            }
        }
        let sort = (form.value(7) != NONE).then(|| (form.value(7), form.value(8) == "ascending"));
        Filter {
            conditions,
            or: form.value(3) == "or",
            sort,
        }
    }

    fn form_key(&mut self, key: KeyEvent) -> Option<Effect> {
        let outcome = self.form.as_mut()?.key(key);
        let close = |app: &mut Self| {
            app.form = None;
            app.form_kind = None;
            app.capture_only.then_some(Effect::Quit)
        };
        match (outcome, &self.form_kind) {
            // Esc closes at once; what was typed comes back with the next capture there.
            (FormOutcome::Close, Some(FormKind::Capture(c))) => {
                let id = c.target.id.clone();
                let form = self.form.as_ref()?;
                if form.dirty() {
                    let values = form.values();
                    self.state.capture_drafts.insert(id, values);
                    self.save_state();
                    self.say(
                        "Draft kept · it comes back when you add here again",
                        Status::Idle,
                    );
                }
                close(self)
            }
            (FormOutcome::Button("Cancel"), Some(FormKind::Capture(c))) => {
                self.drop_capture_draft(&c.target.id.clone());
                close(self)
            }
            (FormOutcome::Keep, Some(FormKind::Filters)) => {
                // Operators depend on the property type, so refresh them when a property changes.
                for (slot, (p, o)) in [(0, 1), (4, 5)].into_iter().enumerate() {
                    let property = self.form.as_ref()?.value(p);
                    if property != self.filter_props[slot] {
                        let ops = self.ops_for(&property);
                        // Keep the operator when the new property offers it (a template sets both).
                        let field = self.form.as_mut()?.field_mut(o)?;
                        let current = field.value();
                        *field = Field::choice(field.label.clone(), ops, &current);
                        self.filter_props[slot] = property;
                    }
                }
                None
            }
            (FormOutcome::Templates, _) => {
                let (Some(id), Some(form)) = (self.template_scope(), self.form.as_ref()) else {
                    return None;
                };
                let templates = form.templates().cloned().unwrap_or_default();
                self.state.filter_templates.insert(id, templates);
                self.save_state();
                None
            }
            (FormOutcome::Keep, _) => None,
            (FormOutcome::Close | FormOutcome::Button("Cancel"), _) => close(self),
            (FormOutcome::Button("Clear"), Some(FormKind::Filters)) => {
                close(self);
                self.items.filter = Filter::default();
                self.load_items(false);
                None
            }
            (FormOutcome::Button(_), Some(FormKind::Filters)) => {
                let filter = self.filter_from_form(self.form.as_ref()?);
                if let Err(e) = filter.to_json() {
                    self.form.as_mut()?.error = Some(e);
                    return None;
                }
                close(self);
                self.items.filter = filter;
                self.items.cursor.reset();
                self.load_items(false);
                self.focus = 1;
                None
            }
            (FormOutcome::Button(button), Some(FormKind::Capture(capture))) => {
                if self.submitting {
                    return None; // one Create at a time; a repeated Enter never makes a duplicate page
                }
                let form = self.form.as_mut()?;
                match capture.payload(|i| form.value(i)) {
                    Ok(body) => {
                        form.error = None;
                        self.submitting = true;
                        let open = button == "Create and open" && !self.capture_only;
                        self.say("Creating…", Status::Idle);
                        self.spawn(move |c| Msg::Created {
                            open,
                            res: capture::create(c, &body),
                        });
                    }
                    Err(e) => form.error = Some(e),
                }
                None
            }
            (FormOutcome::Button(_), None) => close(self),
        }
    }

    // ---- search ----------------------------------------------------------

    pub fn panel_rows(&self, panel: usize) -> Vec<String> {
        match panel {
            0 => Places::rows(&self.state)
                .iter()
                .map(|r| Places::text(r, &self.state))
                .collect(),
            1 => (0..self.items.len())
                .map(|i| self.items.row_text(i, 200))
                .collect(),
            _ => self
                .page
                .as_ref()
                .map(|p| p.rows().into_iter().map(|r| r.text).collect())
                .unwrap_or_default(),
        }
    }

    fn panel_cursor(&self, panel: usize) -> usize {
        match panel {
            0 => self.places.cursor.index,
            1 => self.items.cursor.index,
            _ => self.page.as_ref().map_or(0, |p| p.cursor.index),
        }
    }

    fn set_panel_cursor(&mut self, panel: usize, index: usize) {
        match panel {
            0 => self.places.cursor.index = index,
            1 => {
                self.items.cursor.index = index;
                self.schedule_preview();
            }
            _ => {
                if let Some(p) = self.page.as_mut() {
                    p.cursor.index = index;
                }
            }
        }
    }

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
                let (previous, cursor) = search.previous.clone();
                self.search_input = None;
                let rows = self.panel_rows(panel);
                if !query.is_empty() && !rows.iter().any(|r| smart_contains(r, &query)) {
                    self.say(format!("0 matches in {} loaded", rows.len()), Status::Idle);
                    self.search[panel] = previous;
                    self.set_panel_cursor(panel, cursor);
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

    fn jump_match(&mut self, backwards: bool) {
        let panel = self.focus;
        let query = self.search[panel].clone();
        if query.is_empty() {
            return self.say("No search: press /", Status::Idle);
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
                    self.say("Wrapped", Status::Idle);
                }
            }
            None => self.say(format!("0 matches in {} loaded", rows.len()), Status::Idle),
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

    pub fn cursor_label(&self) -> String {
        match self.focus {
            0 => Places::rows(&self.state)
                .get(self.places.cursor.index)
                .map(|r| Places::text(r, &self.state).trim().to_owned())
                .unwrap_or_default(),
            1 => self
                .items
                .current()
                .map(|i| i.title.clone())
                .unwrap_or_default(),
            _ => match self.page.as_ref() {
                Some(p) if p.blocks_mode => p
                    .block()
                    .map(|b| format!("block {}", b.kind))
                    .unwrap_or_else(|| p.title.clone()),
                Some(p) => p.title.clone(),
                None => String::new(),
            },
        }
    }

    pub fn loading(&self) -> bool {
        self.items.loading || self.page.as_ref().is_some_and(|p| p.loading) || self.submitting
    }

    /// Ready, loading, or a failed load or write that has not been dismissed yet.
    pub fn status(&self) -> Status {
        let failed = self.items.error.is_some()
            || self.page.as_ref().is_some_and(|p| p.error.is_some())
            || self
                .message
                .as_ref()
                .is_some_and(|m| m.status == Status::Error);
        if failed {
            Status::Error
        } else if self.loading() {
            Status::Loading
        } else {
            Status::Ready
        }
    }

    /// The keys of the current context: the footer and the top of help both use it.
    pub fn bindings(&self) -> Vec<Binding> {
        if self.confirm.is_some() {
            return vec![
                Binding::new("y", "confirm").priority(PINNED),
                Binding::new("Esc", "cancel").priority(PINNED),
            ];
        }
        if let Some(form) = &self.form {
            return form.bindings();
        }
        if self.search_input.is_some() || self.server_search.is_some() {
            return vec![
                Binding::new("Enter", "search").priority(PINNED),
                Binding::new("Esc", "cancel").priority(PINNED),
            ];
        }
        let data_source = matches!(self.items.container, Some(Container::DataSource(_)));
        let blocks = self.page.as_ref().is_some_and(|p| p.blocks_mode);
        let mut keys = match self.focus {
            0 => vec![
                Binding::new("Enter", "open").priority(9),
                Binding::new("p", "pin").priority(4),
                Binding::new("Space s", "search").priority(6),
                Binding::new("Space n i", "inbox item").priority(5),
            ],
            1 => {
                let mut keys = vec![Binding::new("Enter", "open").priority(9)];
                if data_source {
                    keys.extend([
                        Binding::new("a", "add").priority(8),
                        Binding::new("x", "toggle").priority(7),
                        Binding::new("F", "filters").priority(6),
                    ]);
                }
                keys.extend([
                    Binding::new("p", "pin").priority(4),
                    Binding::new("-", "parent").priority(5),
                    Binding::new("r", "refresh").priority(3),
                    Binding::new("o", "open web").priority(2),
                    Binding::new("y", "yank").priority(2),
                ]);
                keys
            }
            _ if blocks => vec![
                Binding::new("Enter", "open/expand").priority(9),
                Binding::new("x", "toggle").priority(7),
                Binding::new("p", "pin").priority(4),
                Binding::new("Esc", "back").priority(6),
                Binding::new("o", "open web").priority(2),
                Binding::new("y", "yank").priority(2),
            ],
            _ => vec![
                Binding::new("Enter", "blocks").priority(9),
                Binding::new("p", "pin").priority(4),
                Binding::new("o", "open web").priority(2),
                Binding::new("y", "yank").priority(2),
            ],
        };
        if self.status() == Status::Error {
            keys.insert(0, Binding::new("r", "retry").priority(8));
            if self
                .message
                .as_ref()
                .is_some_and(|m| m.status == Status::Error)
            {
                keys.insert(1, Binding::new("Esc", "dismiss").priority(8));
            }
            keys.retain(|b| b.label != "refresh");
        }
        keys.extend([
            Binding::new("Space", "menu").priority(PINNED),
            Binding::new("?", "help").priority(PINNED),
        ]);
        keys
    }

    pub fn help_lines(&self) -> Vec<Line<'static>> {
        let theme = tuikit::Theme::get();
        let heading = |text: &'static str| {
            Line::styled(
                text,
                theme
                    .style(tuikit::Role::Accent)
                    .add_modifier(ratatui::style::Modifier::BOLD),
            )
        };
        let mut lines = vec![
            Line::styled(
                "Drag in active pane; [y/Ctrl+c] copy selection, [Esc] cancel",
                theme.style(tuikit::Role::Muted),
            ),
            heading("Keys here"),
        ];
        lines.extend(tuikit::help_lines(&self.bindings(), theme));
        lines.push(Line::default());
        lines.push(heading("Everywhere"));
        lines.extend(tuikit::help_lines(GLOBAL_KEYS, theme));
        lines.push(Line::default());
        lines.push(heading("Space menu"));
        let mut tree = Vec::new();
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
            tree.push(format!("{indent}{key:<6} {label}"));
        }
        lines.extend(tree.into_iter().map(Line::raw));
        lines.push(Line::default());
        lines.push(Line::styled(
            format!(
                "Token from {} · only pages shared with the integration are visible",
                self.token_source
            ),
            theme.style(tuikit::Role::Muted),
        ));
        lines
    }
}

fn check_change(checked: bool) -> &'static str {
    let ascii = tuikit::Theme::get().ascii;
    match (checked, ascii) {
        (true, false) => "☑ → ☐",
        (false, false) => "☐ → ☑",
        (true, true) => "[x] -> [ ]",
        (false, true) => "[ ] -> [x]",
    }
}
