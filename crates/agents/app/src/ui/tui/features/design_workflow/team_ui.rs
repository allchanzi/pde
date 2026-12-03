//! Team view: who runs this workflow's jobs. The coordinator (elephant) writes,
//! revises and plans; every other job is a goldfish that starts fresh with its
//! own template. Changes are saved into the workflow and apply to the next job.
use super::{
    model::*,
    roles::{Library, MAX_REVIEWERS, Reviewer, Roles},
    ui::{DesignWorkflow, Hit, plain},
};
use crate::presentation::theme::Theme;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
};

/// Rows before the jobs: coordinator, implementer.
const FIXED: usize = 2;

/// Every job a team can run, the team's own setting first, and whether it is on.
fn jobs(team: &Roles, library: &Library) -> Vec<(Reviewer, bool)> {
    let mut out: Vec<(Reviewer, bool)> = library
        .jobs
        .iter()
        .map(|job| {
            team.reviewers
                .iter()
                .find(|r| r.perspective == job.perspective)
                .map_or((job.clone(), false), |r| (r.clone(), true))
        })
        .collect();
    for reviewer in &team.reviewers {
        if !out
            .iter()
            .any(|(j, _)| j.perspective == reviewer.perspective)
        {
            out.push((reviewer.clone(), true));
        }
    }
    out
}

/// The template after (or before) `role`'s; the first choice is the client's defaults.
fn step(library: &Library, role: &Role, forward: bool) -> Role {
    let count = library.templates.len() + 1;
    let current = role
        .template
        .as_ref()
        .and_then(|name| library.templates.iter().position(|(n, _)| n == name))
        .map_or(0, |index| index + 1);
    let next = if forward {
        (current + 1) % count
    } else {
        (current + count - 1) % count
    };
    match next {
        0 => Role::default(),
        index => {
            let (name, role) = &library.templates[index - 1];
            Role {
                template: Some(name.clone()),
                ..role.clone()
            }
        }
    }
}

impl DesignWorkflow {
    fn team(&self) -> Option<(Roles, Library)> {
        let engine = self.engine.as_ref().ok()?;
        Some((engine.roles.clone().ok()?, engine.library.clone().ok()?))
    }
    fn team_rows(&self) -> usize {
        self.team()
            .map_or(FIXED, |(team, library)| FIXED + jobs(&team, &library).len())
    }
    pub(super) fn team_key(&mut self, key: KeyEvent) {
        let last = self.team_rows() - 1;
        let plain = plain(&key);
        match key.code {
            KeyCode::Down | KeyCode::Char('j') if plain => {
                self.team_cursor = (self.team_cursor + 1).min(last)
            }
            KeyCode::Up | KeyCode::Char('k') if plain => {
                self.team_cursor = self.team_cursor.saturating_sub(1)
            }
            KeyCode::Home | KeyCode::Char('g') if plain => self.team_cursor = 0,
            KeyCode::End | KeyCode::Char('G') if plain => self.team_cursor = last,
            KeyCode::Right | KeyCode::Enter | KeyCode::Char('l') => self.team_template(true),
            KeyCode::Left | KeyCode::Char('h') if plain => self.team_template(false),
            KeyCode::Char(' ') => self.team_toggle(),
            KeyCode::Esc => self.go(super::ui::Page::Main),
            _ => {}
        }
    }
    /// Apply `change` to the team and save it into the workflow.
    fn change_team(&mut self, change: impl FnOnce(&mut Roles, &Library) -> Result<String, String>) {
        let Some((mut team, library)) = self.team() else {
            self.fail("The role templates are invalid; fix them first.");
            return;
        };
        let result = change(&mut team, &library).and_then(|done| {
            let engine = self.engine.as_mut().map_err(|e| e.clone())?;
            engine.set_team(team).map(|()| done)
        });
        match result {
            Ok(done) => self.say(done),
            Err(error) => self.fail(error),
        }
    }
    fn team_template(&mut self, forward: bool) {
        let row = self.team_cursor;
        self.change_team(|team, library| match row {
            0 => {
                team.author = step(library, &team.author, forward);
                team.planner = team.author.clone();
                Ok(format!("Coordinator: {}.", team.author.label()))
            }
            1 => {
                team.implementer = step(library, &team.implementer, forward);
                Ok(format!("Implementer: {}.", team.implementer.label()))
            }
            _ => {
                let (job, on) = jobs(team, library)
                    .into_iter()
                    .nth(row - FIXED)
                    .ok_or("Select a job.")?;
                if !on {
                    return Err("Switch the job on with Space first.".into());
                }
                let reviewer = team
                    .reviewers
                    .iter_mut()
                    .find(|r| r.perspective == job.perspective)
                    .ok_or("Select a job.")?;
                reviewer.role = step(library, &reviewer.role, forward);
                Ok(format!(
                    "{}: {}.",
                    job.perspective.title(),
                    reviewer.role.label()
                ))
            }
        });
    }
    fn team_toggle(&mut self) {
        let Some(index) = self.team_cursor.checked_sub(FIXED) else {
            self.fail("Only goldfish jobs switch on and off.");
            return;
        };
        self.change_team(|team, library| {
            let (job, on) = jobs(team, library)
                .into_iter()
                .nth(index)
                .ok_or("Select a job.")?;
            let title = job.perspective.title().to_owned();
            if on {
                if team.reviewers.len() == 1 {
                    return Err("A review needs at least one job.".into());
                }
                team.reviewers.retain(|r| r.perspective != job.perspective);
                Ok(format!("{title} is off."))
            } else if team.reviewers.len() >= MAX_REVIEWERS {
                Err(format!("A review runs at most {MAX_REVIEWERS} jobs."))
            } else {
                team.reviewers.push(job);
                Ok(format!("{title} is on."))
            }
        });
    }

