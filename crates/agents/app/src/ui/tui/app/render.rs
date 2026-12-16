//! Layout composition consumes feature views; it owns no provider runtime.
use super::*;
use dispatch::Session;
pub(super) struct Render<'a> {
    pub config: &'a Config,
    pub session: Option<&'a Session>,
    pub preview: Option<&'a crate::contracts::Snapshot>,
    pub nav: &'a mut Navigation,
    pub selection: &'a mut selection::Selection,
    pub theme: &'a Theme,
    pub message: &'a str,
    pub compatibility: &'a str,
    pub quit_confirmation: bool,
    pub versions: &'a crate::clients::Versions,
}
pub(super) fn draw(f: &mut ratatui::Frame<'_>, view: Render<'_>) {
    let Render {
        config,
        session,
        preview,
        nav,
        selection,
        theme,
        message,
        compatibility,
        quit_confirmation,
        versions,
    } = view;

    if session.is_none() && ui::startup_too_small(f.area().as_size()) {
        ui::draw_startup_size_notice(f);
        selection.capture(f.buffer_mut(), ratatui::layout::Rect::default());
        return;
    }
    // Design-workflow jobs appear as agents on the map and in agent views.
    let base = session.map(|s| s.observation.snapshot()).or(preview);
    let overlaid = nav
        .workflow
        .as_ref()
        .map(|w| w.map_overlay())
        .filter(|(records, _)| !records.is_empty())
        .and_then(|(records, calls)| {
            base.map(|snapshot| {
                let mut snapshot = snapshot.clone();
                snapshot.agent_records.extend(records);
                snapshot.communications.extend(calls);
                snapshot
            })
        });
    let view = ui::View {
        config,
        session,
        mode: nav.mode(),
        message,
        compatibility,
        quit: quit_confirmation,
        help: false,
        literal: nav.literal,
        copy_mode: nav.copy_mode,
        theme,
        inspector: &mut nav.inspector,
        observation: overlaid.as_ref().or(base),
    };
    if nav.workflow_visible
        && !nav.editor.map.active
        && let Some(workflow) = nav.workflow.as_mut()
    {
        let area = f.area();
        let body =
            ratatui::layout::Rect::new(area.x, area.y, area.width, area.height.saturating_sub(1));
        workflow.plain = config.ui.footer_plain;
        workflow.draw(f, body, theme);
    } else if nav.editor.map.active && !quit_confirmation {
        let process = session
            .map(|s| format!("Main process: {:?}", s.state()))
            .unwrap_or_else(|| "Session has not started".into());
        map::draw(f, &mut nav.editor.map, view.observation, theme, &process);
        if config.ui.vim {
            vim::map_overlay(f, &nav.editor, theme);
        }
    } else if config.ui.vim {
        vim::draw(f, view, &mut nav.editor, &nav.ux, versions);
    } else {
        ui::draw_simple(f, view, &nav.ux, versions);
    }
    let area = f.area();
    if area.width >= 30 && area.height > 0 && !nav.workflow_visible {
        f.render_widget(
            ratatui::widgets::Paragraph::new(if nav.editor.map.active {
                "Alt+m Term"
            } else {
                "[Alt+m Map]"
            })
            .style(ratatui::style::Style::new().fg(theme.blue)),
            ratatui::layout::Rect::new(area.right() - 26, area.y, 12, 1),
        );
    }
    if !quit_confirmation {
        guidance::draw_hints(f, nav, config, theme);
    }
    let form_insert = nav.ux.setup.insert;
    let overlay_area = ui::draw_controls(
        f,
        &mut nav.ux,
        config,
        session,
        theme,
        nav.help,
        form_insert,
    );
    let text_area = if let Some(area) = overlay_area {
        area
    } else if quit_confirmation {
        ratatui::layout::Rect::default()
    } else if nav.workflow_visible && !nav.editor.map.active {
        nav.workflow
            .as_ref()
            .map(|workflow| workflow.text_area.get())
            .unwrap_or_default()
    } else if nav.editor.map.active {
        nav.editor.map.text_area()
    } else if config.ui.vim {
        nav.editor.text_area()
    } else {
        let areas = ui::panels_for(f.area(), nav.inspector.show_history(), session.is_some());
        ratatui::widgets::Block::bordered().inner(if nav.mode() == ui::Mode::Inspect {
            areas[4]
        } else {
            areas[1]
        })
    };
    selection.capture(f.buffer_mut(), text_area);
    selection.paint(
        f,
        ratatui::style::Style::new()
            .fg(theme.surface)
            .bg(theme.blue),
    );
}
