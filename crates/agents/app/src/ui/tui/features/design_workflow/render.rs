//! Workflow drawing. Focus, state and warnings are always shown as text, not color alone.
use super::{
    model::*,
    ui::{DesignWorkflow, Hit, JobRow, Page, Stop, VIEWS},
};
use crate::presentation::{cut_end, theme::Theme};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph, Wrap},
};

fn buttons(labels: &[String], cursor: Option<usize>, theme: &Theme) -> Line<'static> {
    let mut spans = Vec::new();
    for (index, label) in labels.iter().enumerate() {
        let focused = cursor == Some(index);
        // A "(blocked)" label is shown disabled; activating it explains why.
        if label.ends_with("(blocked)") {
            spans.push(Span::styled(
                format!("{}[{label}]", if focused { "▶" } else { " " }),
                Style::new()
                    .fg(theme.subtle)
                    .add_modifier(Modifier::CROSSED_OUT.union(if focused {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    })),
            ));
            spans.push(Span::raw(" "));
            continue;
        }
        let text = if focused {
            format!("▶[{label}]")
        } else {
            format!(" [{label}]")
        };
        spans.push(Span::styled(
            text,
            if focused {
                Style::new()
                    .fg(theme.base)
                    .bg(theme.blue)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(theme.blue)
            },
        ));
        spans.push(Span::raw(" "));
    }
    Line::from(spans)
}

/// A clickable label as drawn: labels that carry their key (`[a]ccept`,
/// `[Enter] Start`) are shown as they are, plain form buttons in brackets.
fn chip(label: &str) -> String {
    if label.contains('[') {
        format!(" {label}")
    } else {
        format!(" [{label}]")
    }
}

/// Screen cells of each button drawn by `buttons` at `area`, `offset` cells in.
fn button_rects(labels: &[String], area: Rect, offset: u16) -> Vec<Rect> {
    let mut x = area.x.saturating_add(offset);
    let mut rects = Vec::new();
    for label in labels {
        let width = Span::raw(chip(label)).width() as u16;
        let visible = width.min(area.right().saturating_sub(x));
        rects.push(Rect::new(x, area.y, visible, 1));
        x = x.saturating_add(width + 1);
    }
    rects
}

/// Greedy word wrap by display width; explicit newlines are kept.
fn wrap(text: &str, width: u16) -> Vec<String> {
    let width = usize::from(width.max(1));
    let mut out = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split(' ') {
            let candidate = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if Span::raw(candidate.as_str()).width() <= width || line.is_empty() {
                line = candidate;
            } else {
                out.push(std::mem::take(&mut line));
                line = word.to_owned();
            }
            while Span::raw(line.as_str()).width() > width {
                let cut: String = line.chars().take(width).collect();
                line = line.chars().skip(width).collect();
                out.push(cut);
            }
        }
        out.push(line);
    }
    out
}

fn severity_style(severity: Severity, theme: &Theme) -> Style {
    match severity {
        Severity::Blocker => Style::new().fg(theme.red).add_modifier(Modifier::BOLD),
        Severity::Major => Style::new().fg(theme.yellow).add_modifier(Modifier::BOLD),
        Severity::Minor => Style::new().fg(theme.blue),
        Severity::Note => Style::new().fg(theme.subtle),
    }
}
fn severity_glyph(severity: Severity) -> &'static str {
    match severity {
        Severity::Blocker => "◆",
        Severity::Major => "▲",
        Severity::Minor => "△",
        Severity::Note => "·",
    }
}
fn decision_span(decision: Decision, theme: &Theme) -> Span<'static> {
    let (text, color) = match decision {
        Decision::Undecided => ("? open    ", theme.yellow),
        Decision::Accepted => ("✓ accepted", theme.green),
        Decision::Rejected => ("✗ rejected", theme.subtle),
        Decision::Deferred => ("⧗ deferred", theme.blue),
    };
    Span::styled(text, Style::new().fg(color))
}
fn state_style(state: JobState, theme: &Theme) -> Style {
    Style::new()
        .fg(match state {
            JobState::Queued | JobState::Running => theme.yellow,
            JobState::Succeeded => theme.green,
            JobState::Cancelled => theme.subtle,
            JobState::Failed | JobState::Interrupted => theme.red,
        })
        .add_modifier(Modifier::BOLD)
}
/// Color of the leading `STATE:` word of a status line.
fn status_style(status: &str, theme: &Theme) -> Style {
    let word = status.split(':').next().unwrap_or("");
    let color = if word.starts_with("RUNNING")
        || word.starts_with("QUEUED")
        || word.ends_with("RUNNING")
        || word.starts_with("DECIDE")
    {
        theme.yellow
    } else if ["REVIEW COMPLETE", "DRAFT READY", "APPROVED", "HANDED OFF"]
        .iter()
        .any(|w| word.starts_with(w))
    {
        theme.green
    } else if [
        "PARTIAL",
        "INTERRUPTED",
        "AUTHOR FAILED",
        "AUTHOR INTERRUPTED",
    ]
    .iter()
    .any(|w| word.starts_with(w))
    {
        theme.red
    } else {
        theme.blue
    };
    Style::new().fg(color).add_modifier(Modifier::BOLD)
}
/// `spans` within `width` cells; the cut one ends in "…".
fn clip(spans: Vec<Span<'static>>, width: usize) -> Vec<Span<'static>> {
    let mut room = width;
    let mut out = Vec::new();
    for span in spans {
        if span.width() > room {
            out.push(Span::styled(cut_end(&span.content, room), span.style));
            break;
        }
        room -= span.width();
        out.push(span);
    }
    out
}

/// `left`, then `right` flush right. Left text (tabs, status) is never
/// overdrawn: `right` is shortened with "…", or dropped when too little is left.
fn padded(left: Vec<Span<'static>>, right: Vec<Span<'static>>, width: u16) -> Line<'static> {
    let left = clip(left, usize::from(width));
    // Two cells keep the right-hand counts visibly apart from the left text.
    let free = usize::from(width).saturating_sub(left.iter().map(Span::width).sum::<usize>() + 2);
    let right = if free < 12 {
        Vec::new()
    } else {
        clip(right, free)
    };
    let used: usize = left.iter().chain(right.iter()).map(Span::width).sum();
    let mut spans = left;
    spans.push(Span::raw(
        " ".repeat(usize::from(width).saturating_sub(used).max(1)),
    ));
    spans.extend(right);
    Line::from(spans)
}

/// Header line kinds: ▲ needs attention, ○ expected and muted, • information.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Info,
    Muted,
    Warn,
}

fn short(digest: &str) -> &str {
    &digest[..digest.len().min(12)]
}

