//! Read-only communication map; no provider or MCP requests originate here.

mod inspector;
mod picture;
use agents_core::features::communication_map::projection;
pub(crate) use picture::{detect as detect_graphics, laying_out};
mod route;
use crate::contracts::{MapAction as Action, Snapshot as Observation};
use crate::presentation::{theme::Theme, vim_text::Text};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use projection::{Event, Graph};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Position, Rect},
    style::Style,
    widgets::{Clear, Paragraph},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};
#[derive(Clone)]
struct Place {
    selected: String,
    detail: bool,
    tab: usize,
    event: Option<String>,
    text: Text,
    scroll: usize,
    connections: bool,
    connections_node: String,
}
/// Where `[i] Go to chat` leads for the selected object.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Chat {
    Main,
    Recorded(String),
    Unavailable(&'static str),
}
pub(crate) struct Map {
    /// The design-workflow coordinator was expanded once on first sight.
    workflow_expanded: bool,
    pub active: bool,
    pub detail: bool,
    graph: Graph,
    selected: String,
    slots: Vec<String>,
    objects: Vec<String>,
    hits: Vec<(String, Rect)>,
    selected_event: Option<String>,
    event_ids: Vec<String>,
    tab: usize,
    scroll: usize,
    text: Text,
    text_key: String,
    back: Vec<Place>,
    forward: Vec<Place>,
    pub reduced_motion: bool,
    seen: BTreeSet<String>,
    pulses: BTreeMap<String, (Instant, bool, usize)>,
    refreshed: Instant,
    initialized: bool,
    inventory: bool,
    all: bool,
    nearby: bool,
    expanded: BTreeSet<String>,
    /// Built-in tools are drawn (`t` toggles the layer).
    tools: bool,
    /// Every tool gets its own card instead of the busiest few (`x`).
    tools_expanded: bool,
    /// Every sub-agent gets its own text card instead of the busiest few (`x`).
    agents_expanded: bool,
    /// The map drawn as an image, on terminals with a graphics protocol.
    picture: Option<picture::Picture>,
    connections: bool,
    connections_node: String,
    channel: String,
    call: String,
    agent: String,
    prompt: Option<String>,
    command_prompt: bool,
    query: String,
    pub notice: String,
    map_rect: Rect,
    detail_rect: Rect,
    detail_rects: [Rect; 3],
    detail_content: Rect,
    chat_rect: Rect,
    event_hits: Vec<(String, Rect)>,
    pub last_draw: Instant,
}
impl Default for Map {
    fn default() -> Self {
        Self {
            active: false,
            detail: false,
            graph: Graph::default(),
            selected: "agent:main".into(),
            slots: Vec::new(),
            objects: Vec::new(),
            hits: Vec::new(),
            selected_event: None,
            event_ids: Vec::new(),
            tab: 0,
            scroll: 0,
            text: Text::default(),
            text_key: String::new(),
            back: Vec::new(),
            forward: Vec::new(),
            reduced_motion: false,
            seen: BTreeSet::new(),
            pulses: BTreeMap::new(),
            refreshed: Instant::now() - Duration::from_secs(1),
            initialized: false,
            inventory: false,
            all: false,
            nearby: false,
            expanded: BTreeSet::new(),
            tools: true,
            tools_expanded: false,
            agents_expanded: false,
            picture: None,
            workflow_expanded: false,
            connections: false,
            connections_node: String::new(),
            channel: String::new(),
            call: String::new(),
            agent: String::new(),
            prompt: None,
            command_prompt: false,
            query: String::new(),
            notice: String::new(),
            map_rect: Rect::default(),
            detail_rect: Rect::default(),
            detail_rects: [Rect::default(); 3],
            detail_content: Rect::default(),
            chat_rect: Rect::default(),
            event_hits: Vec::new(),
            last_draw: Instant::now() - Duration::from_secs(1),
        }
    }
}
impl Map {
    pub fn context(&self) -> crate::presentation::MapContext {
        use crate::presentation::MapContext as Context;
        if !self.detail {
            Context::Map
        } else if self.selected_event.is_some() {
            Context::MapContent
        } else if self.tab == 1 {
            Context::MapMessages
        } else {
            Context::MapOverview
        }
    }
    pub fn editing(&self) -> bool {
        self.prompt.is_some()
    }
    pub fn toggle(&mut self) {
        self.active = !self.active;
        self.detail = false;
        if self.active {
            self.initialized = false;
            self.pulses.clear();
        }
    }
    pub fn paste(&mut self, text: &str) {
        if let Some(prompt) = &mut self.prompt {
            prompt.extend(text.chars().filter(|c| !c.is_control()).take(256));
        }
    }
    fn place(&self) -> Place {
        Place {
            selected: self.selected.clone(),
            detail: self.detail,
            tab: self.tab,
            event: self.selected_event.clone(),
            text: self.text.clone(),
            scroll: self.scroll,
            connections: self.connections,
            connections_node: self.connections_node.clone(),
        }
    }
    fn save(&mut self) {
        if self.back.len() >= 128 {
            self.back.remove(0);
        }
        self.back.push(self.place());
        self.forward.clear();
    }
    fn travel(&mut self, forward: bool) {
        let place = if forward {
            self.forward.pop()
        } else {
            self.back.pop()
        };
        if let Some(place) = place {
            let old = self.place();
            if forward {
                self.back.push(old)
            } else {
                self.forward.push(old)
            };
            self.selected = place.selected;
            self.detail = place.detail;
            self.tab = place.tab;
            self.selected_event = place.event;
            self.text = place.text;
            self.scroll = place.scroll;
            self.connections = place.connections;
            self.connections_node = place.connections_node;
            self.text_key.clear();
        }
    }
    pub fn command(&mut self, input: &str) {
        if !self.active {
            self.initialized = false;
            self.pulses.clear();
        }
        self.active = true;
        match input {
            "" => {}
            "all" => {
                self.all = !self.all;
                self.connections = false;
            }
            "nearby" => {
                self.nearby = !self.nearby;
                self.connections = false;
            }
            "inventory" => self.inventory = !self.inventory,
            "expand" if is_tool(&self.selected) => {
                self.tools_expanded = !self.tools_expanded;
                self.reproject();
            }
            "expand"
                if self.selected == MORE_AGENTS
                    || (self.agents_expanded && self.selected == "agent:main") =>
            {
                self.agents_expanded = !self.agents_expanded;
                self.reproject();
            }
            "expand" => {
                self.expanded.insert(self.selected.clone());
            }
            "tools" => {
                self.tools = !self.tools;
                self.notice = if self.tools {
                    "Tools shown · t hides them"
                } else {
                    "Tools hidden · t shows them"
                }
                .into();
                if !self.tools && is_tool(&self.selected) {
                    self.selected = "agent:main".into();
                }
            }
            "motion off" => {
                self.reduced_motion = true;
                self.pulses.clear();
            }
            "motion on" => self.reduced_motion = false,
            "connections" => {
                self.save();
                self.connections_node = self
                    .graph
                    .edges
                    .iter()
                    .find(|e| e.id == self.selected)
                    .map(|e| e.from.clone())
                    .unwrap_or_else(|| self.selected.clone());
                self.connections = true;
                self.detail = false;
                self.scroll = 0;
            }
            "clear" => {
                self.channel.clear();
                self.call.clear();
                self.agent.clear();
            }
            _ => {
                if let Some(value) = input.strip_prefix("channel ") {
                    self.channel = value.into();
                } else if let Some(value) = input.strip_prefix("call ") {
                    self.call = value.into();
                } else if let Some(value) = input.strip_prefix("agent ") {
                    self.agent = value.into();
                } else {
                    self.notice = format!("Unknown map command: {input}");
                }
            }
        }
    }
    fn refresh(&mut self, observation: &Observation) {
        if self.refreshed.elapsed() < Duration::from_millis(100) {
            return;
        }
        self.refreshed = Instant::now();
        self.install(projection::project(observation));
    }
    /// Rebuild the graph on the next draw, after a grouping change.
    fn reproject(&mut self) {
        self.refreshed = Instant::now() - Duration::from_secs(1);
    }
    fn install(&mut self, mut graph: Graph) {
        if !self.tools_expanded {
            group_tools(&mut graph);
        }
        // The picture has room for every agent; text cards do not.
        if !self.agents_expanded && !picture::available() {
            group_agents(&mut graph);
        }
        if !graph.nodes.iter().any(|n| n.id == self.selected)
            && self.selected.starts_with("agent:")
            && graph.nodes.iter().any(|n| n.id == MORE_AGENTS)
        {
            self.selected = MORE_AGENTS.into();
        }
        // A tool folded into (or unfolded from) the summary card keeps a selection.
        if !graph.nodes.iter().any(|n| n.id == self.selected)
            && is_tool(&self.selected)
            && let Some(id) = graph
                .nodes
                .iter()
                .find(|n| n.id == MORE_TOOLS)
                .or_else(|| graph.nodes.iter().find(|n| n.kind == "[T]"))
                .map(|n| n.id.clone())
        {
            self.selected = id;
        }
        self.graph = graph;
        // Workflow jobs are Factory's own agents: show them without `x`, once.
        let coordinator = format!("agent:{}", crate::contracts::workflow::MAP_COORDINATOR);
        if !self.workflow_expanded && self.graph.nodes.iter().any(|n| n.id == coordinator) {
            self.expanded.insert(coordinator);
            self.workflow_expanded = true;
        }
        for node in self
            .graph
            .nodes
            .iter()
            .filter(|n| n.id == "agent:main")
            .chain(self.graph.nodes.iter().filter(|n| n.id != "agent:main"))
        {
            if !self.slots.contains(&node.id) {
                if self.slots.len() < 2048 {
                    self.slots.push(node.id.clone());
                } else if let Some(slot) = self
                    .slots
                    .iter_mut()
                    .find(|id| !self.graph.nodes.iter().any(|n| &n.id == *id))
                {
                    *slot = node.id.clone();
                }
            }
        }
        let mut active = BTreeSet::new();
        for edge in &self.graph.edges {
            for event in &edge.events {
                active.insert(event.id.clone());
                if self.seen.insert(event.id.clone()) && self.initialized && !self.reduced_motion {
                    let pulse = self.pulses.entry(edge.id.clone()).or_insert((
                        Instant::now(),
                        event.reverse,
                        0,
                    ));
                    pulse.0 = Instant::now();
                    pulse.1 = event.reverse;
                    pulse.2 += 1;
                }
            }
        }
        self.seen.retain(|id| active.contains(id));
        self.pulses
            .retain(|_, (time, _, _)| time.elapsed() < Duration::from_millis(800));
        self.initialized = true;
    }
    fn visible(&self) -> Vec<String> {
        if self.connections {
            return self
                .graph
                .edges
                .iter()
                .filter(|e| e.from == self.connections_node || e.to == self.connections_node)
                .map(|e| e.id.clone())
                .collect();
        }
        let mut ids = self
            .slots
            .iter()
            .filter(|id| {
                self.graph.nodes.iter().any(|n| {
                    let scope_parent = if n.parent.is_empty() {
                        self.graph
                            .edges
                            .iter()
                            .find(|e| e.to == n.id && e.evidence == "delegation")
                            .map(|e| e.from.as_str())
                            .unwrap_or("")
                    } else {
                        n.parent.as_str()
                    };
                    &n.id == *id
                        && (n.observed || self.inventory)
                        && (self.tools || n.kind != "[T]")
                        && (self.all
                            || n.id == "agent:main"
                            || !n.id.starts_with("agent:")
                            || scope_parent.is_empty()
                            || scope_parent == "agent:main"
                            || self.expanded.contains(scope_parent))
                })
            })
            .cloned()
            .collect::<Vec<_>>();
        if self.nearby {
            ids.retain(|id| {
                id == &self.selected
                    || self.graph.edges.iter().any(|e| {
                        (&e.from == id && e.to == self.selected)
                            || (&e.to == id && e.from == self.selected)
                    })
            });
        }
        let visible_nodes = ids.clone();
        ids.extend(
            self.graph
                .edges
                .iter()
                .filter(|e| visible_nodes.contains(&e.from) && visible_nodes.contains(&e.to))
                .map(|e| e.id.clone()),
        );
        ids
    }
    fn label(&self, id: &str) -> String {
        if let Some(node) = self.graph.nodes.iter().find(|n| n.id == id) {
            return format!("{} {}", node.kind, node.name);
        }
        if let Some(edge) = self.graph.edges.iter().find(|e| e.id == id) {
            return format!(
                "{} → {} · {} · {} without results{}",
                self.name(&edge.from),
                self.name(&edge.to),
                edge.evidence,
                edge.pending,
                if edge.error { " · ! Error" } else { "" }
            );
        }
        "This object is no longer in the available history".into()
    }
    fn name(&self, id: &str) -> &str {
        self.graph
            .nodes
            .iter()
            .find(|n| n.id == id)
            .map(|n| n.name.as_str())
            .unwrap_or("Unavailable")
    }
    fn events(&self) -> Vec<Event> {
        let mut events = self
            .graph
            .edges
            .iter()
            .filter(|e| e.id == self.selected || e.from == self.selected || e.to == self.selected)
            .filter(|e| {
                self.agent.is_empty() || e.from == self.agent || self.name(&e.from) == self.agent
            })
            .flat_map(|e| e.events.iter())
            .filter(|e| {
                (self.channel.is_empty() || e.channel == self.channel)
                    && (self.call.is_empty() || e.call == self.call)
            })
            .cloned()
            .collect::<Vec<_>>();
        if self.selected.starts_with("agent:") {
            events.retain(|e| e.id.starts_with("wire:"));
            events.extend(
                self.graph
                    .agent_events
                    .iter()
                    .filter(|(agent, _)| agent == &self.selected)
                    .map(|(_, e)| e)
                    .filter(|e| {
                        (self.channel.is_empty() || e.channel == self.channel)
                            && (self.call.is_empty() || e.call == self.call)
                    })
                    .cloned(),
            );
        }
        events.sort_by_key(|e| e.time);
        events
    }
    fn select(&mut self, id: String) {
        if id != self.selected {
            self.save();
            self.selected = id;
            self.selected_event = None;
            self.text = Text::default();
        }
    }
    pub fn search(&mut self, query: &str, backwards: bool) {
        self.query = query.into();
        let mut objects = self.visible();
        if !self.connections {
            objects.retain(|id| self.graph.nodes.iter().any(|n| &n.id == id));
        }
        let index = objects
            .iter()
            .position(|id| id == &self.selected)
            .unwrap_or(0);
        for step in 1..=objects.len() {
            let i = if backwards {
                (index + objects.len() - step) % objects.len()
            } else {
                (index + step) % objects.len()
            };
            if self
                .label(&objects[i])
                .to_lowercase()
                .contains(&query.to_lowercase())
            {
                self.select(objects[i].clone());
                return;
            }
        }
        self.notice = "No match in the available map".into();
    }
    pub fn key(&mut self, key: KeyEvent, rows: u16) -> Action {
        if let Some(query) = self.prompt.as_mut() {
            match key.code {
                KeyCode::Esc => self.prompt = None,
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.prompt = None
                }
                KeyCode::Enter => {
                    let query = self.prompt.take().unwrap();
                    if self.command_prompt {
                        self.command(query.strip_prefix("map ").unwrap_or(&query));
                    } else {
                        self.search(&query, false);
                    }
                }
                KeyCode::Backspace => {
                    query.pop();
                }
                KeyCode::Char(ch)
                    if !key.modifiers.contains(KeyModifiers::CONTROL) && query.len() < 256 =>
                {
                    query.push(ch)
                }
                _ => {}
            }
            return Action::None;
        }
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) && !self.detail {
            self.step_object(key.code == KeyCode::Tab);
            return Action::None;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('o' | 'i'))
            || matches!(key.code, KeyCode::Tab | KeyCode::BackTab)
        {
            self.travel(!matches!(key.code, KeyCode::Char('o') | KeyCode::BackTab));
            return Action::None;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return Action::None;
        }
        match key.code {
            // [i] Go to chat; `p` is the former binding, kept as a quiet alias.
            KeyCode::Char('i' | 'p') if key.modifiers.is_empty() => return self.open_chat(),

            KeyCode::Esc => {
                if self.selected_event.take().is_none() {
                    self.detail = false;
                }
            }
            KeyCode::Char('/') => {
                self.command_prompt = false;
                self.prompt = Some(String::new());
            }
            KeyCode::Char(':') => {
                self.command_prompt = true;
                self.prompt = Some(String::new());
            }
            KeyCode::Char('n' | 'N') => {
                let query = self.query.clone();
                self.search(&query, key.code == KeyCode::Char('N'));
            }
            KeyCode::Char('c') => self.command("connections"),
            KeyCode::Char('t') => self.command("tools"),
            KeyCode::Char('x') if !self.detail => self.command("expand"),
            KeyCode::Char('m') if !self.detail => {
                self.reduced_motion = !self.reduced_motion;
                self.pulses.clear();
            }
            KeyCode::Char('a') if !self.detail => self.command("all"),
            KeyCode::Char('I') if !self.detail => self.command("inventory"),
            // [1] map, [2] overview, [3] messages, [4] technical details.
            KeyCode::Char('1') => self.detail = false,
            KeyCode::Char(ch @ ('2'..='4')) => {
                self.detail = true;
                self.set_tab(ch as usize - '2' as usize);
            }
            KeyCode::Char(ch @ ('[' | ']')) if self.detail => {
                let tab = if ch == ']' {
                    (self.tab + 1).min(2)
                } else {
                    self.tab.saturating_sub(1)
                };
                self.set_tab(tab);
            }
            KeyCode::Enter => {
                self.save();
                if !self.detail {
                    self.detail = true;
                    self.tab = 0;
                } else if self.tab == 1 && self.selected_event.is_none() {
                    self.selected_event = self.event_ids.get(self.scroll).cloned();
                }
                self.text = Text::default();
            }
            KeyCode::Down
            | KeyCode::Up
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Char('j' | 'k' | 'h' | 'l')
                if !self.detail =>
            {
                let down = matches!(
                    key.code,
                    KeyCode::Down | KeyCode::Right | KeyCode::Char('j' | 'l')
                );
                let objects = self.objects.clone();
                let index = objects
                    .iter()
                    .position(|id| id == &self.selected)
                    .unwrap_or(0);
                // On a graphical map use centers; in the accessible list use item order.
                let ch = match key.code {
                    KeyCode::Char(ch) => ch,
                    KeyCode::Down => 'j',
                    KeyCode::Left => 'h',
                    KeyCode::Right => 'l',
                    _ => 'k',
                };
                let found = spatial(&self.hits, &self.selected, ch);
                if let Some(id) = found {
                    self.select(id);
                } else if let Some(id) = objects.get(if down {
                    (index + 1).min(objects.len().saturating_sub(1))
                } else {
                    index.saturating_sub(1)
                }) {
                    self.select(id.clone());
                }
            }
            KeyCode::Down | KeyCode::Up | KeyCode::Char('j' | 'k')
                if self.detail && self.tab == 1 && self.selected_event.is_none() =>
            {
                self.scroll = if matches!(key.code, KeyCode::Down | KeyCode::Char('j')) {
                    (self.scroll + 1).min(self.event_ids.len().saturating_sub(1))
                } else {
                    self.scroll.saturating_sub(1)
                };
            }
            KeyCode::Char(ch @ ('j' | 'k' | 'h' | 'l' | 'G' | '0' | '$' | 'w' | 'b' | 'e'))
                if self.detail =>
            {
                self.text.motion(ch, 1, false)
            }
            KeyCode::Down if self.detail => self.text.motion('j', 1, false),
            KeyCode::Up if self.detail => self.text.motion('k', 1, false),
            KeyCode::PageDown => self.text.motion('j', rows as usize, false),
            KeyCode::PageUp => self.text.motion('k', rows as usize, false),
            _ => {}
        }
        Action::None
    }
    /// The conversation `[i]` opens for the selected object, if any.
    pub(super) fn chat(&self) -> Chat {
        let edge = self.graph.edges.iter().find(|e| e.id == self.selected);
        let agent = if self.selected.starts_with("agent:") || self.selected.starts_with("remote:") {
            self.selected.clone()
        } else if let Some(edge) = edge {
            // A connection opens the chat of the agent that started it.
            edge.from.clone()
        } else {
            // A resource or tool opens a chat only when exactly one agent used it.
            let agents = self
                .graph
                .edges
                .iter()
                .filter(|e| e.to == self.selected && e.from.starts_with("agent:"))
                .map(|e| e.from.as_str())
                .collect::<BTreeSet<_>>();
            match agents.len() {
                0 => return Chat::Unavailable("No agent has used this object"),
                1 => agents.first().map(|a| a.to_string()).unwrap_or_default(),
                _ => return Chat::Unavailable("Several agents use this · select one on the map"),
            }
        };
        if agent == "agent:main" {
            Chat::Main
        } else if agent.starts_with("agent:") && self.graph.nodes.iter().any(|n| n.id == agent) {
            Chat::Recorded(agent)
        } else {
            Chat::Unavailable("No transcript is captured for this agent")
        }
    }
    fn open_chat(&mut self) -> Action {
        match self.chat() {
            Chat::Main => Action::MainChat,
            Chat::Recorded(agent) => Action::Recorded(agent),
            Chat::Unavailable(reason) => {
                self.notice = format!("Chat unavailable · {reason}");
                Action::None
            }
        }
    }
    fn set_tab(&mut self, tab: usize) {
        if tab != self.tab {
            self.text = Text::default();
        }
        self.tab = tab;
        if tab == 0 {
            self.selected_event = None;
        }
    }
    /// Select the next/previous visible object (Tab / Shift+Tab in the map window).
    fn step_object(&mut self, forward: bool) {
        let objects = self.objects.clone();
        if objects.is_empty() {
            return;
        }
        let index = objects
            .iter()
            .position(|id| id == &self.selected)
            .unwrap_or(0);
        let next = if forward {
            (index + 1) % objects.len()
        } else {
            (index + objects.len() - 1) % objects.len()
        };
        self.select(objects[next].clone());
    }
    pub fn text_area(&self) -> Rect {
        if self.detail {
            self.detail_content
        } else {
            ratatui::widgets::Block::bordered().inner(self.map_rect)
        }
    }
    pub fn active_rows(&self) -> u16 {
        if self.detail {
            self.detail_content.height.max(1)
        } else {
            self.map_rect.height.saturating_sub(2).max(1)
        }
    }
    pub fn window(&mut self, ch: char) {
        if ch == 'c' {
            if self.detail {
                self.detail = false;
            } else {
                self.active = false;
            }
            return;
        }
        if self.map_rect.width == 0 || self.detail_rect.width == 0 {
            return;
        }
        let side = self.map_rect.x != self.detail_rect.x;
        match ch {
            'h' if side => self.detail = false,
            'l' if side => self.detail = true,
            'k' if !side => self.detail = false,
            'j' if !side => self.detail = true,
            'w' | 'W' | 'p' => self.detail = !self.detail,
            _ => {}
        }
    }
    pub fn mouse(&mut self, event: MouseEvent) -> Action {
        let p = Position::new(event.column, event.row);
        if event.kind == MouseEventKind::Down(MouseButton::Left) && self.chat_rect.contains(p) {
            return self.open_chat();
        }
        if event.kind == MouseEventKind::Down(MouseButton::Left) {
            if let Some((id, _)) = self
                .hits
                .iter()
                .rev()
                .find(|(_, rect)| rect.contains(p))
                .cloned()
            {
                self.select(id);
                self.detail = true;
                self.tab = 0;
            } else if let Some((id, _)) = self.event_hits.iter().find(|(_, r)| r.contains(p)) {
                self.detail = true;
                self.scroll = self.event_ids.iter().position(|e| e == id).unwrap_or(0);
                self.selected_event = Some(id.clone());
                self.text = Text::default();
            } else if let Some(tab) = self.detail_rects.iter().position(|r| r.contains(p)) {
                self.detail = true;
                self.set_tab(tab);
            } else if self.detail_rect.contains(p) {
                self.detail = true;
            }
        } else if matches!(
            event.kind,
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp
        ) {
            let code = KeyCode::Char(if event.kind == MouseEventKind::ScrollDown {
                'j'
            } else {
                'k'
            });
            let _ = self.key(KeyEvent::new(code, KeyModifiers::NONE), 3);
        }
        Action::None
    }
}
/// Tool cards drawn before the rest fold into one summary card.
const TOOL_CARDS: usize = 3;
/// Rows from one tool card to the next (a 3-row card and a gap).
const TOOL_STEP: u16 = 4;
const MORE_TOOLS: &str = "tools:more";
fn is_tool(id: &str) -> bool {
    id.starts_with(projection::TOOL_PREFIX) || id == MORE_TOOLS
}
fn tool_calls(graph: &Graph, id: &str) -> usize {
    graph
        .edges
        .iter()
        .filter(|e| e.to == id)
        .flat_map(|e| e.events.iter())
        .filter(|e| e.id.ends_with(":input"))
        .count()
}
/// Keep the busiest tools as cards and fold the others into `+N tools`, with
/// one merged link per agent, so a busy session still fits the graphical map.
fn group_tools(graph: &mut Graph) {
    let mut tools = graph
        .nodes
        .iter()
        .filter(|n| n.kind == "[T]")
        .map(|n| (tool_calls(graph, &n.id), n.id.clone()))
        .collect::<Vec<_>>();
    if tools.len() <= TOOL_CARDS + 1 {
        return;
    }
    tools.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let hidden = tools
        .split_off(TOOL_CARDS)
        .into_iter()
        .map(|(_, id)| id)
        .collect::<BTreeSet<_>>();
    let names = graph
        .nodes
        .iter()
        .filter(|n| hidden.contains(&n.id))
        .map(|n| n.name.clone())
        .collect::<Vec<_>>();
    graph.nodes.retain(|n| !hidden.contains(&n.id));
    let mut merged = BTreeMap::<String, projection::Edge>::new();
    let mut kept = Vec::new();
    for edge in std::mem::take(&mut graph.edges) {
        if !hidden.contains(&edge.to) {
            kept.push(edge);
            continue;
        }
        let into = projection::edge(&mut merged, &edge.from, MORE_TOOLS, edge.evidence);
        into.pending += edge.pending;
        into.error |= edge.error;
        into.events.extend(edge.events);
    }
    for edge in merged.values_mut() {
        edge.events.sort_by_key(|e| e.time);
    }
    kept.extend(merged.into_values());
    graph.edges = kept;
    let calls = tool_calls(graph, MORE_TOOLS);
    graph.nodes.push(projection::Node {
        id: MORE_TOOLS.into(),
        name: format!("+{} tools", names.len()),
        kind: "[T]",
        summary: format!("{calls} calls · [x] show all"),
        details: format!(
            "Tools: {}\nType: less used built-in tools, shown together\nSource: hook events (tool start / tool result).",
            names.join(", ")
        ),
        observed: true,
        parent: String::new(),
    });
}
/// Sub-agent text cards drawn before the rest fold into one summary card.
const AGENT_CARDS: usize = 3;
const MORE_AGENTS: &str = "agent:+more";
/// Keep the busiest sub-agents of the main session as cards and fold the others
/// into `+N agents` with merged links, so text cards still fit the screen.
fn group_agents(graph: &mut Graph) {
    let traffic = |id: &str| {
        graph
            .edges
            .iter()
            .filter(|e| e.from == id || e.to == id)
            .map(|e| e.events.len())
            .sum::<usize>()
    };
    let mut agents = graph
        .nodes
        .iter()
        .filter(|n| n.kind == "[A]" && n.id != "agent:main")
        .filter(|n| n.parent.is_empty() || n.parent == "agent:main")
        .map(|n| (traffic(&n.id), n.id.clone()))
        .collect::<Vec<_>>();
    if agents.len() <= AGENT_CARDS + 1 {
        return;
    }
    agents.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let hidden = agents
        .split_off(AGENT_CARDS)
        .into_iter()
        .map(|(_, id)| id)
        .collect::<BTreeSet<_>>();
    let names = graph
        .nodes
        .iter()
        .filter(|n| hidden.contains(&n.id))
        .map(|n| n.name.clone())
        .collect::<Vec<_>>();
    graph.nodes.retain(|n| !hidden.contains(&n.id));
    let fold = |id: &str| {
        if hidden.contains(id) {
            MORE_AGENTS.to_owned()
        } else {
            id.to_owned()
        }
    };
    let mut merged = BTreeMap::<String, projection::Edge>::new();
    let mut kept = Vec::new();
    for edge in std::mem::take(&mut graph.edges) {
        let (from, to) = (fold(&edge.from), fold(&edge.to));
        if from == edge.from && to == edge.to {
            kept.push(edge);
        } else if from != to {
            let into = projection::edge(&mut merged, &from, &to, edge.evidence);
            into.pending += edge.pending;
            into.error |= edge.error;
            into.events.extend(edge.events);
        }
    }
    for edge in merged.values_mut() {
        edge.events.sort_by_key(|e| e.time);
    }
    kept.extend(merged.into_values());
    graph.edges = kept;
    graph.nodes.push(projection::Node {
        id: MORE_AGENTS.into(),
        name: format!("+{} agents", names.len()),
        kind: "[A]",
        summary: "less active sub-agents · [x] show all".into(),
        details: format!(
            "Agents: {}\nType: less active sub-agents, shown together\nSource: captured events / public transcript.",
            names.join(", ")
        ),
        observed: true,
        parent: "agent:main".into(),
    });
}
fn spatial(hits: &[(String, Rect)], selected: &str, ch: char) -> Option<String> {
    let (_, rect) = hits.iter().find(|(id, _)| id == selected)?;
    let center = (
        rect.x as i32 + rect.width as i32 / 2,
        rect.y as i32 + rect.height as i32 / 2,
    );
    hits.iter()
        .filter(|(id, _)| id != selected && !id.contains('\u{1f}'))
        .filter_map(|(id, r)| {
            let dx = r.x as i32 + r.width as i32 / 2 - center.0;
            let dy = r.y as i32 + r.height as i32 / 2 - center.1;
            let yes = match ch {
                'h' => dx < 0,
                'l' => dx > 0,
                'j' => dy > 0,
                'k' => dy < 0,
                _ => false,
            };
            yes.then_some((dx.abs() + dy.abs(), id.clone()))
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, id)| id)
}

