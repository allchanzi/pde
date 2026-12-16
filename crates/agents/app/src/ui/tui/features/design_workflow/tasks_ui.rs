//! Tasks view: the approved plan's tasks, their state and their actions. Every
//! action that runs an agent or commands, or changes git, asks first.
use super::{
    model::*,
    ui::{DesignWorkflow, HALF_PAGE, Hit, Page, Pending, ctrl, plain},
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TaskAction {
    Run,
    Stop,
    Merge,
    Discard,
}

impl DesignWorkflow {
    pub fn tasks(&self) -> &[Task] {
        self.workflow()
            .and_then(|w| w.split.as_ref())
            .map_or(&[], |s| &s.tasks)
    }
    pub fn tasks_key(&mut self, key: KeyEvent) {
        let last = self.tasks().len().saturating_sub(1);
        let plain = plain(&key);
        let cursor = match key.code {
            KeyCode::Esc => return self.go(Page::Main),
            KeyCode::Down | KeyCode::Char('j') if plain => (self.tasks_cursor + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') if plain => self.tasks_cursor.saturating_sub(1),
            KeyCode::Home | KeyCode::Char('g') if plain => 0,
            KeyCode::End | KeyCode::Char('G') if plain => last,
            KeyCode::PageDown => {
                self.doc_scroll = self.doc_scroll.saturating_add(HALF_PAGE);
                return;
            }
            KeyCode::PageUp => {
                self.doc_scroll = self.doc_scroll.saturating_sub(HALF_PAGE);
                return;
            }
            _ if ctrl(&key, 'd') => {
                self.doc_scroll = self.doc_scroll.saturating_add(HALF_PAGE);
                return;
            }
            _ if ctrl(&key, 'u') => {
                self.doc_scroll = self.doc_scroll.saturating_sub(HALF_PAGE);
                return;
            }
            KeyCode::Char('p') if plain => return self.task_button(0),
            KeyCode::Char('x') if plain => return self.task_button(1),
            KeyCode::Char('s') if plain => return self.task_button(2),
            KeyCode::Char('m') if plain => return self.task_button(3),
            // Shift: destructive, kept off the plain `d` that defers in Findings.
            KeyCode::Char('D') if plain => return self.task_button(4),
            KeyCode::Char('i') if plain => return self.task_button(5),
            KeyCode::Char('o') if plain => return self.task_button(6),
            _ => return,
        };
        self.select_task(cursor);
    }
    pub fn select_task(&mut self, index: usize) {
        self.tasks_cursor = index;
        self.doc_scroll = 0;
    }
    pub fn task_buttons(&self) -> Vec<String> {
        vec![
            "[p]lan".into(),
            "e[x]ecute".into(),
            "[s]top".into(),
            "[m]erge".into(),
            format!("[{}]iscard", self.shift('D')),
            if self.input_view {
                "[i]nput: on".into()
            } else {
                "[i]nput".into()
            },
            "[o]pen chat".into(),
        ]
    }
    /// Continue the selected task's last implementer conversation in its worktree.
    fn task_chat(&mut self) {
        let Some(task) = self.tasks().get(self.tasks_cursor).cloned() else {
            return self.fail("Select a task.");
        };
        let result = match (&task.agent_run, task.state.active()) {
            (_, true) => Err("The task is running; stop it or wait, then open its chat.".into()),
            (None, _) => Err("The task has not run an implementer yet.".into()),
            (Some(run), _) => match self.engine.as_mut() {
                Ok(engine) => engine.open_chat(run, &task.role, task.path.clone().into()),
                Err(error) => Err(error.clone()),
            },
        };
        if let Err(error) = result {
            self.fail(error);
        }
    }
    /// Check the action now, so a confirmation is only shown for a possible one.
    pub fn task_button(&mut self, index: usize) {
        if index == 5 {
            return self.toggle_input();
        }
        if index == 6 {
            return self.task_chat();
        }
        let selected = self.tasks().get(self.tasks_cursor).cloned();
        let Ok(engine) = self.engine.as_mut() else {
            return;
        };
        engine.refresh_live();
        if index == 0 {
            let ready = engine
                .implementable()
                .map(|_| ())
                .and_then(|()| engine.no_open_worktrees("planning again"));
            match ready {
                Ok(()) => self.confirm = Some(Pending::PlanTasks),
                Err(error) => self.fail(error),
            }
            return;
        }
        let Some(task) = selected else {
            self.fail("There are no tasks yet: [p]lan splits the approved document.");
            return;
        };
        let (action, possible) = match index {
            1 => (TaskAction::Run, engine.runnable(task.number)),
            2 => (
                TaskAction::Stop,
                if task.state.active() {
                    Ok(())
                } else {
                    Err("The task is not running.".into())
                },
            ),
            3 => (
                TaskAction::Merge,
                if task.state == TaskState::Verified {
                    Ok(())
                } else {
                    Err("Only a verified task can be merged.".into())
                },
            ),
            _ => (
                TaskAction::Discard,
                if task.state.active() {
                    Err("Stop the task first.".into())
                } else if !task.worktree {
                    Err("The task has no worktree.".into())
                } else {
                    Ok(())
                },
            ),
        };
        match possible {
            Ok(()) => {
                // The confirmation refers to the top of the detail.
                self.doc_scroll = 0;
                self.confirm = Some(Pending::Task(action, task.number));
            }
            Err(error) => self.fail(error),
        }
    }
    pub fn confirm_task(&mut self, action: TaskAction, number: u32) {
        let Ok(engine) = self.engine.as_mut() else {
            return;
        };
        let (result, done) = match action {
            TaskAction::Run => (engine.run_task(number), "started in its own worktree"),
            TaskAction::Stop => (engine.stop_task(number), "stop requested"),
            TaskAction::Merge => (engine.merge_task(number), "merge started"),
            TaskAction::Discard => (engine.discard_task(number), "discard started"),
        };
        self.report(result, &format!("Task {number}: {done}."));
    }
    pub fn task_question(&self, action: TaskAction, number: u32) -> String {
        let target = self
            .workflow()
            .and_then(|w| w.split.as_ref())
            .map_or("", |s| s.target.as_str());
        match action {
            TaskAction::Run => {
                format!("Run task {number} and its checks unsandboxed? They are listed above.")
            }
            TaskAction::Stop => format!("Stop task {number}? Its worktree stays."),
            TaskAction::Merge => format!(
                "Merge task {number} into {target}? If that moved, it is only updated and verified."
            ),
            TaskAction::Discard => {
                let title = self
                    .tasks()
                    .iter()
                    .find(|t| t.number == number)
                    .map_or("", |t| t.title.as_str());
                format!(
                    "Discard task {number} \"{title}\"? Unmerged work is lost: its worktree and branch go."
                )
            }
        }
    }

    pub(super) fn draw_tasks(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let tasks = self.tasks();
        let list_height = (tasks.len().max(1) as u16 + 2).clamp(3, (area.height / 3).max(3));
        // Without tasks the detail is one hint line, not an empty box.
        let (list_size, detail_size) = if tasks.is_empty() {
            (Constraint::Min(3), Constraint::Length(1))
        } else {
            (Constraint::Length(list_height), Constraint::Min(3))
        };
        let [list, detail, bar] =
            Layout::vertical([list_size, detail_size, Constraint::Length(1)]).areas(area);
        let visible = usize::from(list.height.saturating_sub(2)).max(1);
        let skip = (self.tasks_cursor + 1).saturating_sub(visible);
        self.target(list, Hit::Tasks);
        let lines: Vec<Line> = if tasks.is_empty() {
            vec![Line::from(
                "No tasks yet. Approve the document, then [p]lan splits it into tasks.",
            )]
        } else {
            tasks
                .iter()
                .enumerate()
                .skip(skip)
                .take(visible)
                .map(|(index, task)| {
                    let row = list.y + 1 + (index - skip) as u16;
                    self.target(
                        Rect::new(list.x + 1, row, list.width.saturating_sub(2), 1),
                        Hit::TaskRow(index),
                    );
                    let after = if task.depends.is_empty() {
                        String::new()
                    } else {
                        let numbers: Vec<_> = task.depends.iter().map(u32::to_string).collect();
                        format!(" (after {})", numbers.join(", "))
                    };
                    let progress = if task.progress.is_empty() {
                        String::new()
                    } else {
                        format!(" — {}", task.progress)
                    };
                    let state = format!("{:<11}", task.state.label());
                    let rest = format!(" {} {}{after}{progress}", task.number, task.title);
                    if index == self.tasks_cursor {
                        Line::styled(
                            format!("▶ {state}{rest}"),
                            Style::new().fg(theme.base).bg(theme.blue),
                        )
                    } else {
                        Line::from(vec![
                            Span::raw("  "),
                            Span::styled(state, Self::task_style(task.state, theme)),
                            Span::styled(rest, Style::new().fg(theme.text)),
                        ])
                    }
                })
                .collect()
        };
        frame.render_widget(
            Paragraph::new(lines).block(theme.block("Tasks · [j/k] select", true)),
            list,
        );
        if tasks.is_empty() {
            frame.render_widget(
                Paragraph::new("  Task detail shows here once [p]lan has split the plan.")
                    .style(Style::new().fg(theme.subtle)),
                detail,
            );
            return self.draw_chips(frame, bar, self.bar_chips(), theme);
        }
        self.target(detail, Hit::Document);
        frame.render_widget(
            Paragraph::new(
                tasks
                    .get(self.tasks_cursor)
                    .map(|task| match &task.agent_run {
                        Some(run) if self.input_view => {
                            self.job_input(run, &task.role, &task.args, theme)
                        }
                        _ => self.task_detail(task, theme),
                    })
                    .unwrap_or_default(),
            )
            .wrap(Wrap { trim: false })
            .scroll((self.doc_scroll, 0))
            .style(Style::new().fg(theme.text))
            .block(theme.block("Task detail", false)),
            detail,
        );
        self.draw_chips(frame, bar, self.bar_chips(), theme);
    }
    fn task_style(state: TaskState, theme: &Theme) -> Style {
        Style::new()
            .fg(match state {
                TaskState::Running => theme.yellow,
                TaskState::Verified => theme.blue,
                TaskState::Merged => theme.green,
                TaskState::Failed | TaskState::Interrupted => theme.red,
                TaskState::Planned | TaskState::Stopped => theme.subtle,
            })
            .add_modifier(Modifier::BOLD)
    }
    fn task_detail(&self, task: &Task, theme: &Theme) -> Vec<Line<'static>> {
        let heading = Style::new().fg(theme.blue).add_modifier(Modifier::BOLD);
        let mut lines = Vec::new();
        let mut section = |title: &str, body: &str| {
            if !body.is_empty() {
                lines.push(Line::styled(title.to_owned(), heading));
                lines.extend(body.lines().map(|l| Line::from(format!("  {l}"))));
            }
        };
        // First, so it is on screen while Run and Merge ask.
        section(
            "Checks Factory runs, unsandboxed, with your permissions",
            &task
                .verify
                .iter()
                .map(|c| format!("$ {c}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        if task.agent_run.is_some() {
            lines.extend(Self::limits(&task.role, &task.args, theme));
        }
        if let Some(run) = &task.run {
            lines.extend(self.live_transcript(run, &task.role, theme));
        }
        let mut section = |title: &str, body: &str| {
            if !body.is_empty() {
                lines.push(Line::styled(title.to_owned(), heading));
                lines.extend(body.lines().map(|l| Line::from(format!("  {l}"))));
            }
        };
        section("Problem", task.error.as_deref().unwrap_or(""));
        section("Last failed check", &task.log);
        section("Report", task.summary.as_deref().unwrap_or(""));
        let role = if task.worktree || task.state == TaskState::Merged {
            Some(task.role.clone())
        } else {
            self.engine.as_ref().ok().and_then(|engine| {
                let roles = engine.roles.as_ref().ok()?;
                Some(engine.resolve_role(&roles.implementer))
            })
        };
        section("Model", &role.map(|r| r.label()).unwrap_or_default());
        if task.worktree {
            section("Worktree", &format!("{}\n{}", task.path, task.branch));
        }
        section("Commit", task.commit.as_deref().unwrap_or(""));
        section("Instructions", &task.instructions);
        section("Expected files", &task.files.join("\n"));
        lines
    }
}
