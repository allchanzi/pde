//! The content contract between feature slices and the workspace: list rows and
//! details. Features build them; the app renders and navigates them.
use std::fmt;
use std::sync::Arc;

use serde::Serialize;

use super::action::Action;
use super::cli::CliError;
use super::identity::RepoRef;

/// Semantic color of a piece of text. Every tone is paired with a textual state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    #[default]
    Normal,
    Muted,
    Accent,
    Heading,
    Good,
    Warn,
    Bad,
    Added,
    Removed,
}

/// Tone of a native state word such as `SUCCESS`, `FAILED`, `RUNNING`.
pub fn state_tone(state: &str) -> Tone {
    match state.to_ascii_uppercase().as_str() {
        "PASS" | "SUCCESS" | "SUCCEEDED" | "MERGED" | "APPROVED" | "READY" | "COMPLETED"
        | "ACTIVE" | "AVAILABLE" | "OPEN" | "OPENED" => Tone::Good,
        "FAIL" | "FAILED" | "FAILURE" | "ERROR" | "CANCELED" | "CANCELLED" | "TIMED_OUT"
        | "CHANGES" | "BLOCKED" | "CONFLICT" => Tone::Bad,
        "WAIT" | "RUNNING" | "PENDING" | "QUEUED" | "IN_PROGRESS" | "WAITING" | "MANUAL"
        | "CREATED" | "PREPARING" | "SCHEDULED" | "REVIEW" | "DRAFT" | "REQUESTED" => Tone::Warn,
        "UNKNOWN" | "SKIPPED" | "NEUTRAL" | "CLOSED" | "STOPPED" | "—" => Tone::Muted,
        _ => Tone::Normal,
    }
}

/// One logical line of styled text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct TextLine {
    pub spans: Vec<(String, Tone)>,
}

impl TextLine {
    pub fn new(text: impl Into<String>) -> Self {
        Self::tone(text, Tone::Normal)
    }

    pub fn tone(text: impl Into<String>, tone: Tone) -> Self {
        Self {
            spans: vec![(text.into(), tone)],
        }
    }

    pub fn blank() -> Self {
        Self::default()
    }

    pub fn push(mut self, text: impl Into<String>, tone: Tone) -> Self {
        self.spans.push((text.into(), tone));
        self
    }

    pub fn text(&self) -> String {
        self.spans.iter().map(|(text, _)| text.as_str()).collect()
    }
}

/// Prose lines from a multi-line string, each with the same tone.
pub fn prose(text: &str, tone: Tone) -> Vec<TextLine> {
    text.replace("\r\n", "\n")
        .lines()
        .map(|line| TextLine::tone(line, tone))
        .collect()
}

/// Width rule of one list column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Width {
    /// Fixed number of cells.
    Fixed(u16),
    /// Takes the space left over; long text is cut at the end.
    Flex,
    /// Takes the space left over; a long path loses its owner part first.
    FlexMiddle,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Cell {
    pub text: String,
    pub tone: Tone,
    pub width: Width,
    /// Lower numbers are dropped last when the panel is narrow.
    pub priority: u8,
}

impl Cell {
    pub fn fixed(text: impl Into<String>, width: u16, tone: Tone) -> Self {
        Self {
            text: text.into(),
            tone,
            width: Width::Fixed(width),
            priority: 0,
        }
    }

    pub fn flex(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: Tone::Normal,
            width: Width::Flex,
            priority: 0,
        }
    }

    pub fn middle(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: Tone::Normal,
            width: Width::FlexMiddle,
            priority: 0,
        }
    }

    /// Hide this cell first on narrow panels (`1` = first to go).
    pub fn optional(mut self, priority: u8) -> Self {
        self.priority = priority;
        self
    }
}

/// Loads a detail in the background. Every loader carries its full target.
pub type Loader = Arc<dyn Fn() -> Result<Detail, CliError> + Send + Sync>;

/// A workspace view of the active repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkView {
    Overview,
    Requests,
    Issues,
    Branches,
    Cicd,
    Registry,
}