impl DesignWorkflow {
    /// The newest lines of a job's stream under a heading; nothing before it writes any.
    pub(super) fn live_transcript(
        &self,
        job: &str,
        role: &Role,
        theme: &Theme,
    ) -> Vec<Line<'static>> {
        const SHOWN: usize = 40;
        let Ok(engine) = self.engine.as_ref() else {
            return Vec::new();
        };
        let all = engine.transcript(job, role.provider(), false);
        if all.is_empty() {
            return Vec::new();
        }
        let mut lines = vec![Line::styled(
            format!(
                "Live transcript · last {} of {} line(s)",
                all.len().min(SHOWN),
                all.len()
            ),
            Style::new().fg(theme.blue).add_modifier(Modifier::BOLD),
        )];
        lines.extend(all[all.len().saturating_sub(SHOWN)..].iter().map(|l| {
            let style = match l.trim_start().chars().next() {
                Some('▸') => Style::new().fg(theme.text),
                Some('✗') => Style::new().fg(theme.red),
                _ => Style::new().fg(theme.subtle),
            };
            Line::styled(format!("  {l}"), style)
        }));
        lines.push(Line::from(""));
        lines
    }
    /// What the job's agent may and may not do, read from the arguments it ran with.
    pub(super) fn limits(role: &Role, args: &[String], theme: &Theme) -> Vec<Line<'static>> {
        let mut lines = vec![Line::styled(
            format!("Limits · {}", role.label()),
            Style::new().fg(theme.blue).add_modifier(Modifier::BOLD),
        )];
        if args.is_empty() {
            lines.push(Line::styled(
                "  Shown once the job has started.",
                Style::new().fg(theme.subtle),
            ));
        }
        lines.extend(
            role.provider()
                .client()
                .jobs()
                .limits(args)
                .into_iter()
                .map(|l| Line::from(format!("  {l}"))),
        );
        lines.push(Line::from(""));
        lines
    }
    /// Everything Factory sent to the model for one job, and what came back to it, unshortened.
    pub(super) fn job_input(
        &self,
        job: &str,
        role: &Role,
        args: &[String],
        theme: &Theme,
    ) -> Vec<Line<'static>> {
        let Ok(engine) = self.engine.as_ref() else {
            return Vec::new();
        };
        let heading = Style::new().fg(theme.blue).add_modifier(Modifier::BOLD);
        let dim = Style::new().fg(theme.subtle);
        let mut lines = vec![
            Line::styled(
                "Input sent to the model · [i] back to the overview",
                heading,
            ),
            Line::from(""),
            Line::styled(format!("Model · {}", role.label()), heading),
            Line::styled("Command", heading),
            Line::from(format!(
                "  {} {}",
                role.provider().program(),
                if args.is_empty() {
                    "(not started yet)".to_owned()
                } else {
                    args.join(" ")
                }
            )),
            Line::from(""),
            Line::styled("API requests the CLI sent (system prompt, tools)", heading),
        ];
        match engine.job_requests(job, role.provider()) {
            None => lines.push(Line::styled(
                format!(
                    "  Not captured for {}: its system prompt and tool definitions are not shown.",
                    role.provider().name()
                ),
                dim,
            )),
            Some(requests) if requests.is_empty() => {
                lines.push(Line::styled("  None captured yet.", dim))
            }
            Some(requests) => lines.extend(requests.into_iter().map(Line::from)),
        }
        lines.push(Line::from(""));
        lines.push(Line::styled("Prompt (stdin, exact)", heading));
        match engine.job_prompt(job) {
            Ok(prompt) => lines.extend(prompt.lines().map(|l| Line::from(l.to_owned()))),
            Err(error) => lines.push(Line::styled(format!("  {error}"), dim)),
        }
        lines.push(Line::from(""));
        lines.push(Line::styled(
            "Model turns: replies, tool calls and tool results",
            heading,
        ));
        let turns = engine.transcript(job, role.provider(), true);
        if turns.is_empty() {
            lines.push(Line::styled("  Nothing recorded yet.", dim));
        }
        lines.extend(turns.into_iter().map(Line::from));
        lines
    }
    pub(super) fn target(&self, rect: Rect, hit: Hit) {
        if rect.width > 0 && rect.height > 0 {
            self.hits.borrow_mut().push((rect, hit));
        }
    }
    pub fn draw(&mut self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        self.text_area.set(Rect::default());
        self.hits.borrow_mut().clear();
        self.set_size(area.width, area.height);
        frame.render_widget(Clear, area);
        frame.render_widget(Paragraph::new("").style(Style::new().bg(theme.base)), area);
        if self.too_small {
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from("Design workflow"),
                    Line::from(""),
                    Line::from(format!(
                        "The window is too small ({}x{}); the workflow needs at least 60x16.",
                        area.width, area.height
                    )),
                    Line::from(
                        "Background jobs continue. Enlarge the window or press Esc to close.",
                    ),
                ])
                .wrap(Wrap { trim: false })
                .style(Style::new().fg(theme.text)),
                area,
            );
            return;
        }
        let [header, body] =
            Layout::vertical([Constraint::Length(4), Constraint::Min(1)]).areas(area);
        self.text_area.set(Block::bordered().inner(body));
        self.draw_header(frame, header, theme);
        match self.page {
            Page::Start => self.draw_start(frame, body, theme),
            Page::Brief | Page::Import | Page::Questions | Page::Feedback | Page::Stack => {
                self.draw_form(frame, body, theme)
            }
            Page::Main => self.draw_main(frame, body, theme),
            Page::Document => self.draw_document(frame, body, theme),
            Page::ReviewConfirm | Page::Approve => self.draw_confirm(frame, body, theme),
            Page::Implement => self.draw_implement(frame, body, theme),
            Page::Jobs => self.draw_jobs(frame, body, theme),
            Page::BriefView => self.draw_brief(frame, body, theme),
            Page::Tasks => self.draw_tasks(frame, body, theme),
            Page::Team => self.draw_team(frame, body, theme),
        }
    }

    /// One-line review/author status, e.g. "RUNNING: Architecture; done 1/3".
    pub fn status(&self) -> String {
        let Some(workflow) = self.workflow() else {
            return "No workflow yet".into();
        };
        if let Some(job) = workflow.active_author() {
            return format!("{}: author {}", job.state.label(), job.kind.label());
        }
        if workflow.active_attempt().is_none()
            && let Ok(engine) = self.engine.as_ref()
            && let Some((approval, true)) = engine.approval()
        {
            return match engine.handoff() {
                Some(handoff) => format!(
                    "HANDED OFF: v{} went to the {}; follow the implementation there",
                    handoff.revision, handoff.target
                ),
                None => format!(
                    "APPROVED: v{} — [I]mplement hands the plan to the assistant",
                    approval.revision
                ),
            };
        }
        let running: Vec<&Task> = workflow
            .split
            .iter()
            .flat_map(|s| &s.tasks)
            .filter(|t| t.state.active())
            .collect();
        if let [task, rest @ ..] = running.as_slice() {
            let more = if rest.is_empty() {
                String::new()
            } else {
                format!(" (+{} more)", rest.len())
            };
            return format!(
                "RUNNING: task {}{more} — [5] Tasks shows progress",
                task.number
            );
        }
        if let Some(attempt) = workflow.attempts.last() {
            let done = attempt
                .checks
                .iter()
                .filter(|c| c.state == JobState::Succeeded)
                .count();
            let total = attempt.checks.len();
            if let Some(check) = attempt.checks.iter().find(|c| c.state == JobState::Running) {
                return format!(
                    "RUNNING: {}; done {done}/{total} — [4] Jobs shows progress",
                    check.perspective.title()
                );
            }
            if attempt.checks.iter().any(|c| c.state == JobState::Queued) {
                return format!("QUEUED; done {done}/{total}");
            }
            if done == total {
                let findings: Vec<_> = workflow
                    .findings
                    .iter()
                    .filter(|f| f.revision == attempt.revision)
                    .collect();
                let decided = findings
                    .iter()
                    .filter(|f| f.decision != Decision::Undecided)
                    .count();
                let all = findings.len();
                // The next action while findings wait; "complete" only once all are decided.
                return if decided < all {
                    let filled = decided * 10 / all;
                    format!(
                        "DECIDE  [{}{}] {decided}/{all} decided",
                        "█".repeat(filled),
                        "░".repeat(10 - filled)
                    )
                } else {
                    format!(
                        "REVIEW COMPLETE: {done}/{total} — [{}]rite revision or [{}]pprove",
                        self.shift('W'),
                        self.shift('A')
                    )
                };
            }
            let interrupted = attempt
                .checks
                .iter()
                .any(|c| c.state == JobState::Interrupted);
            return format!(
                "{}: {done}/{total} succeeded; [4] Jobs → re[t]ry runs the rest",
                if interrupted {
                    "INTERRUPTED"
                } else {
                    "PARTIAL"
                }
            );
        }
        if let Some(job) = workflow.author_jobs.last()
            && job.state != JobState::Succeeded
        {
            return format!(
                "AUTHOR {}: {}",
                job.state.label(),
                job.error.clone().unwrap_or_default()
            );
        }
        if workflow.pending_questions().is_some() {
            return "AUTHOR QUESTIONS: [W] Answer questions".into();
        }
        if workflow.revisions.is_empty() {
            let engine = self.engine.as_ref().ok();
            return if engine.is_some_and(|e| e.is_skeleton()) {
                format!(
                    "BRIEF SAVED: skeleton at {} — edit it, or [W]rite draft",
                    workflow.document
                )
            } else if engine.is_some_and(|e| e.live.document.is_some()) {
                format!(
                    "BRIEF SAVED: {} has your edits — [R]eview it, or [W]rite draft builds on it",
                    workflow.document
                )
            } else {
                format!(
                    "BRIEF SAVED: no draft yet — [W]rite draft creates {}",
                    workflow.document
                )
            };
        }
        "DRAFT READY: not reviewed — [R]eview starts the reviewers".into()
    }

    fn warnings(&self) -> Vec<(String, Tone)> {
        let Ok(engine) = self.engine.as_ref() else {
            return Vec::new();
        };
        let Some(workflow) = engine.workflow.as_ref() else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        if let Some(error) = &engine.live.error {
            if workflow.revisions.is_empty() && workflow.active_author().is_none() {
                // Expected before the first draft: explain, do not alarm.
                lines.push((
                    format!(
                        "Document not created yet: the draft will write {}.",
                        workflow.document
                    ),
                    Tone::Info,
                ));
            } else if workflow.revisions.is_empty() {
                lines.push((
                    format!(
                        "Drafting: {} is written when the draft finishes.",
                        workflow.document
                    ),
                    Tone::Info,
                ));
            } else if *error == format!("{} does not exist.", workflow.document) {
                // Expected until the revision is exported; not an alarm.
                lines.push(("document not written yet — [e] in Jobs".into(), Tone::Muted));
            } else {
                lines.push((format!("DOCUMENT: {error}"), Tone::Warn));
            }
        }
        if let Some(attempt) = workflow.attempts.last() {
            let changed = engine.live.document.as_deref() != Some(attempt.document_digest.as_str())
                && engine.live.document.is_some();
            if changed {
                lines.push((
                    format!(
                        "STALE: the working document changed after Review {} froze v{} ({}).",
                        attempt.number,
                        attempt.revision,
                        short(&attempt.document_digest)
                    ),
                    Tone::Warn,
                ));
            }
            if !engine.live.evidence_changed.is_empty() {
                lines.push((
                    format!(
                        "STALE: evidence changed since Review {}: {}",
                        attempt.number,
                        engine.live.evidence_changed.join(", ")
                    ),
                    Tone::Warn,
                ));
            }
        }
        // A current approval is in the status line; only a stale one warns.
        if let Some((approval, false)) = engine.approval() {
            lines.push((
                format!(
                    "APPROVAL NOT CURRENT: v{} was approved; the working document has changed.",
                    approval.revision
                ),
                Tone::Warn,
            ));
        }
        lines
    }

    fn draw_header(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let workflow = self.workflow();
        // Line 1: the view tabs, then document and revision on the right.
        // All five tabs fit the minimum width without the spaced separators.
        let narrow = area.width < 80;
        let separator = if narrow { " " } else { " · " };
        let mut tabs = vec![Span::styled("◆ ", Style::new().fg(theme.blue))];
        let mut x = area.x + 2;
        for (index, (page, name)) in VIEWS.iter().enumerate() {
            let active = self.page == *page;
            // ▶ marks the active tab without color.
            let label = if active {
                format!("▶[{}] {name}", index + 1)
            } else {
                format!("[{}] {name}", index + 1)
            };
            let width = Span::raw(label.as_str()).width() as u16;
            self.target(Rect::new(x, area.y, width, 1), Hit::Tab(index));
            x = x.saturating_add(width + separator.chars().count() as u16);
            tabs.push(Span::styled(
                label,
                if active {
                    Style::new()
                        .fg(theme.base)
                        .bg(theme.blue)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::new().fg(theme.blue)
                },
            ));
            tabs.push(Span::styled(separator, Style::new().fg(theme.subtle)));
        }
        tabs.pop();
        let revision = self.shown_revision();
        let attempt = workflow.and_then(|w| {
            w.attempts
                .iter()
                .rev()
                .find(|a| Some(a.revision) == revision)
                .map(|a| a.number)
        });
        let document = workflow.map_or("new workflow", |w| w.document.as_str());
        let right = match (revision, attempt) {
            (Some(r), Some(a)) => format!("{document} · v{r} / Review {a}"),
            (Some(r), None) => format!("{document} · v{r} / not reviewed"),
            _ => format!("{document} · no document yet"),
        };
        let counts = workflow.map(|w| {
            let shown: Vec<_> = w
                .findings
                .iter()
                .filter(|f| Some(f.revision) == revision)
                .collect();
            let count = |d: Decision| shown.iter().filter(|f| f.decision == d).count();
            vec![
                (format!("Open {}", count(Decision::Undecided)), theme.yellow),
                (
                    format!("Accepted {}", count(Decision::Accepted)),
                    theme.green,
                ),
                (
                    format!("Rejected {}", count(Decision::Rejected)),
                    theme.subtle,
                ),
                (
                    format!("Deferred {}", count(Decision::Deferred)),
                    theme.blue,
                ),
            ]
        });
        let status = self.status();
        // Shape carries the state too: ◐ waits on you, ✓ done, ● anything else.
        let glyph = if status.starts_with("DECIDE") {
            "◐"
        } else if status.starts_with("REVIEW COMPLETE") {
            "✓"
        } else {
            "●"
        };
        let (word, rest) = match status.split_once(':') {
            Some((word, rest)) => (format!("{glyph} {word}"), format!(":{rest}")),
            None => (format!("{glyph} {status}"), String::new()),
        };
        let mut count_spans = Vec::new();
        for (index, (text, color)) in counts.unwrap_or_default().into_iter().enumerate() {
            if index > 0 {
                count_spans.push(Span::styled(" · ", Style::new().fg(theme.subtle)));
            }
            count_spans.push(Span::styled(text, Style::new().fg(color)));
        }
        let mut lines = vec![
            padded(
                tabs,
                vec![Span::styled(right, Style::new().fg(theme.text))],
                area.width,
            ),
            padded(
                vec![
                    Span::styled(word, status_style(&status, theme)),
                    Span::styled(rest, Style::new().fg(theme.text)),
                ],
                count_spans,
                area.width,
            ),
        ];
        // Line 3 keeps warnings; messages never push them off. Line 4 is the
        // latest message, or a second warning when there is none.
        let warnings = self.warnings();
        let mut message: Option<(String, Tone)> = if !self.notice.is_empty() {
            let tone = if self.notice_error {
                Tone::Warn
            } else {
                Tone::Info
            };
            Some((self.notice.clone(), tone))
        } else if self.new_findings > 0 && self.page == Page::Main {
            Some((
                format!("{} new finding(s) arrived.", self.new_findings),
                Tone::Info,
            ))
        } else {
            None
        };
        let mut rows: Vec<(String, Tone)> = Vec::new();
        let mut rest = warnings.into_iter();
        if let Some(first) = rest.next() {
            rows.push(first);
        }
        match message.take() {
            Some(message) => rows.push(message),
            None => {
                let more: Vec<_> = rest.collect();
                match more.len() {
                    0 => {}
                    1 => rows.push(more.into_iter().next().unwrap()),
                    n => rows.push((
                        format!("{} (+{} more warning(s))", more[0].0, n - 1),
                        more[0].1,
                    )),
                }
            }
        }
        for (text, tone) in rows {
            let (lead, mark, color) = match tone {
                Tone::Warn => ("▲ ", theme.red, theme.red),
                Tone::Muted => ("○ ", theme.yellow, theme.subtle),
                Tone::Info => ("• ", theme.green, theme.text),
            };
            lines.push(Line::from(clip(
                vec![
                    Span::styled(lead, Style::new().fg(mark)),
                    Span::styled(text, Style::new().fg(color)),
                ],
                usize::from(area.width),
            )));
        }
        frame.render_widget(Paragraph::new(lines), area);
    }

    /// One line of clickable labels; `None` hits are plain separators. A
    /// pending confirmation replaces the line, where the eyes already are.
    pub(super) fn draw_chips(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        chips: Vec<(String, Option<Hit>)>,
        theme: &Theme,
    ) {
        if let Some(question) = self.confirm_text() {
            // Keys first: a long question is cut at the right edge, never the keys.
            let lead = "▲ ";
            let yes = "[y] Yes";
            let no = "[n] No";
            let x = area.x + Span::raw(lead).width() as u16;
            let yes_width = Span::raw(yes).width() as u16;
            self.target(Rect::new(x, area.y, yes_width, 1), Hit::ConfirmYes);
            self.target(
                Rect::new(x + yes_width + 2, area.y, Span::raw(no).width() as u16, 1),
                Hit::ConfirmNo,
            );
            let warn = Style::new().fg(theme.yellow).add_modifier(Modifier::BOLD);
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(lead, warn),
                    Span::styled(
                        yes,
                        Style::new()
                            .fg(theme.base)
                            .bg(theme.yellow)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw("  "),
                    Span::styled(no, Style::new().fg(theme.blue)),
                    Span::styled(format!("   {question}"), warn),
                ])),
                area,
            );
            return;
        }
        let text = |label: &str, hit: &Option<Hit>| match hit {
            Some(_) => format!("{} ", chip(label)),
            None => format!(" {label} "),
        };
        let total: usize = chips
            .iter()
            .map(|(label, hit)| Span::raw(text(label, hit)).width())
            .sum();
        let mut chips = chips;
        // Too wide: the "Selected job:"/"Workflow:" captions go before any key.
        if total > usize::from(area.width) {
            chips.retain(|(label, hit)| hit.is_some() || !label.ends_with(':'));
        }
        let mut spans = Vec::new();
        let mut keys = 0;
        let mut x = area.x;
        for (label, hit) in chips {
            let text = text(&label, &hit);
            let width = Span::raw(text.as_str()).width() as u16;
            // Whole labels only: the first one that does not fit ends the line.
            if x.saturating_add(width) > area.right() {
                break;
            }
            if let Some(hit) = hit.clone() {
                self.target(Rect::new(x, area.y, width, 1), hit);
            }
            x = x.saturating_add(width);
            let style = if hit.is_none() {
                Style::new().fg(theme.subtle)
            } else if label.ends_with("(blocked)") {
                Style::new()
                    .fg(theme.subtle)
                    .add_modifier(Modifier::CROSSED_OUT)
            } else {
                Style::new().fg(theme.blue)
            };
            spans.push(Span::styled(text, style));
            if hit.is_some() {
                keys = spans.len();
            }
        }
        // No caption or separator dangles after the last key shown.
        spans.truncate(keys);
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }
    /// The workflow steps, shown at the bottom of every view.
    /// Steps of the whole workflow, named so they read apart from one job's actions.
    pub(super) fn step_chips(&self) -> Vec<(String, Option<Hit>)> {
        let steps: Vec<_> = self
            .bar()
            .into_iter()
            .enumerate()
            .map(|(index, (label, _))| (label, Some(Hit::Bar(index))))
            .collect();
        Self::labelled("Workflow:", steps)
    }
    pub(super) fn page_chips(&self) -> Vec<(String, Option<Hit>)> {
        let buttons: Vec<_> = self
            .page_buttons()
            .into_iter()
            .enumerate()
            .map(|(index, label)| (label, Some(Hit::PageButton(index))))
            .collect();
        match self.page {
            Page::Jobs => Self::labelled("Selected job:", buttons),
            Page::Tasks => Self::labelled("Selected task:", buttons),
            _ => buttons,
        }
    }
    /// The selected item's actions, a separator only when there are any, then the steps.
    pub(super) fn bar_chips(&self) -> Vec<(String, Option<Hit>)> {
        let mut chips = self.page_chips();
        if !chips.is_empty() {
            chips.push(("│".into(), None));
        }
        chips.extend(self.step_chips());
        chips
    }
    fn labelled(label: &str, chips: Vec<(String, Option<Hit>)>) -> Vec<(String, Option<Hit>)> {
        if chips.is_empty() {
            return chips;
        }
        std::iter::once((label.to_owned(), None))
            .chain(chips)
            .collect()
    }

    fn draw_start(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let block = theme.block("Design workflow", true);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let mut info: Vec<(String, Style)> = vec![
            (
                "Start or continue a design workflow for this project.".into(),
                Style::new().fg(theme.text),
            ),
            (
                "New brief: describe the task; the author drafts a Markdown design document. Existing document: review a .md file you already have."
                    .into(),
                Style::new().fg(theme.subtle),
            ),
            (String::new(), Style::new()),
        ];
        let error = Style::new().fg(theme.red);
        match &self.engine {
            Err(message) => {
                info.push((format!("ERROR: {message}"), error));
                info.push((String::new(), Style::new()));
            }
            Ok(engine) => {
                if let Some(message) = &engine.load_error {
                    info.push((format!("ERROR: {message}"), error));
                    info.push((String::new(), Style::new()));
                }
                if let Some(workflow) = &engine.workflow {
                    info.push((
                        format!(
                            "Saved: \"{}\" — {} revision(s), {} review attempt(s), {} finding(s).",
                            workflow.title,
                            workflow.revisions.len(),
                            workflow.attempts.len(),
                            workflow.findings.len()
                        ),
                        Style::new().fg(theme.text),
                    ));
                    info.push((
                        "New brief or Existing document archives it (kept on disk).".into(),
                        Style::new().fg(theme.subtle),
                    ));
                    info.push((String::new(), Style::new()));
                }
            }
        }
        let mut lines = Vec::new();
        for (text, style) in info {
            for part in wrap(&text, inner.width) {
                lines.push(Line::styled(part, style));
            }
        }
        let options = self.start_options();
        let mut rows: Vec<String> = options.iter().map(|o| (*o).to_owned()).collect();
        for pending in &self.fixes {
            let fix = &pending.fix;
            let started = pending.started.get(..16).unwrap_or(&pending.started);
            let place = if self.fix_elsewhere(fix) {
                format!(" · for {}", fix.project)
            } else {
                String::new()
            };
            rows.push(format!("{} · {} · {started}{place}", fix.title, fix.source));
        }
        let (text, color) = match &self.fixes_error {
            Some(error) => (format!("Fix inbox: {error}"), theme.subtle),
            None => (
                format!(
                    "Fix inbox ({}) — sent from sentui and gtui",
                    self.fixes.len()
                ),
                theme.text,
            ),
        };
        // Goes above the first fix, or last when the inbox is empty.
        let mut heading = Some([Line::raw(""), Line::styled(text, Style::new().fg(color))]);
        for (index, option) in rows.iter().enumerate() {
            if index == options.len() {
                lines.extend(heading.take().into_iter().flatten());
            }
            let focused = index == self.start_cursor;
            let row = inner.y.saturating_add(lines.len() as u16);
            if row < inner.bottom() {
                self.target(Rect::new(inner.x, row, inner.width, 1), Hit::Start(index));
            }
            lines.push(Line::styled(
                format!("{} {option}", if focused { "▶" } else { " " }),
                if focused {
                    Style::new().fg(theme.base).bg(theme.blue)
                } else {
                    Style::new().fg(theme.text)
                },
            ));
        }
        lines.extend(heading.into_iter().flatten());
        frame.render_widget(Paragraph::new(lines), inner);
    }

    /// Explanation shown under a form field, if any.
    fn field_hint(&self, index: usize) -> Option<String> {
        let context = "Project files the author reads; reviewers get a frozen copy. Example: src/main.rs or docs/spec.md. Leave empty if none.";
        match (self.page, index) {
            (Page::Brief, 1) => {
                let typed = self.form.fields[1].text.trim();
                let path = if typed.is_empty() {
                    self.engine
                        .as_ref()
                        .map(|e| e.default_document(&self.form.fields[0].text))
                        .unwrap_or_default()
                } else {
                    typed.to_owned()
                };
                Some(format!(
                    "Save creates {path} as a skeleton with the standard sections (empty uses this default); you or the Draft fill it in. It must not exist yet; for an existing file use Existing document. Earlier versions stay in the workflow history."
                ))
            }
            (Page::Brief, 2) | (Page::Import, 1) => Some(context.into()),
            (Page::Stack, 0) => Some("The project's compose file, e.g. tools/stack/docker-compose.yml. Services this branch touched (Pants dependents of the change) are built from the checkout; the ones below are pulled from the registry at the branch or tag, or built from the commit.".into()),
            (Page::Stack, 1) => Some("e.g. auth=main or billing-api=v1.4.0 or worker=3f2c1ab. A whole image (anything with `:`, e.g. auth=registry/auth-dev:v1.4.0) is pulled as written. A service missing from the compose file is added by its image repository name.".into()),
            (Page::Import, 0) => Some(
                "An existing .md file in this project, e.g. docs/design/auth.md. It becomes v1 and is not modified."
                    .into(),
            ),
            _ => None,
        }
    }

    fn draw_form(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let title = match self.page {
            Page::Brief => "New brief",
            Page::Import => "Existing document",
            Page::Questions => "Author questions",
            Page::Stack => "Test stack",
            _ => "Prepare author feedback",
        };
        let block = theme.block(title, true);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let (form_area, preview) = if self.page == Page::Feedback {
            let [a, b] = Layout::vertical([Constraint::Length(8), Constraint::Min(3)]).areas(inner);
            (a, Some(b))
        } else {
            (inner, None)
        };
        let [text_area, button_area] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(form_area);
        self.text_area.set(text_area);
        let width = text_area.width;
        let questions = self
            .workflow()
            .and_then(Workflow::pending_questions)
            .map(|e| e.questions.clone())
            .unwrap_or_default();
        let dim = Style::new().fg(theme.subtle);
        // (line, target) pairs; wrapping is done here so targets match rows.
        let mut lines: Vec<(Line<'static>, Option<Hit>)> = Vec::new();
        let push_wrapped = |lines: &mut Vec<(Line<'static>, Option<Hit>)>,
                            text: &str,
                            style: Style,
                            hit: Option<Hit>| {
            for part in wrap(text, width) {
                lines.push((Line::styled(part, style), hit.clone()));
            }
        };
        match self.page {
            Page::Questions => push_wrapped(
                &mut lines,
                "Answers are saved as you leave a field and sent only with Continue.",
                dim,
                None,
            ),
            Page::Brief => push_wrapped(
                &mut lines,
                "Save brief creates the document skeleton; no provider job runs until you choose Save and draft or Draft. Paths are relative to the project. Click a field or press Enter to type; Esc finishes typing.",
                dim,
                None,
            ),
            _ => {}
        }
        let mut focus_rows = (0, 0);
        for (index, field) in self.form.fields.iter().enumerate() {
            let focused = self.form.focus == index;
            let editing = focused && self.form.editing;
            let start = lines.len();
            let label = if self.page == Page::Questions {
                format!(
                    "Q{}: {}",
                    index + 1,
                    questions.get(index).cloned().unwrap_or_default()
                )
            } else {
                field.label.to_owned()
            };
            let label = format!(
                "{} {label}{}",
                if focused { "▶" } else { " " },
                if editing {
                    "  [EDITING]"
                } else if focused {
                    "  [Enter] Edit"
                } else {
                    ""
                }
            );
            push_wrapped(
                &mut lines,
                &label,
                Style::new()
                    .fg(if focused { theme.blue } else { theme.subtle })
                    .add_modifier(if focused {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    }),
                Some(Hit::Field(index)),
            );
            let shown = field.lines(editing);
            let first = if editing {
                field.position().0.saturating_sub(4)
            } else {
                0
            };
            for line in shown
                .iter()
                .skip(first)
                .take(if field.multiline { 5 } else { 1 })
            {
                lines.push((
                    Line::styled(format!("   │ {line}"), Style::new().fg(theme.text)),
                    Some(Hit::Field(index)),
                ));
            }
            if field.text.is_empty() && !editing {
                lines.push((Line::styled("   │ (empty)", dim), Some(Hit::Field(index))));
            }
            if let Some(hint) = self.field_hint(index) {
                for part in wrap(&hint, width.saturating_sub(5)) {
                    lines.push((
                        Line::styled(format!("     {part}"), dim),
                        Some(Hit::Field(index)),
                    ));
                }
            }
            if focused {
                focus_rows = (start, lines.len());
            }
        }
        if let Some(error) = &self.form.error {
            push_wrapped(
                &mut lines,
                &format!("ERROR: {error}"),
                Style::new().fg(theme.red),
                None,
            );
            if self.form.button().is_some() {
                focus_rows = (focus_rows.0.min(lines.len()), lines.len());
            }
        }
        // Keep the focused field (or the error near the buttons) visible.
        let height = usize::from(text_area.height.max(1));
        let offset = if self.form.button().is_some() {
            lines.len().saturating_sub(height)
        } else {
            focus_rows.1.saturating_sub(height).min(focus_rows.0)
        };
        for (row, (_, hit)) in lines.iter().enumerate().skip(offset).take(height) {
            if let Some(hit) = hit {
                let y = text_area.y + (row - offset) as u16;
                self.target(Rect::new(text_area.x, y, text_area.width, 1), hit.clone());
            }
        }
        let visible: Vec<Line> = lines
            .into_iter()
            .skip(offset)
            .take(height)
            .map(|(line, _)| line)
            .collect();
        frame.render_widget(Paragraph::new(visible), text_area);
        let labels: Vec<String> = self.form.buttons.iter().map(|b| (*b).to_owned()).collect();
        for (index, rect) in button_rects(&labels, button_area, 0)
            .into_iter()
            .enumerate()
        {
            self.target(rect, Hit::FormButton(index));
        }
        frame.render_widget(
            Paragraph::new(buttons(&labels, self.form.button(), theme)),
            button_area,
        );
        if let Some(preview) = preview {
            self.target(preview, Hit::Preview);
            let (text, ids) = self
                .engine
                .as_ref()
                .ok()
                .and_then(|e| e.feedback(&self.form.fields[0].text).ok())
                .unwrap_or_default();
            let header = if ids.is_empty() {
                "Exact text sent to the author — included findings: none".to_owned()
            } else {
                format!(
                    "Exact text sent to the author — included findings: {}",
                    ids.join(", ")
                )
            };
            frame.render_widget(
                Paragraph::new(if text.is_empty() {
                    vec![Line::styled(
                        "(nothing to send: accept findings and keep them included, or write a change request)",
                        Style::new().fg(theme.subtle),
                    )]
                } else {
                    crate::presentation::markdown::render(&text, theme, preview.width.saturating_sub(2))
                })
                .wrap(Wrap { trim: false })
                .scroll((self.preview_scroll, 0))
                .block(theme.block(header, false)),
                preview,
            );
        }
    }

    fn empty_list_text(&self) -> String {
        let Some(workflow) = self.workflow() else {
            return "No workflow.".into();
        };
        let Some(revision) = self.shown_revision() else {
            return if workflow.active_author().is_some() {
                "Drafting… no document yet.".into()
            } else {
                "No document yet. [2] Author creates a draft.".into()
            };
        };
        let attempts: Vec<_> = workflow
            .attempts
            .iter()
            .filter(|a| a.revision == revision)
            .collect();
        let any = workflow.findings.iter().any(|f| f.revision == revision);
        if attempts.is_empty() {
            return format!("v{revision} has not been reviewed. [3] Review starts the reviewers.");
        }
        if any {
            return format!(
                "No findings match the filter \"{}\". Press f to change it.",
                self.filter.label()
            );
        }
        let running = attempts
            .iter()
            .any(|a| a.checks.iter().any(|c| c.state.active()));
        let checks: Vec<_> = attempts.iter().flat_map(|a| a.checks.iter()).collect();
        let done = |c: &Check| c.state == JobState::Succeeded;
        let succeeded = checks.iter().filter(|c| done(c)).count();
        // A retry may have completed a check that failed earlier.
        let complete = checks.iter().all(|c| {
            checks
                .iter()
                .any(|o| o.perspective == c.perspective && done(o))
        });
        if running {
            format!("No findings yet — review running ({succeeded} check(s) done).")
        } else if complete {
            "0 findings from all checks. This is not an approval.".into()
        } else if succeeded > 0 {
            format!("0 findings from {succeeded} successful check(s); other checks did not finish.")
        } else {
            "No successful check yet. Jobs shows errors and Retry.".into()
        }
    }

    fn draw_main(&mut self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        self.bind();
        let [content, bar] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(area);
        let (list_area, detail_area) = if self.wide {
            let [l, d] =
                Layout::horizontal([Constraint::Percentage(40), Constraint::Percentage(60)])
                    .areas(content);
            (Some(l), Some(d))
        } else if self.detail_open && self.current().is_some() {
            (None, Some(content))
        } else {
            (Some(content), None)
        };
        self.text_area.set(
            Block::bordered().inner(
                if self.focus == Stop::List {
                    list_area
                } else {
                    detail_area
                }
                .unwrap_or_default(),
            ),
        );
        if let Some(area) = list_area {
            self.draw_list(frame, area, theme);
        }
        if let Some(area) = detail_area {
            self.draw_detail(frame, area, theme);
        }
        self.draw_chips(frame, bar, self.step_chips(), theme);
    }

    fn draw_list(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let focused = self.focus == Stop::List;
        let total = self.workflow().map_or(0, |w| {
            let revision = self.shown_revision();
            w.findings
                .iter()
                .filter(|f| Some(f.revision) == revision)
                .count()
        });
        let title = format!(
            "Findings · [f] {} {}/{total}",
            self.filter.label(),
            self.visible().len(),
        );
        let block = theme.block(title, focused);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        self.target(inner, Hit::List);
        let visible = self.visible();
        if visible.is_empty() {
            frame.render_widget(
                Paragraph::new(self.empty_list_text())
                    .wrap(Wrap { trim: false })
                    .style(Style::new().fg(theme.subtle)),
                inner,
            );
            return;
        }
        let current = self.current().map(|f| f.id.clone());
        let index = visible
            .iter()
            .position(|f| Some(&f.id) == current.as_ref())
            .unwrap_or(0);
        let height = usize::from(inner.height.max(1));
        let first = index.saturating_sub(height.saturating_sub(1));
        let mut lines = Vec::new();
        if let Some(hidden) = self.selection_hidden() {
            lines.push(Line::styled(
                format!("({hidden} hidden by filter)"),
                Style::new().fg(theme.subtle),
            ));
        }
        for finding in visible.iter().skip(first).take(height) {
            let row = inner.y.saturating_add(lines.len() as u16);
            if row < inner.bottom() {
                self.target(
                    Rect::new(inner.x, row, inner.width, 1),
                    Hit::Finding(finding.id.clone()),
                );
            }
            let selected = Some(&finding.id) == current.as_ref();
            let include = if finding.decision == Decision::Accepted && finding.include {
                "+"
            } else {
                " "
            };
            // The severity word goes first when the list is narrow; the glyph stays.
            let severity = if inner.width >= 40 {
                format!(
                    "{} {:<7} ",
                    severity_glyph(finding.severity),
                    finding.severity.label().to_lowercase()
                )
            } else {
                format!("{} ", severity_glyph(finding.severity))
            };
            let mut row = vec![
                Span::styled(
                    if selected { "▶ " } else { "  " },
                    Style::new().fg(theme.blue),
                ),
                Span::styled(format!("{:<5} ", finding.id), Style::new().fg(theme.subtle)),
                Span::styled(severity, severity_style(finding.severity, theme)),
                decision_span(finding.decision, theme),
                Span::styled(format!("{include} "), Style::new().fg(theme.green)),
            ];
            let used: usize = row.iter().map(Span::width).sum();
            row.push(Span::styled(
                cut_end(
                    &finding.title,
                    usize::from(inner.width).saturating_sub(used),
                ),
                Style::new().fg(theme.text),
            ));
            lines.push(if selected && focused {
                // The cursor row is inverted as a whole; the ▶ marker carries focus in text.
                Line::from(
                    row.into_iter()
                        .map(|s| {
                            Span::styled(s.content, Style::new().fg(theme.base).bg(theme.blue))
                        })
                        .collect::<Vec<_>>(),
                )
            } else if selected {
                Line::from(row).style(Style::new().add_modifier(Modifier::BOLD))
            } else {
                Line::from(row)
            });
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn draw_detail(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let Some(finding) = self.current() else {
            frame.render_widget(theme.block("DETAIL", false), area);
            return;
        };
        let in_detail = self.focus != Stop::List;
        let title = format!(
            "{} · {} · {}",
            finding.id,
            finding.severity.label(),
            finding.decision.label(),
        );
        let block = theme.block(title, in_detail);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let mut controls: Vec<Line> = Vec::new();
        // One entry per control line: targets with their x offset and width.
        let mut control_hits: Vec<Vec<(u16, u16, Hit)>> = Vec::new();
        let label = Style::new().fg(theme.subtle);
        // Chips after a fixed-width label; returns the line and its targets.
        let chip_line = |prefix: Vec<Span<'static>>,
                         chips: Vec<(String, Hit, bool)>|
         -> (Line<'static>, Vec<(u16, u16, Hit)>) {
            let mut x: u16 = prefix.iter().map(|s| s.width() as u16).sum();
            let mut spans = prefix;
            let mut hits = Vec::new();
            for (text, hit, current) in chips {
                let text = format!(" {text}");
                let width = Span::raw(text.as_str()).width() as u16;
                hits.push((x, width, hit));
                x = x.saturating_add(width);
                spans.push(Span::styled(
                    text,
                    if current {
                        Style::new().fg(theme.text).add_modifier(Modifier::BOLD)
                    } else {
                        Style::new().fg(theme.blue)
                    },
                ));
            }
            (Line::from(spans), hits)
        };
        let keys = ["[a]ccept", "[r]eject", "[d]efer", "[u]ndecide"];
        let (line, hits) = chip_line(
            vec![
                Span::styled("Decision   ", label),
                decision_span(finding.decision, theme),
                Span::raw("  "),
            ],
            Decision::ALL
                .iter()
                .zip(keys)
                .enumerate()
                .map(|(i, (_, key))| (key.to_owned(), Hit::Decision(i), false))
                .collect(),
        );
        controls.push(line);
        control_hits.push(hits);
        if finding.decision == Decision::Accepted {
            // `*` marks the saved resolution in text, not only by weight.
            let (line, hits) = chip_line(
                vec![Span::styled("Resolution", label)],
                Resolution::ALL
                    .iter()
                    .enumerate()
                    .map(|(i, r)| {
                        let current = *r == finding.resolution;
                        (
                            format!("{}{}", r.label(), if current { "*" } else { "" }),
                            Hit::Resolution(i),
                            current,
                        )
                    })
                    .collect(),
            );
            let mut line = line;
            line.spans.push(Span::styled(
                "   r[e] cycles",
                Style::new().fg(theme.subtle),
            ));
            controls.push(line);
            control_hits.push(hits);
            controls.push(Line::from(vec![
                Span::styled("Feedback  ", label),
                Span::styled(
                    format!(
                        " [{}] [x] include in the next author feedback{}",
                        if finding.include { "✓" } else { " " },
                        if finding.accepted_risk {
                            " — accepted risk recorded"
                        } else {
                            ""
                        }
                    ),
                    Style::new().fg(theme.text),
                ),
            ]));
            control_hits.push(vec![(0, u16::MAX, Hit::Include)]);
        }
        let field_line = |stop: Stop,
                          name: &str,
                          key: &str,
                          field: &super::text::TextField|
         -> Vec<Line<'static>> {
            let editing = self.focus == stop && self.editing;
            let mut out = vec![Line::from(vec![
                Span::styled(format!("{name:<10}"), label),
                Span::styled(
                    if editing {
                        " [EDITING] Esc saves".to_owned()
                    } else {
                        format!(" [{key}] edit")
                    },
                    Style::new().fg(if editing { theme.yellow } else { theme.blue }),
                ),
            ])];
            let lines = field.lines(editing);
            let start = if editing {
                field.position().0.saturating_sub(2)
            } else {
                0
            };
            if field.text.is_empty() && !editing {
                out.push(Line::styled("  │ (none)", label));
            } else {
                for line in lines.iter().skip(start).take(3) {
                    out.push(Line::raw(format!("  │ {line}")));
                }
            }
            out
        };
        for line in field_line(Stop::Comment, "Comment", "c", &self.comment) {
            controls.push(line);
            control_hits.push(vec![(0, u16::MAX, Hit::Comment)]);
        }
        if finding.decision == Decision::Rejected {
            for line in field_line(Stop::Reason, "Reason", "r", &self.reason) {
                controls.push(line);
                control_hits.push(vec![(0, u16::MAX, Hit::Reason)]);
            }
        }
        let control_height = (controls.len() as u16).min(inner.height.saturating_sub(3));
        let [text_area, control_area] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(control_height)]).areas(inner);
        self.target(text_area, Hit::DetailText);
        for (row, targets) in control_hits
            .into_iter()
            .enumerate()
            .take(usize::from(control_height))
        {
            let y = control_area.y + row as u16;
            for (x, width, hit) in targets {
                let left = control_area.x.saturating_add(x);
                let width = width.min(control_area.right().saturating_sub(left));
                self.target(Rect::new(left, y, width, 1), hit);
            }
        }
        let heading = Style::new().fg(theme.blue).add_modifier(Modifier::BOLD);
        let attempt = self
            .workflow()
            .and_then(|w| w.attempts.iter().find(|a| a.id == finding.attempt))
            .map_or(0, |a| a.number);
        let mut text = vec![
            Line::styled(
                format!(
                    "{}{}",
                    if self.focus == Stop::Text { "▶ " } else { "" },
                    finding.title
                ),
                Style::new().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Line::from(vec![
                Span::styled(
                    finding.severity.label(),
                    severity_style(finding.severity, theme),
                ),
                Span::styled(
                    format!(
                        " · {} · review attempt {attempt} · v{}",
                        finding.perspective.title(),
                        finding.revision
                    ),
                    Style::new().fg(theme.subtle),
                ),
            ]),
            Line::from(""),
            Line::styled("WHY", heading),
        ];
        text.extend(
            finding
                .explanation
                .lines()
                .map(|l| Line::styled(format!("  {l}"), Style::new().fg(theme.text))),
        );
        if !finding.evidence.is_empty() {
            text.push(Line::from(""));
            text.push(Line::styled("EVIDENCE", heading));
            for item in &finding.evidence {
                text.push(Line::from(vec![
                    Span::styled("  • ", Style::new().fg(theme.blue)),
                    Span::styled(item.clone(), Style::new().fg(theme.text)),
                ]));
            }
        }
        text.push(Line::from(""));
        text.push(Line::styled("RECOMMENDATION", heading));
        text.extend(
            finding
                .recommendation
                .lines()
                .map(|l| Line::styled(format!("  {l}"), Style::new().fg(theme.green))),
        );
        frame.render_widget(
            Paragraph::new(text)
                .wrap(Wrap { trim: false })
                .scroll((self.detail_scroll, 0))
                .style(Style::new().fg(theme.text)),
            text_area,
        );
        frame.render_widget(
            Paragraph::new(controls).style(Style::new().fg(theme.text)),
            control_area,
        );
    }

    fn draw_document(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let [text_area, bar] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(area);
        self.text_area.set(Block::bordered().inner(text_area));
        let (title, content) = match (self.engine.as_ref(), self.doc_revision) {
            (Ok(engine), Some(number)) => {
                let revision = engine
                    .workflow
                    .as_ref()
                    .and_then(|w| w.revisions.iter().find(|r| r.number == number));
                let state = match revision {
                    Some(r) if engine.live.document.as_deref() == Some(r.digest.as_str()) => {
                        "matches the working document"
                    }
                    Some(_) => "differs from the working document",
                    None => "missing",
                };
                (
                    format!(
                        "Document v{number} ({}) · {state} · [<] [>] revision",
                        revision.map_or("", |r| short(&r.digest))
                    ),
                    engine
                        .revision_text(number)
                        .unwrap_or_else(|e| format!("Cannot read v{number}: {e}")),
                )
            }
            _ => ("Document".into(), "No revision.".into()),
        };
        let rendered = crate::presentation::markdown::render(
            &content,
            theme,
            text_area.width.saturating_sub(2),
        );
        frame.render_widget(
            Paragraph::new(rendered)
                .wrap(Wrap { trim: false })
                .scroll((self.doc_scroll, 0))
                .block(theme.block(title, true)),
            text_area,
        );
        self.target(text_area, Hit::Document);
        self.draw_chips(frame, bar, self.step_chips(), theme);
    }

    fn draw_confirm(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let [text_area, bar] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(area);
        self.text_area.set(Block::bordered().inner(text_area));
        let mut lines: Vec<Line> = Vec::new();
        if let Ok(engine) = self.engine.as_ref()
            && let Some(workflow) = engine.workflow.as_ref()
        {
            if self.page == Page::ReviewConfirm && workflow.busy() {
                lines.push(Line::styled(
                    "A new review starts only after the running job finishes or is stopped.",
                    Style::new().fg(theme.red),
                ));
                lines.push(Line::from(format!("Running now: {}", self.status())));
                lines.push(Line::from(
                    "[4] Jobs shows its progress and can stop it; the running review keeps its results.",
                ));
            } else if self.page == Page::ReviewConfirm {
                let latest = workflow.latest_revision();
                let matches = latest
                    .is_some_and(|r| engine.live.document.as_deref() == Some(r.digest.as_str()));
                lines.push(Line::from(format!("Document: {}", workflow.document)));
                lines.push(Line::from(match latest {
                    Some(r) if matches => format!("Revision: v{} ({})", r.number, short(&r.digest)),
                    Some(r) => format!(
                        "Revision: the working document differs from v{}; Start freezes the current content as v{}.",
                        r.number,
                        r.number + 1
                    ),
                    None => "Revision: the current working document becomes v1.".into(),
                }));
                lines.push(Line::from(format!(
                    "Evidence: {}",
                    if workflow.evidence.is_empty() {
                        "none".into()
                    } else {
                        workflow.evidence.join(", ")
                    }
                )));
                let mut contexts: Vec<(&str, &str)> = Vec::new();
                match &engine.roles {
                    Err(error) => {
                        lines.push(Line::styled(error.clone(), Style::new().fg(theme.red)))
                    }
                    Ok(roles) => {
                        lines.push(Line::from(format!(
                            "Checks, one after another (templates: {}):",
                            super::roles::FILE
                        )));
                        for (index, reviewer) in roles.reviewers.iter().enumerate() {
                            let role = engine.resolve_role(&reviewer.role);
                            lines.push(Line::from(format!(
                                "  {} {} — {}",
                                index + 1,
                                reviewer.perspective.title(),
                                role.label()
                            )));
                            let context = (
                                role.provider().short_name(),
                                role.provider().client().jobs().review_context(),
                            );
                            if !contexts.contains(&context) {
                                contexts.push(context);
                            }
                        }
                    }
                }
                lines.push(Line::from(
                    "Each check starts a fresh provider conversation and uses your provider allowance.",
                ));
                lines.push(Line::from(
                    "Start freezes the current working-tree bytes of the document and evidence, including uncommitted edits.",
                ));
                lines.push(Line::from(""));
                for (client, context) in contexts {
                    lines.push(Line::styled(
                        format!("{client} context: {context}"),
                        Style::new().fg(theme.subtle),
                    ));
                }
            } else {
                let ok = |text: String| {
                    Line::from(vec![
                        Span::styled(
                            "  ✓ ",
                            Style::new().fg(theme.green).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(text, Style::new().fg(theme.text)),
                    ])
                };
                let bad = |text: String| {
                    Line::from(vec![
                        Span::styled(
                            "  ✗ ",
                            Style::new().fg(theme.red).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(text, Style::new().fg(theme.red)),
                    ])
                };
                let heading = Style::new().fg(theme.blue).add_modifier(Modifier::BOLD);
                let width = text_area.width.saturating_sub(8);
                let ids = |lines: &mut Vec<Line<'static>>, ids: &[String]| {
                    for part in wrap(&ids.join(" "), width) {
                        lines.push(Line::styled(
                            format!("      {part}"),
                            Style::new().fg(theme.text),
                        ));
                    }
                };
                match engine.approval_check() {
                    Err(error) => lines.push(Line::from(error)),
                    Ok(check) => {
                        lines.push(Line::from(vec![
                            Span::styled("APPROVE ", heading),
                            Span::styled(
                                format!("v{}", check.revision),
                                Style::new().fg(theme.text).add_modifier(Modifier::BOLD),
                            ),
                            Span::styled(
                                format!(" of {}", workflow.document),
                                Style::new().fg(theme.text),
                            ),
                        ]));
                        lines.push(Line::styled(
                            format!("  Content SHA-256 {}", check.digest),
                            Style::new().fg(theme.subtle),
                        ));
                        lines.push(Line::from(""));
                        lines.push(Line::styled("CHECKS", heading));
                        lines.push(if check.working_matches {
                            ok(format!("The working document matches v{}.", check.revision))
                        } else {
                            bad(format!(
                                "The working document differs from v{}. Review the current content first.",
                                check.revision
                            ))
                        });
                        if check.undecided.is_empty() {
                            lines.push(ok(format!(
                                "Every major/blocker finding on v{} has a decision.",
                                check.revision
                            )));
                        } else {
                            lines.push(bad(format!(
                                "{} undecided major/blocker finding(s) on v{}: accept, reject or defer each ([u] shows them).",
                                check.undecided.len(),
                                check.revision
                            )));
                            ids(&mut lines, &check.undecided);
                        }
                        if check.blocking.is_empty() {
                            lines.push(ok(
                                "No accepted major/blocker finding is unresolved.".into()
                            ));
                        } else {
                            lines.push(bad(format!(
                                "{} accepted finding(s) not resolved: mark them Resolved, or [r] records them as accepted risks.",
                                check.blocking.len()
                            )));
                            ids(&mut lines, &check.blocking);
                        }
                        lines.push(if check.reviewed {
                            ok(format!("v{} was reviewed.", check.revision))
                        } else {
                            Line::from(vec![
                                Span::styled(
                                    "  ! ",
                                    Style::new().fg(theme.yellow).add_modifier(Modifier::BOLD),
                                ),
                                Span::styled(
                                    format!(
                                        "v{} has no review attempt (allowed, not recommended).",
                                        check.revision
                                    ),
                                    Style::new().fg(theme.yellow),
                                ),
                            ])
                        });
                        lines.push(Line::from(""));
                        lines.push(Line::styled(
                            "RECORDED WITH THE APPROVAL AS REMAINING",
                            heading,
                        ));
                        let groups = [
                            ("Undecided", Decision::Undecided),
                            ("Deferred", Decision::Deferred),
                            ("Rejected", Decision::Rejected),
                            ("Accepted, unresolved", Decision::Accepted),
                        ];
                        let mut any = false;
                        for (label, decision) in groups {
                            let members: Vec<&Finding> = workflow
                                .findings
                                .iter()
                                .filter(|f| {
                                    f.decision == decision
                                        && !(decision == Decision::Accepted
                                            && f.resolution == Resolution::Resolved)
                                })
                                .collect();
                            if members.is_empty() {
                                continue;
                            }
                            any = true;
                            lines.push(Line::from(vec![
                                Span::raw("  "),
                                decision_span(decision, theme),
                                Span::styled(
                                    format!("  {label}: {}", members.len()),
                                    Style::new().fg(theme.text),
                                ),
                            ]));
                            for severity in [
                                Severity::Blocker,
                                Severity::Major,
                                Severity::Minor,
                                Severity::Note,
                            ] {
                                let of: Vec<String> = members
                                    .iter()
                                    .filter(|f| f.severity == severity)
                                    .map(|f| f.id.clone())
                                    .collect();
                                if of.is_empty() {
                                    continue;
                                }
                                let mut first = true;
                                for part in wrap(&of.join(" "), width.saturating_sub(8)) {
                                    lines.push(Line::from(vec![
                                        Span::raw("      "),
                                        Span::styled(
                                            format!(
                                                "{:<8}",
                                                if first { severity.label() } else { "" }
                                            ),
                                            severity_style(severity, theme),
                                        ),
                                        Span::styled(part, Style::new().fg(theme.text)),
                                    ]));
                                    first = false;
                                }
                            }
                        }
                        if !any {
                            lines.push(Line::styled("  None.", Style::new().fg(theme.subtle)));
                        }
                        lines.push(Line::from(""));
                        lines.push(Line::styled(
                            "Approval records this exact revision and digest. Implementation starts only with [I]mplement afterwards.",
                            Style::new().fg(theme.subtle),
                        ));
                    }
                }
            }
        }
        let title = if self.page == Page::ReviewConfirm {
            "Start review"
        } else {
            "Approve revision"
        };
        frame.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .style(Style::new().fg(theme.text))
                .scroll((self.doc_scroll, 0))
                .block(theme.block(title, true)),
            text_area,
        );
        self.draw_chips(frame, bar, self.page_chips(), theme);
    }

    /// The implementation handoff: what is handed over, where to, and the exact prompt.
    fn draw_implement(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let [text_area, bar] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(area);
        self.text_area.set(Block::bordered().inner(text_area));
        let heading = Style::new().fg(theme.blue).add_modifier(Modifier::BOLD);
        let dim = Style::new().fg(theme.subtle);
        let mut lines: Vec<Line> = Vec::new();
        if let Ok(engine) = self.engine.as_ref()
            && let Some(workflow) = engine.workflow.as_ref()
        {
            match engine.implementable() {
                Err(error) => {
                    lines.push(Line::styled(
                        format!("✗ {error}"),
                        Style::new().fg(theme.red).add_modifier(Modifier::BOLD),
                    ));
                    lines.push(Line::from(""));
                    lines.push(Line::styled(
                        "The plan is handed over only from a current approval: [A]pprove records one, and editing the document afterwards needs a new review and approval.",
                        dim,
                    ));
                }
                Ok(approval) => {
                    lines.push(Line::from(vec![
                        Span::styled("PLAN ", heading),
                        Span::styled(
                            format!("v{} of {}", approval.revision, workflow.document),
                            Style::new().add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(format!("  SHA-256 {}", short(&approval.digest)), dim),
                    ]));
                    lines.push(Line::from(vec![
                        Span::styled(
                            "  ✓ ",
                            Style::new().fg(theme.green).add_modifier(Modifier::BOLD),
                        ),
                        Span::raw("Approved, and the working document still matches it."),
                    ]));
                    lines.push(Line::from(""));
                    lines.push(Line::styled("WHERE IT GOES", heading));
                    if self.assistant {
                        lines.push(Line::from(
                            "  Pasted into the running assistant session and NOT sent. Factory switches to the assistant; read the prompt there and press Enter to start.",
                        ));
                    } else {
                        lines.push(Line::from(
                            "  No assistant session is running: the prompt is copied to the clipboard. Start one (Actions → New session) and paste it there.",
                        ));
                    }
                    lines.push(Line::styled(
                        "  The prompt is also saved in the workflow store and the handoff is recorded with this approval.",
                        dim,
                    ));
                    if let Some(handoff) = engine.handoff() {
                        lines.push(Line::styled(
                            format!(
                                "  ! Already handed off to the {} ({}). Confirming again repeats the prompt.",
                                handoff.target, handoff.prompt
                            ),
                            Style::new().fg(theme.yellow),
                        ));
                    }
                    lines.push(Line::from(""));
                    lines.push(Line::styled("PROMPT (exact text)", heading));
                    if let Ok(prompt) = engine.implementation_prompt() {
                        for part in prompt.lines() {
                            for wrapped in wrap(part, text_area.width.saturating_sub(4)) {
                                lines.push(Line::raw(format!("  {wrapped}")));
                            }
                        }
                    }
                }
            }
        }
        frame.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .style(Style::new().fg(theme.text))
                .scroll((self.doc_scroll, 0))
                .block(theme.block("Implement the approved plan", true)),
            text_area,
        );
        self.target(text_area, Hit::Document);
        self.draw_chips(frame, bar, self.page_chips(), theme);
    }

    fn draw_brief(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let [text_area, bar] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(area);
        self.text_area.set(Block::bordered().inner(text_area));
        let heading = Style::new().fg(theme.blue).add_modifier(Modifier::BOLD);
        let dim = Style::new().fg(theme.subtle);
        let mut lines: Vec<Line> = Vec::new();
        if let Some(workflow) = self.workflow() {
            lines.push(Line::styled("ORIGINAL BRIEF", heading));
            match &workflow.origin {
                Origin::Imported { original } => lines.push(Line::from(format!(
                    "Imported existing document {original}; there is no written brief."
                ))),
                Origin::Brief => {
                    lines.extend(workflow.brief.lines().map(|l| Line::from(l.to_owned())));
                }
            }
            lines.push(Line::from(""));
            lines.push(Line::styled("DOCUMENT AND CONTEXT", heading));
            lines.push(Line::from(format!("Document: {}", workflow.document)));
            lines.push(Line::from(format!(
                "Context files: {}",
                if workflow.evidence.is_empty() {
                    "none".to_owned()
                } else {
                    workflow.evidence.join(", ")
                }
            )));
            lines.push(Line::from(""));
            lines.push(Line::styled("AUTHOR QUESTIONS AND YOUR ANSWERS", heading));
            if workflow.exchanges.is_empty() {
                lines.push(Line::styled("The author has not asked any questions.", dim));
            }
            for (round, exchange) in workflow.exchanges.iter().enumerate() {
                lines.push(Line::styled(
                    format!(
                        "Round {} — {}",
                        round + 1,
                        if exchange.sent {
                            "sent to the author"
                        } else {
                            "not sent yet ([W] Answer questions)"
                        }
                    ),
                    dim,
                ));
                for (index, question) in exchange.questions.iter().enumerate() {
                    lines.push(Line::styled(
                        format!("Q{}: {question}", index + 1),
                        Style::new().add_modifier(Modifier::BOLD),
                    ));
                    let answer = exchange
                        .answers
                        .get(index)
                        .map(String::as_str)
                        .unwrap_or("");
                    if answer.trim().is_empty() {
                        lines.push(Line::styled("   (no answer)", dim));
                    }
                    for part in answer.lines() {
                        lines.push(Line::from(format!("   {part}")));
                    }
                }
                lines.push(Line::from(""));
            }
            let requests: Vec<_> = workflow
                .feedback
                .iter()
                .filter(|f| f.job.is_some())
                .collect();
            if !requests.is_empty() {
                lines.push(Line::styled("FEEDBACK SENT TO THE AUTHOR", heading));
                for (index, feedback) in requests.iter().enumerate() {
                    lines.push(Line::styled(
                        format!(
                            "{} — base v{}, findings: {}",
                            index + 1,
                            feedback.revision.map_or("-".into(), |r| r.to_string()),
                            if feedback.findings.is_empty() {
                                "none".into()
                            } else {
                                feedback.findings.join(", ")
                            }
                        ),
                        dim,
                    ));
                    lines.extend(feedback.text.lines().map(|l| Line::from(format!("   {l}"))));
                }
            }
        }
        self.target(text_area, Hit::Document);
        frame.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((self.doc_scroll, 0))
                .style(Style::new().fg(theme.text))
                .block(theme.block("Brief · read-only, as saved", true)),
            text_area,
        );
        self.draw_chips(frame, bar, self.step_chips(), theme);
    }

    fn draw_jobs(&self, frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
        let rows = self.job_rows();
        // The list takes what its rows need (at most a third); the detail the rest.
        let list_height = (rows.len().max(1) as u16 + 2).clamp(3, (area.height / 3).max(3));
        let [list, detail, bar] = Layout::vertical([
            Constraint::Length(list_height),
            Constraint::Min(3),
            Constraint::Length(1),
        ])
        .areas(area);
        self.text_area.set(Block::bordered().inner(detail));
        let workflow = self.workflow();
        let heading = Style::new().fg(theme.blue).add_modifier(Modifier::BOLD);
        let dim = Style::new().fg(theme.subtle);
        let section = |lines: &mut Vec<Line<'static>>, title: &str, body: Vec<String>| {
            lines.push(Line::styled(title.to_owned(), heading));
            for text in body {
                for part in text.lines() {
                    lines.push(Line::from(format!("  {part}")));
                }
            }
        };
        // Long state-directory paths become `…/<kind>/<short id>` in the command.
        let compact = |args: &[String]| -> String {
            args.iter()
                .map(|arg| {
                    if !arg.contains("/workflows/") {
                        return arg.clone();
                    }
                    let parts: Vec<&str> = arg.rsplit('/').collect();
                    match parts.as_slice() {
                        [file, id, kind, ..] if file.ends_with(".json") => {
                            format!("…/{kind}/{}/{file}", &id[..8.min(id.len())])
                        }
                        [id, kind, ..] => format!("…/{kind}/{}", &id[..8.min(id.len())]),
                        _ => arg.clone(),
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        let full_paths = |args: &[String]| -> Vec<String> {
            args.windows(2)
                .filter(|w| matches!(w[0].as_str(), "--cd" | "--output-schema"))
                .map(|w| {
                    format!(
                        "{}: {}",
                        if w[0] == "--cd" {
                            "Working directory"
                        } else {
                            "Output schema"
                        },
                        w[1]
                    )
                })
                .collect()
        };
        let describe = |row: &JobRow| -> (String, Vec<Line<'static>>) {
            let Some(workflow) = workflow else {
                return Default::default();
            };
            let mut lines = Vec::new();
            match row {
                JobRow::Author(id) => {
                    let job = workflow.author_jobs.iter().find(|j| &j.id == id).unwrap();
                    let kind = job.kind.label();
                    let base = job.base_revision.map_or("-".into(), |r| r.to_string());
                    lines.push(Line::styled(
                        format!("Author {kind} · base v{base} · {}", job.state.label()),
                        Style::new().add_modifier(Modifier::BOLD),
                    ));
                    section(
                        &mut lines,
                        "Result",
                        vec![
                            job.result
                                .clone()
                                .or(job.error.clone())
                                .unwrap_or_else(|| "Not finished.".into()),
                        ],
                    );
                    section(&mut lines, "Model", vec![job.role.label()]);
                    if !job.tools.is_empty() {
                        let mut out =
                            vec!["The author may read the project; recorded for audit:".to_owned()];
                        out.extend(job.tools.iter().map(|t| format!("• {t}")));
                        section(&mut lines, "Tools used", out);
                    }
                    section(
                        &mut lines,
                        "Input",
                        vec![format!(
                            "Brief, context files ({}), answered questions{}",
                            if workflow.evidence.is_empty() {
                                "none".into()
                            } else {
                                workflow.evidence.join(", ")
                            },
                            if job.feedback.is_some() {
                                ", current draft and the submitted feedback"
                            } else {
                                ""
                            }
                        )],
                    );
                    if !job.args.is_empty() {
                        section(
                            &mut lines,
                            "Command",
                            vec![format!(
                                "{} {}",
                                job.role.provider().program(),
                                compact(&job.args)
                            )],
                        );
                        let files = full_paths(&job.args);
                        if !files.is_empty() {
                            section(&mut lines, "Files", files);
                        }
                    }
                    lines.push(Line::styled(
                        "The exact prompt is saved as prompt.txt next to the output schema.",
                        dim,
                    ));
                    (
                        format!("{:<11} Author {kind} (base v{base})", job.state.label()),
                        lines,
                    )
                }
                JobRow::Check { attempt, job } => {
                    let attempt = workflow.attempts.iter().find(|a| &a.id == attempt).unwrap();
                    let check = attempt.checks.iter().find(|c| &c.job == job).unwrap();
                    let count = check
                        .findings
                        .map(|n| format!(" · {n} finding(s)"))
                        .unwrap_or_default();
                    lines.push(Line::styled(
                        format!(
                            "Review {} · v{} · {} · {}{count}",
                            attempt.number,
                            attempt.revision,
                            check.perspective.title(),
                            check.state.label()
                        ),
                        Style::new().add_modifier(Modifier::BOLD),
                    ));
                    if attempt.retry_of.is_some() {
                        lines.push(Line::styled(
                            "Retry attempt for checks that did not succeed.",
                            dim,
                        ));
                    }
                    section(
                        &mut lines,
                        if check.error.is_some() {
                            "Error"
                        } else {
                            "Summary"
                        },
                        vec![
                            check
                                .error
                                .clone()
                                .or(check.summary.clone())
                                .unwrap_or_else(|| "Not finished.".into()),
                        ],
                    );
                    section(&mut lines, "Model", vec![check.role.label()]);
                    section(
                        &mut lines,
                        "Frozen input",
                        vec![
                            format!(
                                "Document v{} · SHA-256 {}",
                                attempt.revision,
                                short(&attempt.document_digest)
                            ),
                            format!(
                                "Context files: {}",
                                if attempt.evidence.is_empty() {
                                    "none".into()
                                } else {
                                    attempt
                                        .evidence
                                        .iter()
                                        .map(|e| format!("{} ({})", e.path, short(&e.digest)))
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                }
                            ),
                        ],
                    );
                    section(&mut lines, "Isolation", vec![check.context.clone()]);
                    section(
                        &mut lines,
                        "Tools used",
                        if check.tools.is_empty() {
                            vec![if check.state == JobState::Succeeded {
                                "None — the review used only its prompt.".into()
                            } else {
                                "None seen.".into()
                            }]
                        } else {
                            let mut out =
                                vec!["Context not clean — this result was not counted:".to_owned()];
                            out.extend(check.tools.iter().map(|t| format!("• {t}")));
                            out
                        },
                    );
                    if !check.args.is_empty() {
                        section(
                            &mut lines,
                            "Command",
                            vec![format!(
                                "{} {}",
                                check.role.provider().program(),
                                compact(&check.args)
                            )],
                        );
                        let files = full_paths(&check.args);
                        if !files.is_empty() {
                            section(&mut lines, "Files", files);
                        }
                    }
                    (
                        format!(
                            "{:<11} Review {} on v{}: {}{}",
                            check.state.label(),
                            attempt.number,
                            attempt.revision,
                            check.perspective.title(),
                            check
                                .findings
                                .map(|n| format!(" — {n} finding(s)"))
                                .unwrap_or_default()
                        ),
                        lines,
                    )
                }
            }
        };
        let list_inner = theme.block("Jobs", true).inner(list);
        let skip = self
            .jobs_cursor
            .saturating_sub(usize::from(list.height.saturating_sub(3)));
        self.target(list_inner, Hit::Jobs);
        for index in skip..rows.len() {
            let row = list_inner.y.saturating_add((index - skip) as u16);
            if row < list_inner.bottom() {
                self.target(
                    Rect::new(list_inner.x, row, list_inner.width, 1),
                    Hit::JobRow(index),
                );
            }
        }
        let lines: Vec<Line> = if rows.is_empty() {
            vec![Line::from("No jobs yet.")]
        } else {
            rows.iter()
                .enumerate()
                .map(|(index, row)| {
                    let selected = index == self.jobs_cursor;
                    let label = describe(row).0;
                    let (state, rest) = label.split_at(label.find(' ').unwrap_or(0));
                    let state_style = workflow
                        .and_then(|w| match row {
                            JobRow::Author(id) => {
                                w.author_jobs.iter().find(|j| &j.id == id).map(|j| j.state)
                            }
                            JobRow::Check { job, .. } => w
                                .attempts
                                .iter()
                                .flat_map(|a| a.checks.iter())
                                .find(|c| &c.job == job)
                                .map(|c| c.state),
                        })
                        .map_or(Style::new(), |s| state_style(s, theme));
                    if selected {
                        Line::styled(
                            format!("▶ {label}"),
                            Style::new().fg(theme.base).bg(theme.blue),
                        )
                    } else {
                        Line::from(vec![
                            Span::raw("  "),
                            Span::styled(state.to_owned(), state_style),
                            Span::styled(rest.to_owned(), Style::new().fg(theme.text)),
                        ])
                    }
                })
                .skip(
                    self.jobs_cursor
                        .saturating_sub(usize::from(list.height.saturating_sub(3))),
                )
                .collect()
        };
        frame.render_widget(
            Paragraph::new(lines).block(theme.block("Jobs · [j/k] select", true)),
            list,
        );
        let text = rows
            .get(self.jobs_cursor)
            .map(|row| {
                let job = workflow.and_then(|w| match row {
                    JobRow::Author(id) => w
                        .author_jobs
                        .iter()
                        .find(|j| &j.id == id)
                        .map(|j| (&j.id, &j.role, &j.args)),
                    JobRow::Check { job, .. } => w
                        .attempts
                        .iter()
                        .flat_map(|a| a.checks.iter())
                        .find(|c| &c.job == job)
                        .map(|c| (&c.job, &c.role, &c.args)),
                });
                if self.input_view
                    && let Some((id, role, args)) = job
                {
                    return self.job_input(id, role, args, theme);
                }
                let mut lines = describe(row).1;
                let top = job.map(|(id, role, args)| {
                    let mut top = Self::limits(role, args, theme);
                    top.extend(self.live_transcript(id, role, theme));
                    top
                });
                // Under the heading line, so limits and a running job's output are on screen without scrolling.
                let at = lines.len().min(1);
                lines.splice(at..at, top.unwrap_or_default());
                lines
            })
            .unwrap_or_default();
        self.target(detail, Hit::Document);
        frame.render_widget(
            Paragraph::new(text)
                .wrap(Wrap { trim: false })
                .scroll((self.doc_scroll, 0))
                .style(Style::new().fg(theme.text))
                .block(theme.block("Job detail", false)),
            detail,
        );
        self.draw_chips(frame, bar, self.bar_chips(), theme);
    }
}
