use crate::contracts::State;
use crate::contracts::{Category, Snapshot as Observation};
pub(crate) mod footer;
mod simple;
use super::{config::Config, dispatch::Session, input::Inspector, theme::Theme};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Clear, List, ListItem, Paragraph, Wrap},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Overview,
    Insert,
    Normal,
    Scrollback,
    Inspect,
}
pub(crate) struct View<'a> {
    pub config: &'a Config,
    pub session: Option<&'a Session>,
    pub mode: Mode,
    pub message: &'a str,
    #[allow(dead_code)]
    pub compatibility: &'a str,
    pub quit: bool,
    #[allow(dead_code)]
    pub help: bool,
    pub literal: bool,
    pub copy_mode: bool,
    pub theme: &'a Theme,
    pub inspector: &'a mut Inspector,
    pub observation: Option<&'a Observation>,
}
pub(crate) fn panels(area: Rect, inspect: bool) -> [Rect; 5] {
    let [main, status, hints] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    let [main, inspector] = Layout::vertical(if inspect {
        [Constraint::Percentage(60), Constraint::Percentage(40)]
    } else {
        [Constraint::Min(0), Constraint::Length(0)]
    })
    .areas(main);
    let sidebar = (area.width / 3).min(25);
    let [providers, terminal] =
        Layout::horizontal([Constraint::Length(sidebar), Constraint::Min(0)]).areas(main);
    [providers, terminal, status, hints, inspector]
}
pub(crate) fn panels_for(area: Rect, inspect: bool, direct_active: bool) -> [Rect; 5] {
    simple::panels(area, inspect, direct_active)
}
pub(crate) fn dimensions_for(area: Rect, inspect: bool, direct_active: bool) -> (u16, u16) {
    let terminal = panels_for(area, inspect, direct_active)[1];
    let terminal = if terminal.width == 0 || terminal.height == 0 {
        Rect::new(area.x, area.y, area.width, area.height.saturating_sub(2))
    } else {
        terminal
    };
    let inner = Block::bordered().inner(terminal);
    (inner.height.max(1), inner.width.max(1))
}
pub(crate) use simple::{
    controls as draw_controls, draw as draw_simple, draw_startup_size_notice, menu_item_at,
    startup_item_at, startup_too_small,
};
pub(crate) fn inspector_tab_at(area: Rect, column: u16, row: u16, plain: bool) -> Option<usize> {
    if row != area.y.saturating_add(1) {
        return None;
    }
    let mut left = area.x.saturating_add(1);
    for (index, category) in Category::ALL.iter().enumerate() {
        let width = Span::raw(format!(
            " {} {} ",
            index + 1,
            if plain {
                ["Tools", "Skills", "Agents", "Resources", "Activity"][index]
            } else {
                category.title()
            }
        ))
        .width() as u16;
        if column >= left && column < left.saturating_add(width) {
            return Some(index);
        }
        left = left.saturating_add(width);
    }
    None
}
fn state_color(state: State, theme: &Theme) -> ratatui::style::Color {
    match state {
        State::Running | State::Exited => theme.green,
        State::Starting | State::Stopping => theme.yellow,
        State::Failed | State::Interrupted => theme.red,
        _ => theme.subtle,
    }
}
pub(crate) use crate::features::agent_details::{render_agent_progress, render_inspector};