impl WorkView {
    pub fn name(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Requests => "Requests",
            Self::Issues => "Issues",
            Self::Branches => "Branches",
            Self::Cicd => "CI/CD",
            Self::Registry => "Container Registry",
        }
    }

    /// The view named as in JSON (`requests`, `cicd`, …).
    pub fn parse(name: &str) -> Option<Self> {
        [
            Self::Overview,
            Self::Requests,
            Self::Issues,
            Self::Branches,
            Self::Cicd,
            Self::Registry,
        ]
        .into_iter()
        .find(|v| format!("{v:?}").eq_ignore_ascii_case(name))
    }

    /// Views that `[` and `]` cycle through in `[3]`.
    pub const TABS: [Self; 5] = [
        Self::Requests,
        Self::Issues,
        Self::Branches,
        Self::Cicd,
        Self::Registry,
    ];

    /// The next (or previous) tab; any other view starts the cycle.
    pub fn cycle(self, forward: bool) -> Self {
        let n = Self::TABS.len();
        let next = match Self::TABS.iter().position(|v| *v == self) {
            Some(i) if forward => (i + 1) % n,
            Some(i) => (i + n - 1) % n,
            None if forward => 0,
            None => n - 1,
        };
        Self::TABS[next]
    }
}

/// A link into another slice, resolved by the app so slices stay independent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Jump {
    /// A GitHub Actions run of the active repository.
    Run(String),
    /// A pull or merge request of the active repository.
    Request(u64),
}

/// What Enter does on a row.
#[derive(Clone, Default)]
pub enum Open {
    /// Plain row: Enter has no effect.
    #[default]
    Nothing,
    /// A child detail that is already known.
    Child(Box<Detail>),
    /// A detail that must be loaded.
    Load(Loader),
    /// An explicit Open web row.
    Web(String),
    /// Switch the work list to another view.
    View(WorkView),
    Jump(Jump),
}

impl fmt::Debug for Open {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Nothing => write!(f, "Nothing"),
            Self::Child(detail) => write!(f, "Child({})", detail.key),
            Self::Load(_) => write!(f, "Load"),
            Self::Web(url) => write!(f, "Web({url})"),
            Self::View(view) => write!(f, "View({view:?})"),
            Self::Jump(jump) => write!(f, "Jump({jump:?})"),
        }
    }
}