    pub(super) fn draw_team(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let [body, bar] = Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(area);
        let heading = Style::new().fg(theme.blue).add_modifier(Modifier::BOLD);
        let dim = Style::new().fg(theme.subtle);
        let own = self.workflow().is_some_and(|w| w.team.is_some());
        let mut lines = vec![
            Line::styled(
                if own {
                    "This workflow's own team. Changes apply to the next job."
                } else {
                    "Project defaults until you change something here; then the team is this workflow's own."
                },
                dim,
            ),
            Line::from(""),
        ];
        match (
            self.engine.as_ref().map(|e| (&e.roles, &e.library)),
            self.team(),
        ) {
            (Ok(_), Some((team, library))) => {
                let row = |index: usize, name: String, role: &Role| {
                    let label = format!("{name:<36} {}", role.label());
                    if index == self.team_cursor {
                        Line::styled(
                            format!("▶ {label}"),
                            Style::new().fg(theme.base).bg(theme.blue),
                        )
                    } else {
                        Line::from(format!("  {label}"))
                    }
                };
                lines.push(Line::styled(
                    "Elephant: keeps the workflow's thread",
                    heading,
                ));
                lines.push(row(0, "Coordinator (author, planner)".into(), &team.author));
                lines.push(Line::styled("Goldfish: each job starts fresh", heading));
                lines.push(row(
                    1,
                    "Implementer (one per task)".into(),
                    &team.implementer,
                ));
                for (index, (job, on)) in jobs(&team, &library).iter().enumerate() {
                    let mark = if *on { "[x]" } else { "[ ]" };
                    let mut line = row(
                        FIXED + index,
                        format!("{mark} {}", job.perspective.title()),
                        &job.role,
                    );
                    if !on && FIXED + index != self.team_cursor {
                        line = line.style(dim);
                    }
                    lines.push(line);
                }
                lines.push(Line::from(""));
                let names: Vec<_> = library.templates.iter().map(|(n, _)| n.as_str()).collect();
                lines.push(Line::from(vec![
                    Span::styled("Templates: ", heading),
                    Span::raw(if names.is_empty() {
                        "none yet".to_owned()
                    } else {
                        names.join(", ")
                    }),
                ]));
                lines.push(Line::styled(
                    format!(
                        "Defined in {} and the project's {}.",
                        super::roles::global_file()
                            .map_or("~/.config/fleetui/templates.json".into(), |p| p
                                .display()
                                .to_string()),
                        super::roles::FILE
                    ),
                    dim,
                ));
            }
            (Ok((Err(error), _) | (_, Err(error))), _) | (Err(error), _) => {
                lines.push(Line::styled(error.clone(), Style::new().fg(theme.red)));
            }
            (Ok(_), None) => {}
        }
        self.target(body, Hit::Document);
        frame.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .block(theme.block("Team · [j/k] select  [h/l] template  [Space] on/off", true)),
            body,
        );
        let mut chips = self.page_chips();
        chips.push(("│".into(), None));
        chips.extend(self.step_chips());
        self.draw_chips(frame, bar, chips, theme);
    }
}