pub(crate) fn draw(
    frame: &mut Frame<'_>,
    state: &mut Map,
    observation: Option<&Observation>,
    theme: &Theme,
    process: &str,
) {
    state.last_draw = Instant::now();
    if let Some(observation) = observation {
        state.refresh(observation);
    }
    let area = frame.area();
    frame.render_widget(Clear, area);
    frame.render_widget(
        ratatui::widgets::Block::default().style(Style::new().fg(theme.text).bg(theme.base)),
        area,
    );
    let [header, body, status, hints] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(2),
        Constraint::Length(1),
    ])
    .areas(area);
    frame.render_widget(
        Paragraph::new(" Factory / Communication map · captured activity")
            .style(Style::new().fg(theme.blue)),
        header,
    );
    let compact = area.width < 100 || area.height < 28;
    let [map_area, detail_area] = if compact {
        if state.detail {
            [Rect::default(), body]
        } else {
            [body, Rect::default()]
        }
    } else if area.width >= 150 {
        Layout::horizontal([Constraint::Min(94), Constraint::Percentage(40)])
            .spacing(1)
            .areas(body)
    } else if state.detail {
        Layout::vertical([Constraint::Percentage(30), Constraint::Min(0)]).areas(body)
    } else {
        [body, Rect::default()]
    };
    state.map_rect = map_area;
    state.detail_rect = detail_area;
    state.detail_rects = [Rect::default(); 3];
    state.chat_rect = Rect::default();
    state.detail_content = Rect::default();
    state.event_hits.clear();
    state.objects = state.visible();
    state.hits.clear();
    if map_area.width > 0 {
        let block = theme.block(
            if state.detail {
                " [1] Agents and connections "
            } else {
                " [1] Agents and connections · ACTIVE "
            },
            !state.detail,
        );
        let inner = block.inner(map_area);
        frame.render_widget(block, map_area);
        let nodes = visible_nodes(&state.objects, &state.graph);
        // Left column: agents. Right column: resources (MCP), then built-in
        // tools on lower cards under a "Tools" heading.
        let column = |agent: bool, tool: bool| {
            state
                .slots
                .iter()
                .filter(|id| nodes.iter().any(|n| &n.id == *id))
                .filter(|id| (id.starts_with("agent:") || id.starts_with("remote:")) == agent)
                .filter(|id| agent || is_tool(id) == tool)
                .cloned()
                .collect::<Vec<_>>()
        };
        let (agents, resources, tools) = (
            column(true, false),
            column(false, false),
            column(false, true),
        );
        let tools_height = if tools.is_empty() {
            0
        } else {
            1 + tools.len() * TOOL_STEP as usize
        };
        let required = (agents.len() * 6)
            .max(resources.len() * 6 + tools_height)
            .saturating_sub(1);
        // A tool card is half the height of the others.
        let weight = agents.len() + resources.len() + tools.len().div_ceil(2);
        let graphical = inner.width >= 92
            && inner.height as usize >= required
            && weight <= 8
            && !state.connections;
        let mut pictured =
            picture::available() && !state.connections && inner.width >= 40 && inner.height >= 8;
        if pictured {
            let cards = nodes
                .iter()
                .map(|n| picture::Card {
                    id: n.id.clone(),
                    label: format!("{} {}", n.kind, n.name),
                    color: if state.selected == n.id {
                        theme.text
                    } else if !n.observed {
                        theme.subtle
                    } else if n.kind == "[A]" {
                        theme.blue
                    } else if is_tool(&n.id) {
                        theme.yellow
                    } else {
                        theme.pink
                    },
                    selected: state.selected == n.id,
                })
                .collect::<Vec<_>>();
            let [image, legend_row] =
                Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(inner);
            pictured = draw_picture(frame, state, cards, image, theme);
            if pictured {
                frame.render_widget(Paragraph::new(legend(theme)), legend_row);
            }
        }
        // The picture failed to lay out: fall back to the text cards.
        let nodes = visible_nodes(&state.objects, &state.graph);
        if pictured {
        } else if graphical {
            // The gutter between the columns carries the arrows; give it room on wide screens.
            let gutter = (inner.width / 5).clamp(15, 40);
            let card_width = (inner.width.saturating_sub(gutter)) / 2;
            let right = inner.x + card_width + gutter;
            let mut placements = BTreeMap::new();
            for (index, id) in agents.iter().enumerate() {
                let rect = Rect::new(inner.x, inner.y + index as u16 * 6, card_width, 5);
                placements.insert(id.clone(), rect);
            }
            for (index, id) in resources.iter().enumerate() {
                let rect = Rect::new(right, inner.y + index as u16 * 6, card_width, 5);
                placements.insert(id.clone(), rect);
            }
            if !tools.is_empty() {
                let heading = inner.y + resources.len() as u16 * 6;
                frame.render_widget(
                    Paragraph::new(format!(
                        "── Tools {}",
                        "─".repeat(usize::from(card_width.saturating_sub(9)))
                    ))
                    .style(Style::new().fg(theme.yellow)),
                    Rect::new(right, heading, card_width, 1),
                );
                for (index, id) in tools.iter().enumerate() {
                    let y = heading + 1 + index as u16 * TOOL_STEP;
                    placements.insert(id.clone(), Rect::new(right, y, card_width, 3));
                }
            }
            // Every link gets its own ports and lane (see `route`), so arrows never overlap.
            // Messages of one direction are grouped per kind: A2A (agent to agent, double
            // line), MCP (tool calls, light line) and parent (dashed, structural).
            struct Drawn {
                id: String,
                label: String,
                color: ratatui::style::Color,
                reverse: bool,
                highlight: bool,
            }
            #[derive(Default)]
            struct Group {
                from: Rect,
                to: Rect,
                line: Option<route::Line>,
                primary: (usize, String),
                count: usize,
                error: bool,
                selected: bool,
                pulses: usize,
                reverse: bool,
                pulsing: bool,
                tool: bool,
            }
            let mut groups: Vec<Group> = Vec::new();
            let mut index: BTreeMap<(String, String, u8), usize> = BTreeMap::new();
            for edge in state.graph.edges.iter() {
                if !state.objects.contains(&edge.id) {
                    continue;
                }
                let (Some(&from), Some(&to)) =
                    (placements.get(&edge.from), placements.get(&edge.to))
                else {
                    continue;
                };
                let tool = is_tool(&edge.to);
                let (class, line) = match edge.evidence {
                    "parent" => (0, route::Line::Dashed),
                    "delegation" | "agent message" => (1, route::Line::Double),
                    _ if tool => (3, route::Line::Light),
                    _ => (2, route::Line::Light),
                };
                let at = *index
                    .entry((edge.from.clone(), edge.to.clone(), class))
                    .or_insert_with(|| {
                        groups.push(Group {
                            from,
                            to,
                            line: Some(line),
                            primary: (0, edge.id.clone()),
                            tool,
                            ..Default::default()
                        });
                        groups.len() - 1
                    });
                let group = &mut groups[at];
                // A tool link counts calls; a result is part of its call.
                let messages = if tool {
                    edge.events
                        .iter()
                        .filter(|e| e.id.ends_with(":input"))
                        .count()
                } else {
                    edge.events.len()
                };
                if messages >= group.primary.0 && messages > 0 || group.count == 0 && messages == 0
                {
                    group.primary = (messages, edge.id.clone());
                }
                group.count += messages;
                group.error |= edge.error;
                group.selected |= state.selected == edge.id;
                if let Some((_, reverse, count)) =
                    state.pulses.get(&edge.id).filter(|(time, _, _)| {
                        !state.reduced_motion && time.elapsed() < Duration::from_millis(800)
                    })
                {
                    group.pulsing = true;
                    group.reverse |= *reverse;
                    group.pulses += *count;
                }
            }
            let mut drawn = Vec::new();
            let mut reqs = Vec::new();
            for group in groups {
                let line = group.line.unwrap_or(route::Line::Light);
                let (name, color) = match line {
                    route::Line::Dashed => ("parent".to_owned(), theme.subtle),
                    route::Line::Double => (format!("A2A {}", group.count), theme.green),
                    route::Line::Light if group.tool => (format!("{}×", group.count), theme.yellow),
                    route::Line::Light => (format!("MCP {}", group.count), theme.pink),
                };
                let label = format!(
                    "{name}{}{}",
                    if group.error { " !" } else { "" },
                    if group.pulses > 0 {
                        format!(" ×{}", group.pulses)
                    } else {
                        String::new()
                    }
                );
                reqs.push(route::Req {
                    line,
                    from: group.from,
                    to: group.to,
                    label_len: label.chars().count() as u16,
                });
                drawn.push(Drawn {
                    id: group.primary.1,
                    label,
                    color: if group.error { theme.red } else { color },
                    reverse: group.reverse,
                    highlight: group.selected || group.pulsing,
                });
            }
            let wires = route::route(&reqs);
            // Highlighted edges are drawn last so they stay on top at crossings.
            let order = (0..wires.len())
                .filter(|&i| !drawn[i].highlight)
                .chain((0..wires.len()).filter(|&i| drawn[i].highlight))
                .collect::<Vec<_>>();
            for &i in &order {
                let (wire, item) = (&wires[i], &drawn[i]);
                let style = if item.highlight {
                    Style::new()
                        .fg(item.color)
                        .add_modifier(ratatui::style::Modifier::BOLD)
                } else {
                    Style::new().fg(item.color)
                };
                for &(x, y, ch) in &wire.cells {
                    if inner.contains(Position::new(x, y)) {
                        put(frame, x, y, ch, style);
                    }
                }
                let (x, y, ch) = if item.reverse {
                    wire.head_source
                } else {
                    wire.head_target
                };
                if inner.contains(Position::new(x, y)) {
                    put(frame, x, y, ch, style);
                }
            }
            for &i in &order {
                let (wire, item) = (&wires[i], &drawn[i]);
                if let Some((x, y)) = wire.label {
                    let width = item.label.chars().count() as u16;
                    let rect = Rect::new(x, y, width, 1);
                    if inner.contains(rect.as_position()) && rect.right() <= inner.right() {
                        frame.render_widget(
                            Paragraph::new(item.label.as_str()).style(if item.highlight {
                                Style::new()
                                    .fg(item.color)
                                    .bg(theme.surface)
                                    .add_modifier(ratatui::style::Modifier::BOLD)
                            } else {
                                Style::new().fg(item.color)
                            }),
                            rect,
                        );
                    }
                }
                for &rect in &wire.hits {
                    state.hits.push((item.id.clone(), rect));
                }
            }
            // Legend for the line styles, when there is a free row at the bottom.
            let used = placements.values().map(|r| r.bottom()).max().unwrap_or(0);
            if used < inner.bottom() {
                frame.render_widget(
                    Paragraph::new(legend(theme)),
                    Rect::new(inner.x, inner.bottom() - 1, inner.width, 1),
                );
            }
            for node in nodes {
                let Some(&rect) = placements.get(&node.id) else {
                    continue;
                };
                let block = theme.block(
                    format!(" {} {} ", node.kind, node.name),
                    state.selected == node.id,
                );
                let inner = block.inner(rect);
                frame.render_widget(block, rect);
                let recent = state
                    .graph
                    .edges
                    .iter()
                    .filter(|e| e.from == node.id || e.to == node.id)
                    .flat_map(|e| e.events.iter())
                    .max_by_key(|e| e.time)
                    .map(|e| format!("{} · {}", clock(e.time), e.status))
                    .unwrap_or_else(|| "Configuration only / no communication".into());
                frame.render_widget(
                    Paragraph::new(format!("{}\n{recent}", node.summary)).style(Style::new().fg(
                        if node.observed {
                            theme.text
                        } else {
                            theme.subtle
                        },
                    )),
                    inner,
                );
                state.hits.push((node.id.clone(), rect));
            }
        } else {
            let height = inner.height as usize;
            let selected = state
                .objects
                .iter()
                .position(|id| id == &state.selected)
                .unwrap_or(0);
            let top = selected.saturating_sub(height.saturating_sub(1));
            for (row, id) in state.objects.iter().skip(top).take(height).enumerate() {
                let rect = Rect::new(inner.x, inner.y + row as u16, inner.width, 1);
                frame.render_widget(
                    Paragraph::new(format!(
                        "{} {}",
                        if id == &state.selected { ">" } else { " " },
                        state.label(id)
                    ))
                    .style(Style::new().fg(if id == &state.selected {
                        theme.blue
                    } else {
                        theme.text
                    })),
                    rect,
                );
                state.hits.push((id.clone(), rect));
            }
        }
    }
    if detail_area.width > 0 {
        inspector::draw(frame, state, detail_area, theme);
    }
    let configured = state.graph.nodes.iter().filter(|n| !n.observed).count();
    let feed = if state.graph.connected {
        "Receiving events"
    } else {
        "Observation unavailable"
    };
    let mut scope = "Captured history · UTC times".to_owned();
    if state.graph.clipped > 0 {
        scope.push_str(&format!(" · {} omitted", state.graph.clipped));
    }
    if configured > 0 {
        scope.push_str(&format!(
            " · {configured} configured sources{}",
            if state.inventory {
                " shown"
            } else {
                " hidden [I]"
            }
        ));
    }
    if state.reduced_motion {
        scope.push_str(" · motion off");
    }
    frame.render_widget(
        Paragraph::new(vec![
            ratatui::text::Line::from(vec![
                ratatui::text::Span::styled(
                    format!(" {feed}"),
                    Style::new().fg(if state.graph.connected {
                        theme.green
                    } else {
                        theme.yellow
                    }),
                ),
                ratatui::text::Span::raw(format!(" · {process}")),
            ]),
            ratatui::text::Line::from(if state.notice.is_empty() {
                format!(" {scope}")
            } else {
                format!(" {}", state.notice)
            }),
        ])
        .style(Style::new().fg(theme.text).bg(theme.surface)),
        status,
    );
    let hint = if let Some(query) = &state.prompt {
        format!("{}{query}▏", if state.command_prompt { ":" } else { "/" })
    } else if state.detail {
        "[i] Chat · [2/3/4] Inspector tabs · [1] Map · [Esc] Back · [Alt+m] Terminal".into()
    } else {
        format!(
            "[Enter] Inspect · [i] Chat · [Tab] Next object · [c] Connections · [t] Tools · [x] Expand · [m] Motion: {}",
            if state.reduced_motion { "off" } else { "on" }
        )
    };
    frame.render_widget(Paragraph::new(theme.shortcuts(&hint)), hints);
}
/// Line styles of the map, one row.
fn legend(theme: &Theme) -> ratatui::text::Line<'static> {
    use ratatui::text::{Line, Span};
    Line::from(vec![
        Span::styled("═ A2A messages", Style::new().fg(theme.green)),
        Span::raw("   "),
        Span::styled("─ MCP calls", Style::new().fg(theme.pink)),
        Span::raw("   "),
        Span::styled("─ tool calls", Style::new().fg(theme.yellow)),
        Span::raw("   "),
        Span::styled("┄ parent", Style::new().fg(theme.subtle)),
        Span::styled(
            "   (number = messages in that direction; × = tool calls)",
            Style::new().fg(theme.subtle),
        ),
    ])
}
/// Links of the picture, one per direction and kind, like the text cards draw them.
fn picture_links(state: &Map, theme: &Theme) -> Vec<picture::Link> {
    let mut groups = BTreeMap::<(String, String, u8), (usize, bool, bool)>::new();
    for edge in state
        .graph
        .edges
        .iter()
        .filter(|e| state.objects.contains(&e.id))
    {
        let tool = is_tool(&edge.to);
        let class = match edge.evidence {
            "parent" => 0,
            "delegation" | "agent message" => 1,
            _ if tool => 3,
            _ => 2,
        };
        // A tool link counts calls; a result is part of its call.
        let messages = if tool {
            edge.events
                .iter()
                .filter(|e| e.id.ends_with(":input"))
                .count()
        } else {
            edge.events.len()
        };
        let group = groups
            .entry((edge.from.clone(), edge.to.clone(), class))
            .or_default();
        group.0 += messages;
        group.1 |= edge.error;
        group.2 |= state.selected == edge.id;
    }
    groups
        .into_iter()
        .map(|((from, to, class), (count, error, selected))| {
            let (label, color) = match class {
                0 => (String::new(), theme.subtle),
                1 => (format!("A2A {count}"), theme.green),
                3 => (format!("{count}×"), theme.yellow),
                _ => (format!("MCP {count}"), theme.pink),
            };
            picture::Link {
                from,
                to,
                label: if error { format!("{label} !") } else { label },
                color: if selected {
                    theme.text
                } else if error {
                    theme.red
                } else {
                    color
                },
                dashed: class == 0,
            }
        })
        .collect()
}
fn visible_nodes<'a>(objects: &[String], graph: &'a Graph) -> Vec<&'a projection::Node> {
    objects
        .iter()
        .filter_map(|id| graph.nodes.iter().find(|n| &n.id == id))
        .collect()
}
/// Draw the map as one image; its cards stay clickable. `false` when it could
/// not be laid out and nothing was drawn.
fn draw_picture(
    frame: &mut Frame<'_>,
    state: &mut Map,
    cards: Vec<picture::Card>,
    area: Rect,
    theme: &Theme,
) -> bool {
    if cards.is_empty() {
        state.picture = None;
        frame.render_widget(
            Paragraph::new("No agents or tools to show yet.").style(Style::new().fg(theme.subtle)),
            area,
        );
        return true;
    }
    let links = picture_links(state, theme);
    // Size and selection redraw at once; new traffic waits (see below).
    let prefix = format!("{}x{}|{}|", area.width, area.height, state.selected);
    let key = format!(
        "{prefix}{}|{}",
        cards
            .iter()
            .map(|c| format!("{}:{}", c.id, c.label))
            .collect::<Vec<_>>()
            .join(","),
        links
            .iter()
            .map(|l| format!("{}>{}:{}:{:?}", l.from, l.to, l.label, l.color))
            .collect::<Vec<_>>()
            .join(",")
    );
    let rebuild = match &state.picture {
        None => true,
        Some(old) if !old.key.starts_with(&prefix) => true,
        // shortcut: new traffic redraws at most once a second, since Kitty resends the
        // whole image each time; the next draw after that second shows it.
        Some(old) => old.key != key && old.built.elapsed() >= Duration::from_secs(1),
    };
    if rebuild {
        let colors = (theme.base, theme.surface, theme.text);
        state.picture = picture::build(key, &cards, &links, area, colors).or(state.picture.take());
    }
    let Some(picture) = &state.picture else {
        return false;
    };
    frame.render_widget(ratatui_image::Image::new(&picture.protocol), area);
    for (id, rect) in &picture.hits {
        let rect = Rect::new(area.x + rect.x, area.y + rect.y, rect.width, rect.height);
        state.hits.push((id.clone(), rect.intersection(area)));
    }
    true
}
/// Draw a line-drawing character, merging with what is already in the cell
/// (a vertical line crossing a horizontal one becomes ┼).
fn put(frame: &mut Frame<'_>, x: u16, y: u16, ch: char, style: Style) {
    let area = frame.area();
    if x >= area.right() || y >= area.bottom() {
        return;
    }
    let cell = &mut frame.buffer_mut()[(x, y)];
    let horizontal = |c: &str| matches!(c, "─" | "═" | "┄");
    let vertical = |c: &str| matches!(c, "│" | "║" | "┆");
    let merged = match (cell.symbol(), ch) {
        // Arrowheads stay visible when another wire is routed through the cell.
        ("▶" | "◀", '─' | '═' | '┄' | '│' | '║' | '┆') => return,
        ("┼", _) => return,
        (c, '│' | '║' | '┆') if horizontal(c) => '┼',
        (c, '─' | '═' | '┄') if vertical(c) => '┼',
        ("╮" | "╯" | "╭" | "╰" | "╗" | "╝" | "╔" | "╚", '│' | '║' | '┆' | '─' | '═' | '┄') =>
        {
            return;
        }
        _ => ch,
    };
    cell.set_char(merged);
    cell.set_style(style);
}
fn clock(time: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        (time / 3600) % 24,
        (time / 60) % 60,
        time % 60
    )
}
fn missing(value: &str) -> &str {
    if value.is_empty() {
        "Unavailable"
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::projection::{Edge, Node};
    use super::*;
    fn graph(extra: bool) -> Graph {
        let mut graph = Graph::default();
        for (id, name, kind, parent) in [
            ("agent:main", "Main", "[A]", ""),
            ("agent:child", "Child", "[A]", "agent:main"),
            ("mcp:docs", "Docs", "[MCP]", ""),
        ] {
            graph.nodes.push(Node {
                id: id.into(),
                name: name.into(),
                kind,
                summary: "Task exact".into(),
                details: "Task exact\nPublic message".into(),
                observed: true,
                parent: parent.into(),
            });
        }
        if extra {
            graph.nodes.push(Node {
                id: "mcp:new".into(),
                name: "New".into(),
                kind: "[MCP]",
                summary: String::new(),
                details: String::new(),
                observed: true,
                parent: String::new(),
            });
        }
        graph.edges.push(Edge {
            id: "edge".into(),
            from: "agent:main".into(),
            to: "mcp:docs".into(),
            evidence: "Tool events",
            pending: 1,
            error: false,
            events: vec![Event {
                id: if extra { "second" } else { "first" }.into(),
                time: 1,
                reverse: false,
                kind: "request".into(),
                status: "observed".into(),
                title: "search".into(),
                channel: "hook".into(),
                call: "call".into(),
                input: "question".into(),
                output: String::new(),
                raw: "{}".into(),
            }],
        });
        graph
    }
    #[test]
    fn arriving_events_keep_selection_and_slots_and_reduced_motion_disables_pulses() {
        let mut map = Map::default();
        map.install(graph(false));
        map.selected = "mcp:docs".into();
        let original = map.slots.clone();
        assert!(map.pulses.is_empty());
        map.install(graph(true));
        assert_eq!(map.selected, "mcp:docs");
        assert_eq!(&map.slots[..original.len()], original.as_slice());
        assert_eq!(map.pulses.len(), 1);
        map.command("motion off");
        map.install(graph(false));
        assert!(map.pulses.is_empty());
        map.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 10);
        assert!(map.detail);
        map.key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL), 10);
        assert!(!map.detail);
        assert_eq!(map.selected, "mcp:docs");
    }
    #[test]
    fn agent_links_and_tool_edges_render_with_distinct_arrows() {
        let mut map = Map::default();
        let mut g = graph(false);
        let message = |id: &str| Event {
            id: id.into(),
            time: 2,
            reverse: false,
            kind: "message".into(),
            status: "observed".into(),
            title: "msg".into(),
            channel: "a2a".into(),
            call: id.into(),
            input: String::new(),
            output: String::new(),
            raw: "{}".into(),
        };
        let edge = |id: &str, from: &str, to: &str, evidence: &'static str, n: usize| Edge {
            id: id.into(),
            from: from.into(),
            to: to.into(),
            evidence,
            pending: 0,
            error: false,
            events: (0..n).map(|i| message(&format!("{id}{i}"))).collect(),
        };
        g.edges
            .push(edge("parent", "agent:main", "agent:child", "parent", 0));
        // Two messages from main to child (1 task + 1 message), four back.
        g.edges
            .push(edge("assign", "agent:main", "agent:child", "delegation", 1));
        g.edges
            .push(edge("m1", "agent:main", "agent:child", "agent message", 1));
        g.edges
            .push(edge("m2", "agent:child", "agent:main", "agent message", 4));
        g.edges
            .push(edge("tool", "agent:child", "mcp:docs", "Tool events", 3));
        map.install(g);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 40)).unwrap();
        terminal
            .draw(|f| draw(f, &mut map, None, &Theme::default(), "test"))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let screen: Vec<String> = (0..40)
            .map(|y| {
                (0..140)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect();
        let text = screen.join("\n");
        println!("{text}");
        // One wire per direction and kind, each with its own message count.
        for label in ["A2A 2", "A2A 4", "MCP 1", "MCP 3", "parent"] {
            assert!(text.contains(label), "missing label {label}");
        }
        // A2A uses a double line, MCP a light one, parent a dashed one.
        assert!(text.contains('═') && text.contains('║'));
        assert!(text.contains('─') && text.contains('┄'));
    }
    #[test]
    fn numbered_windows_tab_and_arrows_move_in_the_map() {
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let mut map = Map::default();
        map.install(graph(false));
        map.objects = map.visible();
        let first = map.selected.clone();
        // Tab / Shift+Tab step through the objects of the map window.
        map.key(key(KeyCode::Tab), 10);
        assert_ne!(map.selected, first);
        map.key(key(KeyCode::BackTab), 10);
        assert_eq!(map.selected, first);
        // 2, 3 and 4 open inspector tabs; 1 focuses the map.
        for (digit, tab) in [('2', 0), ('3', 1), ('4', 2)] {
            map.key(key(KeyCode::Char(digit)), 10);
            assert!(map.detail);
            assert_eq!(map.tab, tab);
        }
        map.key(key(KeyCode::Char('[')), 10);
        assert_eq!(map.tab, 1);
        map.key(key(KeyCode::Char('1')), 10);
        assert!(!map.detail);
        // Arrow keys move like h/j/k/l.
        let before = map.selected.clone();
        map.key(key(KeyCode::Right), 10);
        assert_ne!(map.selected, before);
        map.key(key(KeyCode::Left), 10);
        assert_eq!(map.selected, before);
    }
    #[test]
    fn compact_map_detail_and_resize_preserve_selected_object() {
        let mut map = Map::default();
        map.install(graph(false));
        map.detail = true;
        map.selected = "agent:child".into();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        let theme = Theme::load();
        terminal
            .draw(|f| draw(f, &mut map, None, &theme, "Process running"))
            .unwrap();
        assert_eq!(map.map_rect, Rect::default());
        assert!(map.detail_rect.height > 0);
        let contents = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        assert!(contents.contains("AT A GLANCE"));
        assert!(contents.contains("[i] Go to chat · read-only"));
        map.detail = false;
        map.connections = true;
        map.connections_node = "agent:main".into();
        map.selected = "agent:main".into();
        terminal
            .draw(|f| draw(f, &mut map, None, &theme, "Process running"))
            .unwrap();
        assert_eq!(map.objects, ["edge"]);
        map.select("edge".into());
        assert_eq!(map.visible(), ["edge"]);
        map.travel(false);
        assert_eq!(map.selected, "agent:main");
    }

    fn screen(terminal: &ratatui::Terminal<ratatui::backend::TestBackend>) -> String {
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// `graph(false)` plus built-in tools; tool `n` has `calls[n]` calls from main.
    fn tool_graph(calls: &[(&str, usize)]) -> Graph {
        let mut graph = graph(false);
        let template = graph.edges[0].events[0].clone();
        for (tool, count) in calls {
            let id = format!("tool:{tool}");
            graph.nodes.push(Node {
                id: id.clone(),
                name: (*tool).into(),
                kind: "[T]",
                summary: format!("{count} calls"),
                details: String::new(),
                observed: true,
                parent: String::new(),
            });
            graph.edges.push(Edge {
                id: format!("agent:main\u{1f}{id}\u{1f}Tool events"),
                from: "agent:main".into(),
                to: id,
                evidence: "Tool events",
                pending: 0,
                error: false,
                events: (0..*count)
                    .map(|n| Event {
                        id: format!("{tool}{n}:input"),
                        title: (*tool).into(),
                        input: format!(r#"{{"command":"run {tool} {n}"}}"#),
                        ..template.clone()
                    })
                    .collect(),
            });
        }
        graph
    }

    #[test]
    fn busy_sessions_fold_rare_tools_into_one_card_that_x_unfolds() {
        let tools = [
            ("Bash", 9),
            ("Read", 7),
            ("Edit", 5),
            ("Grep", 2),
            ("Glob", 1),
            ("WebFetch", 1),
        ];
        let mut map = Map::default();
        map.install(tool_graph(&tools));
        let cards = map
            .graph
            .nodes
            .iter()
            .filter(|n| n.kind == "[T]")
            .map(|n| n.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(cards, ["Bash", "Read", "Edit", "+3 tools"]);
        let more = map.graph.edges.iter().find(|e| e.to == MORE_TOOLS).unwrap();
        assert_eq!(more.from, "agent:main");
        assert_eq!(more.events.len(), 4);
        // x on a tool unfolds every tool; the selection stays on a tool.
        map.selected = MORE_TOOLS.into();
        map.key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE), 10);
        map.install(tool_graph(&tools));
        assert_eq!(
            map.graph.nodes.iter().filter(|n| n.kind == "[T]").count(),
            6
        );
        assert!(map.selected.starts_with("tool:"), "{}", map.selected);
        map.key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE), 10);
        map.selected = "tool:Glob".into();
        map.install(tool_graph(&tools));
        assert_eq!(
            map.selected, MORE_TOOLS,
            "a folded tool selects its summary card"
        );
        // Four tools fit as they are: nothing is folded into "+1 tools".
        let mut map = Map::default();
        map.install(tool_graph(&tools[..4]));
        assert!(!map.graph.nodes.iter().any(|n| n.id == MORE_TOOLS));
    }

    #[test]
    fn busy_sessions_fold_quiet_agents_into_one_card_that_x_unfolds() {
        let agents = || {
            let mut graph = graph(false);
            let template = graph.edges[0].events[0].clone();
            for n in 1..=5 {
                let id = format!("agent:sub{n}");
                graph.nodes.push(Node {
                    id: id.clone(),
                    name: format!("sub{n}"),
                    kind: "[A]",
                    summary: String::new(),
                    details: String::new(),
                    observed: true,
                    parent: "agent:main".into(),
                });
                graph.edges.push(Edge {
                    id: format!("agent:main\u{1f}{id}\u{1f}delegation"),
                    from: "agent:main".into(),
                    to: id,
                    evidence: "delegation",
                    pending: 0,
                    error: false,
                    events: (0..n)
                        .map(|i| Event {
                            id: format!("sub{n}-{i}"),
                            ..template.clone()
                        })
                        .collect(),
                });
            }
            graph
        };
        let names = |map: &Map| {
            map.graph
                .nodes
                .iter()
                .filter(|n| n.kind == "[A]")
                .map(|n| n.name.clone())
                .collect::<Vec<_>>()
        };
        let mut map = Map {
            selected: "agent:sub1".into(),
            ..Default::default()
        };
        map.install(agents());
        assert_eq!(names(&map), ["Main", "sub3", "sub4", "sub5", "+3 agents"]);
        let more = map
            .graph
            .edges
            .iter()
            .find(|e| e.to == MORE_AGENTS)
            .unwrap();
        assert_eq!((more.from.as_str(), more.events.len()), ("agent:main", 3));
        assert_eq!(
            map.selected, MORE_AGENTS,
            "a folded agent selects its summary card"
        );
        // x on the summary unfolds every agent; x on main folds them again.
        map.key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE), 10);
        map.install(agents());
        assert_eq!(names(&map).len(), 7);
        map.selected = "agent:main".into();
        map.key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE), 10);
        map.install(agents());
        assert_eq!(names(&map).len(), 5);
    }

    #[test]
    fn tools_have_their_own_cards_links_and_overview_and_t_hides_them() {
        let theme = Theme::default();
        let mut map = Map::default();
        map.install(tool_graph(&[("Bash", 3), ("Read", 1)]));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 44)).unwrap();
        terminal
            .draw(|f| draw(f, &mut map, None, &theme, "Running"))
            .unwrap();
        let text = screen(&terminal);
        for expected in [
            "── Tools",
            "[T] Bash",
            "3 calls",
            "[T] Read",
            "3×",
            "─ tool calls",
        ] {
            assert!(text.contains(expected), "{expected}:\n{text}");
        }
        let bash = map.hits.iter().find(|(id, _)| id == "tool:Bash").unwrap().1;
        assert_eq!(bash.height, 3, "tool cards are lower than the others");
        map.selected = "tool:Bash".into();
        map.detail = true;
        terminal
            .draw(|f| draw(f, &mut map, None, &theme, "Running"))
            .unwrap();
        let text = screen(&terminal);
        for expected in [
            "Tool · ",
            "Calls   3",
            "Agents  Main 3",
            "LAST CALLS",
            "run Bash 2",
        ] {
            assert!(text.contains(expected), "{expected}:\n{text}");
        }
        // Only main called Bash, so its chat is the one [i] opens.
        assert_eq!(
            map.key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE), 10),
            Action::MainChat
        );
        map.key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE), 10);
        assert_eq!(map.selected, "agent:main");
        assert!(!map.visible().iter().any(|id| is_tool(id)));
        map.key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE), 10);
        assert!(map.visible().contains(&"tool:Bash".to_owned()));
    }

    #[test]
    fn go_to_chat_resolves_the_agent_and_explains_when_it_cannot() {
        let key = |ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE);
        let mut map = Map::default();
        map.install(graph(false));
        map.selected = "agent:main".into();
        assert_eq!(map.key(key('i'), 10), Action::MainChat);
        map.selected = "agent:child".into();
        map.detail = true;
        assert_eq!(
            map.key(key('i'), 10),
            Action::Recorded("agent:child".into())
        );
        assert_eq!(
            map.key(key('p'), 10),
            Action::Recorded("agent:child".into())
        );
        // A connection opens the chat of the agent that started it; so does a
        // resource only one agent used.
        map.selected = "edge".into();
        assert_eq!(map.key(key('i'), 10), Action::MainChat);
        map.selected = "mcp:docs".into();
        assert_eq!(map.key(key('i'), 10), Action::MainChat);
        map.graph.edges.push(Edge {
            id: "edge2".into(),
            from: "agent:child".into(),
            to: "mcp:docs".into(),
            ..map.graph.edges[0].clone()
        });
        assert_eq!(map.key(key('i'), 10), Action::None);
        assert!(map.notice.contains("Several agents"), "{}", map.notice);
        map.selected = "remote:chorus:@qa".into();
        assert_eq!(map.key(key('i'), 10), Action::None);
        assert!(map.notice.contains("No transcript"), "{}", map.notice);
        // Ctrl+i stays travel forward.
        map.selected = "agent:main".into();
        assert_eq!(
            map.key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::CONTROL), 10),
            Action::None
        );
        // Typing into the search prompt never opens a chat.
        map.key(key('/'), 10);
        assert_eq!(map.key(key('i'), 10), Action::None);
        assert_eq!(map.prompt.as_deref(), Some("i"));
    }

    #[test]
    fn agent_overview_is_a_short_summary_with_a_clickable_chat_action() {
        let theme = Theme::default();
        let mut map = Map::default();
        let mut graph = graph(false);
        graph.nodes[1].summary =
            "child · 0 without results\nTask: review auth\nLast message: assistant: done".into();
        graph.nodes[1].details =
            "Agent: Child\nRole: child\nAttention: Needs you · Approval: Bash · since 1\nAssignment:\nreview auth in full".into();
        let call = |id: &str, tool: &str| Event {
            id: format!("{id}:input"),
            title: tool.into(),
            ..graph.edges[0].events[0].clone()
        };
        graph.agent_events = vec![
            ("agent:child".into(), call("1", "Bash")),
            ("agent:child".into(), call("2", "Bash")),
            ("agent:child".into(), call("3", "Read")),
        ];
        graph.edges.push(Edge {
            id: "parent".into(),
            from: "agent:main".into(),
            to: "agent:child".into(),
            evidence: "parent",
            pending: 0,
            error: false,
            events: Vec::new(),
        });
        map.install(graph);
        map.selected = "agent:child".into();
        map.detail = true;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 40)).unwrap();
        terminal
            .draw(|f| draw(f, &mut map, None, &theme, "Running"))
            .unwrap();
        let text = screen(&terminal);
        for expected in [
            "Status  Needs you",
            "Task    review auth",
            "Last    assistant: done",
            "Tools   Bash 2 · Read 1",
            "Links   ← Main (parent)",
            "[i] Go to chat · read-only",
            "[4] Technical",
        ] {
            assert!(text.contains(expected), "{expected}:\n{text}");
        }
        assert!(
            text.contains("╭ [2] Inspector · ACTIVE ─"),
            "the title no longer says read-only:\n{text}"
        );
        let button = map.chat_rect;
        assert!(button.width > 0);
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: button.x + 1,
            row: button.y,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(map.mouse(click), Action::Recorded("agent:child".into()));
    }

    #[test]
    fn inspector_tabs_share_one_readable_document_at_different_sizes() {
        let theme = Theme::default();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        for (width, height) in [(40, 12), (80, 24), (120, 32), (180, 40)] {
            let mut map = Map::default();
            map.install(graph(false));
            map.selected = "mcp:docs".into();
            map.detail = true;
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            for (digit, heading) in [
                ('2', "AT A GLANCE"),
                ('3', "Captured events"),
                ('4', "OBJECT IDENTITY"),
            ] {
                map.key(key(KeyCode::Char(digit)), height);
                terminal
                    .draw(|f| draw(f, &mut map, None, &theme, "Running"))
                    .unwrap();
                let text = screen(&terminal);
                assert!(text.contains(heading), "{width}x{height}: {text}");
                assert!(text.contains("Docs"));
                assert_eq!(map.selected, "mcp:docs");
                assert_eq!(map.active_rows(), map.detail_content.height.max(1));
                let tab = map.detail_rects[map.tab];
                assert_eq!(terminal.backend().buffer()[(tab.x, tab.y)].bg, theme.blue);
                if digit == '2' {
                    assert!(!text.contains("OBJECT IDENTITY"));
                    assert!(!text.contains("channel: all"));
                    if width == 180 {
                        println!("Inspector preview ({width}x{height}):\n{text}");
                    }
                }
            }
            if width == 180 {
                let original = map.map_rect;
                map.key(key(KeyCode::Char('1')), height);
                terminal
                    .draw(|f| draw(f, &mut map, None, &theme, "Running"))
                    .unwrap();
                assert_eq!(
                    map.map_rect, original,
                    "focusing the map must not resize it"
                );
                assert!(map.map_rect.width >= 94);
            }
        }
    }

    #[test]
    fn scrolling_message_rows_and_mouse_open_the_visible_event() {
        let theme = Theme::default();
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let mut map = Map::default();
        let mut g = graph(false);
        let template = g.edges[0].events[0].clone();
        g.edges[0].events = (0..30)
            .map(|index| Event {
                id: format!("event-{index}"),
                time: index,
                title: format!("Search {index}"),
                input: r#"{"query":"readable result","limit":3}"#.into(),
                ..template.clone()
            })
            .collect();
        map.install(g);
        map.selected = "mcp:docs".into();
        map.detail = true;
        map.tab = 1;
        map.scroll = 20;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|f| draw(f, &mut map, None, &theme, "Running"))
            .unwrap();
        let (id, rect) = map.event_hits[0].clone();
        assert_ne!(id, "event-0", "the event list should have scrolled");
        assert_eq!(rect.height, 2);
        map.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x + 3,
            row: rect.y + 1,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(map.selected_event.as_deref(), Some(id.as_str()));
        terminal
            .draw(|f| draw(f, &mut map, None, &theme, "Running"))
            .unwrap();
        assert!(map.event_hits.is_empty());
        assert!(
            map.text
                .lines
                .iter()
                .any(|line| line.contains("INPUT · sent content"))
        );
        assert!(
            map.text
                .lines
                .iter()
                .any(|line| line.contains("\"query\": \"readable result\""))
        );
        let row = map.text.row;
        map.key(key(KeyCode::Down), 10);
        assert_eq!(map.text.row, row + 1);
        map.key(key(KeyCode::Up), 10);
        assert_eq!(map.text.row, row);
        map.key(key(KeyCode::Char('4')), 10);
        terminal
            .draw(|f| draw(f, &mut map, None, &theme, "Running"))
            .unwrap();
        assert!(screen(&terminal).contains("RAW EVENT"));
        map.key(key(KeyCode::Char('3')), 10);
        map.key(key(KeyCode::Esc), 10);
        terminal
            .draw(|f| draw(f, &mut map, None, &theme, "Running"))
            .unwrap();
        assert!(map.selected_event.is_none());
        assert_eq!(map.event_ids[map.scroll], id);
        let tabs = map.detail_rects;
        map.key(key(KeyCode::Char('1')), 10);
        terminal
            .draw(|f| draw(f, &mut map, None, &theme, "Running"))
            .unwrap();
        assert!(map.event_hits.is_empty());
        assert_eq!(map.detail_rects, [Rect::default(); 3]);
        map.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: tabs[2].x,
            row: tabs[2].y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(
            map.tab, 0,
            "a click on the map opens Overview, even at the old tab position"
        );
        assert!(map.selected_event.is_none());
    }

    #[test]
    fn message_filters_and_expired_events_have_recovery_paths() {
        let mut map = Map::default();
        map.install(graph(false));
        map.selected = "agent:child".into();
        map.detail = true;
        map.tab = 1;
        let theme = Theme::default();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|f| draw(f, &mut map, None, &theme, "Running"))
            .unwrap();
        assert!(screen(&terminal).contains("No captured events"));
        map.selected = "mcp:docs".into();
        map.command("channel unknown");
        terminal
            .draw(|f| draw(f, &mut map, None, &theme, "Running"))
            .unwrap();
        assert!(screen(&terminal).contains("No events match"));
        assert!(screen(&terminal).contains(":map clear"));
        map.command("clear");
        map.selected_event = Some("expired".into());
        terminal
            .draw(|f| draw(f, &mut map, None, &theme, "Running"))
            .unwrap();
        assert!(screen(&terminal).contains("no longer in the captured history"));
        map.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), 10);
        terminal
            .draw(|f| draw(f, &mut map, None, &theme, "Running"))
            .unwrap();
        assert!(!map.event_hits.is_empty());
    }
}
