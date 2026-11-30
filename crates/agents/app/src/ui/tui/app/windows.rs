//! Shared window geometry for both keymaps. A compact screen shows one window.
use ratatui::layout::{Constraint, Layout, Rect};
pub(crate) fn work(
    area: Rect,
    auxiliary: bool,
    focus_terminal: bool,
    maximized: bool,
    height: u16,
) -> [Rect; 2] {
    if !auxiliary {
        return [area, Rect::default()];
    }
    if area.width < 100 || area.height < 28 || maximized {
        return if focus_terminal {
            [area, Rect::default()]
        } else {
            [Rect::default(), area]
        };
    }
    Layout::vertical([
        Constraint::Min(8),
        Constraint::Length((area.height * height / 100).max(14).min(area.height)),
    ])
    .areas(area)
}
