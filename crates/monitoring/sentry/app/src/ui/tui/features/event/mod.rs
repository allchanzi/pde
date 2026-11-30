//! `[3] Details`: one event of the opened issue, split into sections.

use std::path::Path;

use sentry_core::event::{EventView, Frame};
use sentry_core::sentry::Issue;

use crate::ui::tui::shared::list::Cursor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Stack,
    Breadcrumbs,
    Tags,
    Context,
    Events,
}

impl Section {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stack => "Stack trace",
            Self::Breadcrumbs => "Breadcrumbs",
            Self::Tags => "Tags",
            Self::Context => "Context",
            Self::Events => "Events",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    None,
    Frame(usize),
    Libs,
    Event(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Header,
    Plain,
    Muted,
    Code,
    Current,
}

pub struct Row {
    pub text: String,
    pub tone: Tone,
    pub target: Target,
}

fn row(text: impl Into<String>, tone: Tone, target: Target) -> Row {
    Row {
        text: text.into(),
        tone,
        target,
    }
}

/// The opened issue and the event shown for it.
pub struct Detail {
    pub issue: Issue,
    pub events: Vec<(String, String)>, // (event id, date), newest first
    pub index: usize,
    pub view: Option<EventView>,
    pub loading: bool,
    pub error: Option<String>,
    pub section: Section,
    pub cursor: Cursor,
    pub history: Vec<(Section, usize)>,
    pub expanded: Vec<bool>,
    pub show_libs: bool,
    pub seq: u64,
}

impl Detail {
    pub fn new(issue: Issue, seq: u64) -> Self {
        Self {
            issue,
            events: Vec::new(),
            index: 0,
            view: None,
            loading: true,
            error: None,
            section: Section::Stack,
            cursor: Cursor::default(),
            history: Vec::new(),
            expanded: Vec::new(),
            show_libs: false,
            seq,
        }
    }

    pub fn set_view(&mut self, view: EventView) {
        self.expanded = view.frames.iter().map(|f| f.in_app).collect();
        if self.section == Section::Stack {
            self.cursor.reset();
        }
        self.view = Some(view);
        self.loading = false;
        self.error = None;
        self.cursor.clamp(self.rows().len());
        self.snap();
    }

    /// Stack trace moves between frames only; other sections step through every row.
    pub fn selectable(&self, row: &Row) -> bool {
        self.section != Section::Stack || row.target != Target::None
    }

    /// Put the cursor on a selectable row, searching forward first.
    pub fn snap(&mut self) {
        let rows = self.rows();
        let ok = |i: usize| rows.get(i).is_some_and(|r| self.selectable(r));
        if !ok(self.cursor.index)
            && let Some(i) = (self.cursor.index..rows.len())
                .chain((0..self.cursor.index).rev())
                .find(|&i| ok(i))
        {
            self.cursor.index = i;
        }
    }

    pub fn nav(&mut self, nav: tuikit::Nav) {
        let rows = self.rows();
        let selectable: Vec<usize> = (0..rows.len())
            .filter(|&i| self.selectable(&rows[i]))
            .collect();
        if selectable.is_empty() {
            return;
        }
        let pos = selectable
            .iter()
            .position(|&i| i >= self.cursor.index)
            .unwrap_or(selectable.len() - 1);
        let mut probe = Cursor::default();
        probe.index = pos;
        probe.nav(nav, selectable.len());
        self.cursor.index = selectable[probe.index];
    }

    pub fn open_section(&mut self, section: Section) {
        if section != self.section {
            self.history.push((self.section, self.cursor.index));
            self.section = section;
            self.cursor.reset();
            self.snap();
        }
    }

    /// Back within the detail; false when there is nothing left to go back to.
    pub fn back(&mut self) -> bool {
        match self.history.pop() {
            Some((section, index)) => {
                self.section = section;
                self.cursor.index = index;
                true
            }
            None => false,
        }
    }

    pub fn current(&self) -> Target {
        self.rows()
            .get(self.cursor.index)
            .map_or(Target::None, |r| r.target)
    }

    pub fn frame(&self) -> Option<&Frame> {
        match self.current() {
            Target::Frame(i) => self.view.as_ref()?.frames.get(i),
            _ => None,
        }
    }