/// Typed payload a row carries for app-level actions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RowData {
    #[default]
    None,
    Repo(RepoRef),
    /// Index into the context list.
    Context(usize),
    /// A remote whose host has no known provider yet.
    UnknownHost(String),
    /// A non-mutating heading such as a GitLab stage.
    Heading,
    /// An informational line (partial failure, empty state).
    Message,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Row {
    /// Stable identity used to keep the cursor across refreshes.
    pub key: String,
    /// Human name of the object, for the status line and action targets.
    pub label: String,
    pub cells: Vec<Cell>,
    #[serde(skip)]
    pub open: Open,
    pub url: Option<String>,
    /// Named values for the copy actions (`Copy pull command`, …).
    pub copies: Vec<(&'static str, String)>,
    pub data: RowData,
    /// Named write actions of this object (Comment, Merge, Rerun job, …).
    pub actions: Vec<Action>,
}

impl Row {
    pub fn new(key: impl Into<String>, label: impl Into<String>, cells: Vec<Cell>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            cells,
            ..Self::default()
        }
    }

    pub fn message(key: impl Into<String>, text: impl Into<String>, tone: Tone) -> Self {
        let text = text.into();
        Self {
            key: key.into(),
            label: String::new(),
            cells: vec![Cell {
                text,
                tone,
                width: Width::Flex,
                priority: 0,
            }],
            data: RowData::Message,
            ..Self::default()
        }
    }

    pub fn open(mut self, open: Open) -> Self {
        self.open = open;
        self
    }

    pub fn url(mut self, url: Option<String>) -> Self {
        self.url = url;
        self
    }

    pub fn data(mut self, data: RowData) -> Self {
        self.data = data;
        self
    }

    pub fn copy(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.copies.push((name, value.into()));
        self
    }

    pub fn actions(mut self, actions: Vec<Action>) -> Self {
        self.actions.extend(actions);
        self
    }

    /// The text search looks at.
    pub fn haystack(&self) -> String {
        self.cells
            .iter()
            .map(|cell| cell.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn is_object(&self) -> bool {
        !matches!(self.data, RowData::Heading | RowData::Message)
    }
}

/// A named section of an object detail, offered in the palette.
#[derive(Clone, Debug, Serialize)]
pub struct Section {
    pub name: &'static str,
    #[serde(skip)]
    pub open: Open,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Body {
    /// Scrolls with j/k; Enter has no effect. `wrap` false keeps lines (diff, log)
    /// and scrolls them horizontally.
    Text { lines: Vec<TextLine>, wrap: bool },
    /// Moves a cursor with j/k; Enter opens the row.
    List {
        header: Vec<TextLine>,
        rows: Vec<Row>,
        footer: Vec<TextLine>,
    },
}

#[derive(Clone, Serialize)]
pub struct Detail {
    /// Stable identity of the object shown, e.g. `pr:42`.
    pub key: String,
    /// Title of the panel, e.g. `PR #42`.
    pub title: String,
    pub body: Body,
    pub url: Option<String>,
    pub sections: Vec<Section>,
    pub copies: Vec<(&'static str, String)>,
    /// Reloads the detail while it is open (running job, log).
    #[serde(skip)]
    pub live: Option<Loader>,
    /// A log: starts with follow on, and `G` turns follow back on.
    pub log: bool,
    /// Shown above the body, e.g. `Partial diff` or a truncation limit.
    pub notice: Option<String>,
    /// Named write actions of the object shown.
    pub actions: Vec<Action>,
}

impl fmt::Debug for Detail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Detail")
            .field("key", &self.key)
            .field("title", &self.title)
            .field("body", &self.body)
            .field("live", &self.live.is_some())
            .finish_non_exhaustive()
    }
}

impl Detail {
    pub fn text(key: impl Into<String>, title: impl Into<String>, lines: Vec<TextLine>) -> Self {
        Self::new(key, title, Body::Text { lines, wrap: true })
    }

    pub fn raw(key: impl Into<String>, title: impl Into<String>, lines: Vec<TextLine>) -> Self {
        Self::new(key, title, Body::Text { lines, wrap: false })
    }

    pub fn list(
        key: impl Into<String>,
        title: impl Into<String>,
        header: Vec<TextLine>,
        rows: Vec<Row>,
    ) -> Self {
        Self::new(
            key,
            title,
            Body::List {
                header,
                rows,
                footer: Vec::new(),
            },
        )
    }

    fn new(key: impl Into<String>, title: impl Into<String>, body: Body) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            body,
            url: None,
            sections: Vec::new(),
            copies: Vec::new(),
            live: None,
            log: false,
            notice: None,
            actions: Vec::new(),
        }
    }

    pub fn url(mut self, url: Option<String>) -> Self {
        self.url = url;
        self
    }

    pub fn section(mut self, name: &'static str, open: Open) -> Self {
        self.sections.push(Section { name, open });
        self
    }

    pub fn copy(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.copies.push((name, value.into()));
        self
    }

    pub fn actions(mut self, actions: Vec<Action>) -> Self {
        self.actions.extend(actions);
        self
    }

    pub fn notice(mut self, notice: Option<String>) -> Self {
        self.notice = notice;
        self
    }

    pub fn footer(mut self, lines: Vec<TextLine>) -> Self {
        if let Body::List { footer, .. } = &mut self.body {
            *footer = lines;
        }
        self
    }

    pub fn kind(&self) -> &'static str {
        match self.body {
            Body::Text { .. } => "text",
            Body::List { .. } => "list",
        }
    }
}

/// One page of a work list.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Page {
    pub rows: Vec<Row>,
    pub more: bool,
}
