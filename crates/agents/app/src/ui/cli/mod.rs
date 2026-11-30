//! Command line over the design workflow stored on disk, and `serve` for the
//! HTTP API. Live agent sessions belong to the TUI and are not reachable here.
//! Steps that use provider allowance or change files need `--yes`, like the
//! TUI asks before them. Ctrl+C stops the jobs this command started.
use agents_core::{
    contracts::workflow::{JobEvent, JobOutcome, TaskOutcome},
    workflow::{
        FindingChange, Runner,
        model::{Decision, Resolution, Workflow},
        roles,
    },
};
use clap::{Parser, Subcommand, ValueEnum};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Parser, Debug)]
#[command(
    name = "fleetui",
    version,
    about = "FleetUI design workflow without the TUI"
)]
pub(crate) struct Cli {
    /// Project directory (default: the current directory).
    #[arg(long, global = true)]
    project: Option<PathBuf>,
    /// Print JSON (JSON lines for streamed job events).
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Show the workflow: revisions, findings, approvals, jobs and tasks.
    Show,
    /// Print the text of a saved revision.
    Revision { number: u32 },
    /// Show the role templates (.fleetui/roles.json or the defaults).
    Roles,
    /// Save a brief and create the document skeleton in the project.
    Brief {
        #[arg(long)]
        brief: String,
        /// Document path in the project (default: derived from the brief).
        #[arg(long, default_value = "")]
        document: String,
        /// Context files, one path per line.
        #[arg(long, default_value = "")]
        evidence: String,
        #[arg(long)]
        yes: bool,
    },
    /// Import an existing document as v1; the file is not changed.
    Import {
        #[arg(long)]
        document: String,
        #[arg(long, default_value = "")]
        evidence: String,
    },
    /// Let the author write the draft (uses provider allowance).
    Draft {
        #[arg(long)]
        yes: bool,
    },
    /// Answer the author's questions in order and let it continue.
    Answer {
        answers: Vec<String>,
        #[arg(long)]
        yes: bool,
    },
    /// Review the latest revision (uses provider allowance).
    Review {
        #[arg(long)]
        yes: bool,
    },
    /// Retry a review attempt as a new attempt (uses provider allowance).
    Retry {
        attempt: String,
        #[arg(long)]
        yes: bool,
    },
    /// Decide a finding or change its resolution, inclusion, reason or comment.
    Finding {
        id: String,
        #[arg(long, value_enum)]
        decision: Option<DecisionArg>,
        #[arg(long, value_enum)]
        resolution: Option<ResolutionArg>,
        #[arg(long)]
        include: Option<bool>,
        #[arg(long)]
        reason: Option<String>,
        #[arg(long)]
        comment: Option<String>,
    },
    /// Send decided findings and a request to the author for a revision.
    Revise {
        #[arg(long, default_value = "")]
        request: String,
        #[arg(long)]
        yes: bool,
    },
    /// Save the feedback to a file without sending it.
    ExportFeedback {
        #[arg(long, default_value = "")]
        request: String,
    },
    /// Write the latest revision to the working document.
    Write {
        #[arg(long)]
        yes: bool,
    },
    /// Record the blocking findings as accepted risks.
    AcceptRisks {
        #[arg(long)]
        yes: bool,
    },
    /// Approve the latest revision.
    Approve {
        #[arg(long)]
        yes: bool,
    },
    /// Split the approved revision into tasks (uses provider allowance).
    Plan {
        #[arg(long)]
        yes: bool,
    },
    /// Run, merge or discard an implementation task.
    Task {
        #[arg(value_enum)]
        action: TaskArg,
        number: u32,
        #[arg(long)]
        yes: bool,
    },
    /// Serve the HTTP API on localhost: live agent sessions (WebSocket) and the
    /// project's design workflow (JSON and Server-Sent Events). Needs the token
    /// in $XDG_STATE_HOME/fleetui/api-token.
    Serve {
        #[arg(long, default_value = "127.0.0.1:7881")]
        addr: String,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum DecisionArg {
    Accept,
    Reject,
    Defer,
    Undecided,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum ResolutionArg {
    NeedsChanges,
    NeedsVerification,
    Resolved,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum TaskArg {
    Run,
    Merge,
    Discard,
}

/// Subcommands start with a word; every TUI option starts with `-`.
pub(crate) fn is_command(args: &[std::ffi::OsString]) -> bool {
    args.first()
        .and_then(|a| a.to_str())
        .is_some_and(|a| !a.starts_with('-'))
}

fn confirm(yes: bool, what: &str) -> Result<(), String> {
    if yes {
        Ok(())
    } else {
        Err(format!("{what}. Add --yes to go ahead."))
    }
}

const ALLOWANCE: &str = "This starts provider jobs that use your allowance";

pub(crate) fn run(cli: Cli) -> crate::Result<()> {
    let project = match cli.project {
        Some(path) => path,
        None => std::env::current_dir()?,
    };
    if let Command::Serve { addr } = &cli.command {
        return serve(&project, addr);
    }
    let mut runner = Runner::open(&project)?;
    let json = cli.json;
    let show = |value: serde_json::Value, text: String| {
        if json {
            println!("{value}");
        } else {
            println!("{text}");
        }
    };
    let engine = &mut runner.engine;
    match cli.command {
        Command::Show => {
            if let Some(error) = &engine.load_error {
                return Err(error.clone().into());
            }
            show(
                serde_json::to_value(&engine.workflow)?,
                engine.workflow.as_ref().map_or(
                    "No design workflow. Start one with `fleetui brief` or `fleetui import`."
                        .into(),
                    summary,
                ),
            );
        }
        Command::Revision { number } => {
            let text = engine.revision_text(number)?;
            show(serde_json::json!({ "number": number, "text": text }), text);
        }
        Command::Roles => {
            let roles = roles::load(engine.store.project())?;
            let mut text = format!(
                "author: {}\nplanner: {}\nimplementer: {}",
                roles.author.label(),
                roles.planner.label(),
                roles.implementer.label()
            );
            for reviewer in &roles.reviewers {
                text.push_str(&format!(
                    "\nreviewer {}: {}",
                    reviewer.perspective.title(),
                    reviewer.role.label()
                ));
            }
            show(serde_json::to_value(&roles)?, text);
        }
        Command::Brief {
            brief,
            document,
            evidence,
            yes,
        } => {
            confirm(yes, "This creates the document in the project")?;
            engine.create_brief(&brief, &document, &evidence)?;
            show(
                serde_json::json!({ "saved": true }),
                "Brief saved and skeleton created.".into(),
            );
        }
        Command::Import { document, evidence } => {
            engine.import(&document, &evidence)?;
            show(
                serde_json::json!({ "imported": true }),
                "Document imported as v1. The original file was not changed.".into(),
            );
        }
        Command::Draft { yes } => {
            confirm(yes, ALLOWANCE)?;
            engine.start_author(None)?;
            return follow(runner, json);
        }
        Command::Answer { answers, yes } => {
            confirm(yes, ALLOWANCE)?;
            runner.answer(&answers)?;
            return follow(runner, json);
        }
        Command::Review { yes } => {
            confirm(yes, ALLOWANCE)?;
            engine.start_review()?;
            return follow(runner, json);
        }
        Command::Retry { attempt, yes } => {
            confirm(yes, ALLOWANCE)?;
            engine.retry(&attempt)?;
            return follow(runner, json);
        }
        Command::Finding {
            id,
            decision,
            resolution,
            include,
            reason,
            comment,
        } => {
            let change = FindingChange {
                decision: decision.map(|d| match d {
                    DecisionArg::Accept => Decision::Accepted,
                    DecisionArg::Reject => Decision::Rejected,
                    DecisionArg::Defer => Decision::Deferred,
                    DecisionArg::Undecided => Decision::Undecided,
                }),
                resolution: resolution.map(|r| match r {
                    ResolutionArg::NeedsChanges => Resolution::NeedsChanges,
                    ResolutionArg::NeedsVerification => Resolution::NeedsVerification,
                    ResolutionArg::Resolved => Resolution::Resolved,
                }),
                include,
                reason,
                comment,
            };
            runner.change_finding(&id, &change)?;
            let finding = runner.engine.finding_mut(&id)?;
            show(
                serde_json::to_value(&*finding)?,
                format!(
                    "{} {}: {}",
                    finding.id,
                    finding.title,
                    finding.decision.label()
                ),
            );
        }
        Command::Revise { request, yes } => {
            confirm(yes, ALLOWANCE)?;
            engine.submit_feedback(&request)?;
            return follow(runner, json);
        }
        Command::ExportFeedback { request } => {
            let path = engine.export_feedback(&request)?;
            show(
                serde_json::json!({ "path": path }),
                format!("Feedback exported to {path}."),
            );
        }
        Command::Write { yes } => {
            confirm(yes, "This writes the working document")?;
            engine.write_latest()?;
            show(
                serde_json::json!({ "written": true }),
                "Latest revision written to the working document.".into(),
            );
        }
        Command::AcceptRisks { yes } => {
            confirm(yes, "This accepts the blocking findings as risks")?;
            engine.accept_risks()?;
            show(
                serde_json::json!({ "accepted": true }),
                "Blocking findings recorded as accepted risks.".into(),
            );
        }
        Command::Approve { yes } => {
            confirm(yes, "This approves the latest revision")?;
            let revision = engine.approve()?;
            show(
                serde_json::json!({ "revision": revision }),
                format!("Approved v{revision}."),
            );
        }
        Command::Plan { yes } => {
            confirm(yes, ALLOWANCE)?;
            engine.plan_tasks()?;
            return follow(runner, json);
        }
        Command::Task {
            action,
            number,
            yes,
        } => {
            match action {
                TaskArg::Run => {
                    confirm(
                        yes,
                        "This runs an agent and the task's checks in a worktree",
                    )?;
                    engine.run_task(number)?;
                }
                TaskArg::Merge => {
                    confirm(yes, "This merges the task into your checkout")?;
                    engine.merge_task(number)?;
                }
                TaskArg::Discard => {
                    confirm(yes, "This deletes the task's worktree and branch")?;
                    engine.discard_task(number)?;
                }
            }
            return follow(runner, json);
        }
        Command::Serve { .. } => unreachable!("served above"),
    }
    Ok(())
}

/// Serve sessions always, and the workflow when no other Fleetui has the project open.
fn serve(project: &std::path::Path, addr: &str) -> crate::Result<()> {
    let sessions = agents_core::features::agent_session::state_directory()?;
    let token = agents_api::token(&sessions)?;
    let workflow = match Runner::open(project) {
        Ok(runner) => {
            let state = agents_api::State::new(runner);
            stop_jobs_on_signal(Arc::clone(&state.runner))?;
            Some(state)
        }
        Err(error) => {
            eprintln!("fleetui: workflow routes unavailable ({error}); serving sessions only");
            None
        }
    };
    eprintln!(
        "fleetui: serving on http://{addr}; token in {}",
        sessions.join("api-token").display()
    );
    agents_api::serve(addr, agents_api::router(workflow, sessions, token))?;
    Ok(())
}

/// Ctrl+C or SIGTERM stops this process's jobs and records how they ended.
fn stop_jobs_on_signal(runner: Arc<std::sync::Mutex<Runner>>) -> crate::Result<()> {
    let mut signals = signal_hook::iterator::Signals::new([
        signal_hook::consts::SIGINT,
        signal_hook::consts::SIGTERM,
    ])?;
    std::thread::spawn(move || {
        if signals.forever().next().is_some() {
            runner.lock().unwrap_or_else(|e| e.into_inner()).shutdown();
            std::process::exit(130);
        }
    });
    Ok(())
}

/// Print job events until no job of this process runs, then the outcome.
fn follow(mut runner: Runner, json: bool) -> crate::Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&stop))?;
    }
    let print = |event: &JobEvent| {
        if json {
            println!("{}", serde_json::to_string(event).unwrap_or_default());
        } else {
            println!("{}", describe(event));
        }
    };
    loop {
        if stop.load(Ordering::SeqCst) {
            runner.shutdown();
            return Err("Stopped; the jobs were cancelled.".into());
        }
        if let Err(error) = runner.step(print) {
            eprintln!("fleetui: {error}");
        }
        if !runner.active() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if let Some(workflow) = &runner.engine.workflow {
        if json {
            println!(
                "{}",
                serde_json::json!({ "done": { "workflow": workflow } })
            );
        } else {
            println!("{}", summary(workflow));
        }
    }
    Ok(())
}

fn describe(event: &JobEvent) -> String {
    match event {
        JobEvent::Started { id, .. } => format!("started {id}"),
        JobEvent::Progress { id, text } => format!("{id}: {text}"),
        JobEvent::Finished { id, outcome } => match outcome {
            JobOutcome::Completed { .. } => format!("finished {id}"),
            JobOutcome::Failed(error) => format!("failed {id}: {error}"),
            JobOutcome::Cancelled => format!("cancelled {id}"),
        },
        JobEvent::TaskFinished { id, outcome } => match outcome {
            TaskOutcome::Verified { commit, .. } => format!("task {id} verified at {commit}"),
            TaskOutcome::Merged { .. } => format!("task {id} merged"),
            TaskOutcome::Discarded => format!("task {id} discarded"),
            TaskOutcome::Failed { error, .. } => format!("task {id} failed: {error}"),
            TaskOutcome::Kept(reason) => format!("task {id} unchanged: {reason}"),
            TaskOutcome::Cancelled => format!("task {id} cancelled"),
        },
    }
}

fn summary(workflow: &Workflow) -> String {
    let mut lines = vec![
        format!("{} ({})", workflow.title, workflow.document),
        format!(
            "revisions: {}",
            workflow
                .revisions
                .iter()
                .map(|r| format!("v{}", r.number))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    ];
    for job in &workflow.author_jobs {
        lines.push(format!(
            "author {} {}: {}",
            job.id,
            job.kind.label(),
            job.state.label()
        ));
    }
    for attempt in &workflow.attempts {
        for check in &attempt.checks {
            lines.push(format!(
                "review {} v{} {}: {}",
                attempt.id,
                attempt.revision,
                check.perspective.title(),
                check.state.label()
            ));
        }
    }
    for finding in &workflow.findings {
        lines.push(format!(
            "finding {} v{} [{:?}] {}: {}",
            finding.id,
            finding.revision,
            finding.severity,
            finding.title,
            finding.decision.label()
        ));
    }
    for approval in &workflow.approvals {
        lines.push(format!("approved v{}", approval.revision));
    }
    for task in workflow.split.iter().flat_map(|s| &s.tasks) {
        lines.push(format!(
            "task {} {}: {:?}",
            task.number, task.title, task.state
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subcommands_parse_and_tui_options_do_not() {
        let cli =
            Cli::try_parse_from(["fleetui", "task", "merge", "2", "--yes", "--json"]).unwrap();
        assert!(cli.json);
        assert!(matches!(
            cli.command,
            Command::Task {
                action: TaskArg::Merge,
                number: 2,
                yes: true
            }
        ));
        let cli = Cli::try_parse_from(["fleetui", "serve"]).unwrap();
        assert!(matches!(cli.command, Command::Serve { addr } if addr == "127.0.0.1:7881"));
        assert!(is_command(&["show".into()]));
        assert!(!is_command(&["--cwd".into(), "x".into()]));
        assert!(!is_command(&[]));
    }
}