    pub fn rows(&self) -> Vec<Row> {
        let Some(view) = &self.view else {
            let state = match (&self.error, self.loading) {
                (Some(e), _) => e.clone(),
                (None, true) => "Loading event…".into(),
                (None, false) => "No event loaded".into(),
            };
            return vec![row(state, Tone::Muted, Target::None)];
        };
        let mut rows = vec![
            row(view.title.clone(), Tone::Header, Target::None),
            row(view.meta.clone(), Tone::Muted, Target::None),
            row("", Tone::Plain, Target::None),
        ];
        match self.section {
            Section::Stack => {
                if view.frames.is_empty() {
                    rows.push(row(
                        "No stack trace in this event",
                        Tone::Muted,
                        Target::None,
                    ));
                }
                let libs = view.frames.iter().filter(|f| !f.in_app).count();
                for (i, f) in view
                    .frames
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| f.in_app || self.show_libs)
                {
                    let place = match f.line {
                        Some(line) => format!("{}:{line}", f.file),
                        None => f.file.clone(),
                    };
                    let kind = if f.in_app { "IN APP" } else { "LIB" };
                    let local = if f.local.is_some() { "  LOCAL" } else { "" };
                    rows.push(row(
                        format!("{place}  {}  {kind}{local}", f.function),
                        Tone::Plain,
                        Target::Frame(i),
                    ));
                    if self.expanded.get(i).copied().unwrap_or(false) {
                        for (n, code) in &f.context {
                            let current = Some(*n) == f.line;
                            let marker = if current { ">" } else { " " };
                            rows.push(row(
                                format!("  {marker} {n:>5} | {code}"),
                                if current { Tone::Current } else { Tone::Code },
                                Target::None,
                            ));
                        }
                    }
                }
                if libs > 0 {
                    let label = if self.show_libs {
                        "[Enter] Hide library frames".to_owned()
                    } else {
                        format!("[Enter] Show {libs} library frames")
                    };
                    rows.push(row(label, Tone::Muted, Target::Libs));
                }
            }
            Section::Breadcrumbs if view.breadcrumbs.is_empty() => {
                rows.push(row("No breadcrumbs", Tone::Muted, Target::None))
            }
            Section::Breadcrumbs => rows.extend(
                view.breadcrumbs
                    .iter()
                    .map(|b| row(b.clone(), Tone::Plain, Target::None)),
            ),
            Section::Tags | Section::Context => {
                let pairs = if self.section == Section::Tags {
                    &view.tags
                } else {
                    &view.context
                };
                let width = pairs
                    .iter()
                    .map(|(k, _)| k.chars().count())
                    .max()
                    .unwrap_or(0);
                rows.extend(
                    pairs
                        .iter()
                        .map(|(k, v)| row(format!("{k:<width$}  {v}"), Tone::Plain, Target::None)),
                );
            }
            Section::Events if self.events.is_empty() => {
                rows.push(row("Loading events…", Tone::Muted, Target::None))
            }
            Section::Events => {
                rows.extend(self.events.iter().enumerate().map(|(i, (id, date))| {
                    let mark = if i == self.index { "*" } else { " " };
                    row(
                        format!(
                            "{mark} {}  {id}",
                            date.replace('T', " ").chars().take(19).collect::<String>()
                        ),
                        Tone::Plain,
                        Target::Event(i),
                    )
                }))
            }
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sentry_core::event::{Locator, parse};
    use serde_json::{Value, json};

    fn event() -> Value {
        json!({
            "eventID": "a83f29d1",
            "dateCreated": "2026-11-23T14:30:12Z",
            "tags": [{"key": "environment", "value": "production"}],
            "entries": [{"type": "exception", "data": {"values": [{
                "type": "TypeError", "value": "amount is undefined",
                "stacktrace": {"frames": [
                    {"filename": "node_modules/express/router.js", "lineNo": 284, "function": "handle", "inApp": false},
                    {"filename": "src/payments/charge.ts", "absPath": "/app/src/payments/charge.ts", "lineNo": 42, "function": "computeTotal", "inApp": true,
                     "context": [[41, "const tax = rate(cart);"], [42, "return cart.discount.amount + tax;"]]}
                ]}
            }]}}]
        })
    }

    #[test]
    fn newest_frame_first_and_libraries_collapsed() {
        let locator = Locator {
            mappings: &[],
            root: Some(Path::new("/code/shop")),
        };
        let exists = |p: &Path| p == Path::new("/code/shop/src/payments/charge.ts");
        let mut detail = Detail::new(serde_json::from_value(json!({"id": "1"})).unwrap(), 1);
        detail.set_view(parse(&event(), &locator, &exists));
        let view = detail.view.as_ref().unwrap();
        assert_eq!(view.title, "TypeError: amount is undefined");
        assert_eq!(
            view.frames[0].local.as_deref(),
            Some(Path::new("/code/shop/src/payments/charge.ts"))
        );
        assert_eq!(detail.current(), Target::Frame(0));
        let rows = detail.rows();
        assert!(
            rows.iter()
                .any(|r| r.tone == Tone::Current && r.text.contains("42"))
        );
        assert_eq!(rows.last().unwrap().text, "[Enter] Show 1 library frames");
        detail.nav(tuikit::Nav::Down);
        assert_eq!(detail.current(), Target::Libs);
    }
}

/// `$VISUAL`/`$EDITOR` (or the configured command) with the line when the editor accepts `+N`.
pub fn editor_command(
    configured: Option<&str>,
    editor: Option<&str>,
    file: &Path,
    line: Option<u64>,
) -> (String, Vec<String>) {
    let file_text = file.display().to_string();
    if let Some(template) = configured {
        let line_text = line.unwrap_or(1).to_string();
        let mut parts = template.split_whitespace().map(|p| {
            p.replace("{file}", &file_text)
                .replace("{line}", &line_text)
        });
        let program = parts.next().unwrap_or_else(|| "vi".into());
        return (program, parts.collect());
    }
    let mut parts = editor.unwrap_or("vi").split_whitespace().map(str::to_owned);
    let program = parts.next().unwrap_or_else(|| "vi".into());
    let mut args: Vec<String> = parts.collect();
    let name = Path::new(&program)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    if let (Some(line), true) = (
        line,
        matches!(
            name,
            "vi" | "vim" | "nvim" | "nano" | "emacs" | "emacsclient" | "kak" | "micro"
        ),
    ) {
        args.push(format!("+{line}"));
    }
    args.push(file_text);
    (program, args)
}

#[cfg(test)]
mod editor_tests {
    use super::editor_command;
    use std::path::Path;

    #[test]
    fn adds_line_for_vi_family_only() {
        let f = Path::new("/c/a.rs");
        assert_eq!(
            editor_command(None, Some("nvim"), f, Some(42)),
            ("nvim".into(), vec!["+42".into(), "/c/a.rs".into()])
        );
        assert_eq!(
            editor_command(None, Some("code -w"), f, Some(42)),
            ("code".into(), vec!["-w".into(), "/c/a.rs".into()])
        );
        assert_eq!(
            editor_command(Some("hx {file}:{line}"), None, f, Some(7)),
            ("hx".into(), vec!["/c/a.rs:7".into()])
        );
    }
}
