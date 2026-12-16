//! End-to-end workflow tests through app routing with real child processes of
//! a fake `codex` executable. No real provider is called.
use super::*;
use crate::app::{input::Action, ui::Mode};
use crate::features::{agent_session, design_workflow::DesignWorkflow};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

struct Temp(PathBuf);
impl Temp {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "fleetui-app-{name}-{}",
            crate::contracts::new_id().unwrap()
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}
fn send(nav: &mut Navigation, code: KeyCode) {
    assert_eq!(nav.key(key(code), 24), Action::None, "{code:?}");
}
fn type_text(nav: &mut Navigation, text: &str) {
    for ch in text.chars() {
        let action = nav.key(key(KeyCode::Char(ch)), 24);
        assert_eq!(action, Action::None, "{ch:?} must stay text");
    }
}

/// A fake Codex CLI: authors return a draft; reviewers return one finding,
/// or sleep when the frozen document asks them to.
fn provider(directory: &Path) -> PathBuf {
    let draft = serde_json::to_string(
        &serde_json::json!({"kind":"draft","questions":[],"markdown":"# Draft\n\nGenerated.\n"})
            .to_string(),
    )
    .unwrap();
    let review = serde_json::to_string(
        &serde_json::json!({"summary":"ok","findings":[{"severity":"major","title":"Token renewal","explanation":"Missing expiry.","evidence":["Draft"],"recommendation":"Add it."}]})
            .to_string(),
    )
    .unwrap();
    let body = format!(
        r#"prompt=$(cat)
echo "$@" >> "{log}"
if [ -n "$CODEX_HOME" ]; then echo "home=$CODEX_HOME auth=$(readlink "$CODEX_HOME/auth.json") files=$(ls -A "$CODEX_HOME" | tr '\n' ',') cfg=$(tr '\n' ' ' < "$CODEX_HOME/config.toml")" >> "{env}"; fi
case "$prompt" in
  *REVIEWER*SLOW-REVIEW*) echo $$ >> "{pids}"; sleep 30; exit 0 ;;
  *REVIEWER*) msg={review} ;;
  *) msg={draft} ;;
esac
printf '{{"type":"thread.started","thread_id":"t"}}\n'
printf '{{"type":"item.completed","item":{{"type":"agent_message","text":%s}}}}\n' "$msg"
printf '{{"type":"turn.completed"}}\n'"#,
        log = directory.join("calls.log").display(),
        env = directory.join("homes.log").display(),
        pids = directory.join("pids").display(),
        review = shell_quote(&review),
        draft = shell_quote(&draft),
    );
    agent_session::fake_provider(directory, &body)
}
/// A job owner whose isolated homes link to a fake login, never the real one.
fn fake_jobs(directory: &Path) -> crate::features::agent_session::Jobs {
    let source = directory.join("codex-source");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("auth.json"), "{}").unwrap();
    fs::write(
        source.join("config.toml"),
        "model = \"m-test\"\nmodel_reasoning_effort = \"high\"\nnotify = [\"x\"]\n[mcp_servers.docs]\ncommand = \"docs\"\n",
    )
    .unwrap();
    fs::write(source.join("AGENTS.md"), "GLOBAL INSTRUCTIONS").unwrap();
    crate::features::agent_session::Jobs::with_source_home(source)
}
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}
fn calls(directory: &Path) -> usize {
    fs::read_to_string(directory.join("calls.log"))
        .map(|s| s.lines().count())
        .unwrap_or(0)
}
fn wait(
    nav: &mut Navigation,
    jobs: &mut crate::features::agent_session::Jobs,
    until: impl Fn(&Navigation) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !until(nav) {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for workflow jobs"
        );
        pump(nav, jobs);
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn open(nav: &mut Navigation, state: &Path, project: &Path, program: PathBuf) {
    // What dispatch does for Action::OpenWorkflow.
    if nav.workflow.is_none() {
        nav.workflow = Some(DesignWorkflow::open(state.into(), project.into(), program));
    }
    nav.workflow.as_mut().unwrap().show_start();
    nav.show_workflow();
}
fn wf(nav: &Navigation) -> &DesignWorkflow {
    nav.workflow.as_ref().unwrap()
}

#[test]
fn actions_menu_opens_workflow_and_brief_to_reviewed_draft_runs_real_jobs() {
    let _serial = crate::contracts::process_test_lock();
    let state = Temp::new("state");
    let project = Temp::new("project");
    let bin = Temp::new("bin");
    let program = provider(&bin.0);
    let mut jobs = fake_jobs(&bin.0);
    let mut nav = Navigation::default();
    // Actions -> Design workflow, before any assistant session exists.
    nav.key(crate::presentation::shortcuts::event(nav.menu_key), 24);
    nav.ux.menu = Some(17);
    assert_eq!(nav.key(key(KeyCode::Enter), 24), Action::OpenWorkflow);
    open(&mut nav, &state.0, &project.0, program);
    assert!(nav.workflow_visible);
    assert_eq!(
        crate::app::guidance::context(&nav),
        crate::app::guidance::Context::Workflow
    );
    // New brief: text containing shortcut letters stays text.
    send(&mut nav, KeyCode::Enter);
    send(&mut nav, KeyCode::Enter);
    type_text(&mut nav, "Auth design: q j k a r ? / done");
    send(&mut nav, KeyCode::Esc);
    for _ in 0..4 {
        send(&mut nav, KeyCode::Tab);
    }
    send(&mut nav, KeyCode::Enter); // [Save and draft]
    wait(&mut nav, &mut jobs, |nav| {
        wf(nav).workflow().is_some_and(|w| w.revisions.len() == 1)
    });
    let document = project.0.join("docs/design/auth-design-q-j-k-a-r-done.md");
    assert_eq!(
        fs::read_to_string(&document).unwrap(),
        "# Draft\n\nGenerated.\n"
    );
    assert_eq!(calls(&bin.0), 1);
    let author_args = fs::read_to_string(bin.0.join("calls.log")).unwrap();
    // The author keeps its thread so it can be opened as a chat; reviewers do not.
    assert!(author_args.contains("exec --json --skip-git-repo-check"));
    assert!(!author_args.contains("--ephemeral"));
    assert!(author_args.contains("--sandbox read-only"));
    // Review: three sequential real processes.
    send(&mut nav, KeyCode::Char('R'));
    send(&mut nav, KeyCode::Enter); // [Enter] Start review
    wait(&mut nav, &mut jobs, |nav| {
        wf(nav).workflow().is_some_and(|w| {
            w.attempts[0]
                .checks
                .iter()
                .all(|c| !matches!(format!("{:?}", c.state).as_str(), "Running" | "Queued"))
        })
    });
    assert_eq!(calls(&bin.0), 4);
    let log = fs::read_to_string(bin.0.join("calls.log")).unwrap();
    assert_eq!(log.matches("project_doc_max_bytes=0").count(), 3);
    assert_eq!(log.matches("--ephemeral").count(), 3);
    // Each reviewer ran in its own fresh home: only the login link and model settings.
    let homes = fs::read_to_string(bin.0.join("homes.log")).unwrap();
    let homes: Vec<&str> = homes.lines().collect();
    assert_eq!(
        homes.len(),
        3,
        "author uses the user's home; reviewers do not"
    );
    let source = bin.0.join("codex-source/auth.json");
    for line in &homes {
        assert!(
            line.contains(&format!("auth={}", source.display())),
            "{line}"
        );
        assert!(line.contains("files=auth.json,config.toml,"), "{line}");
        assert!(line.contains("model = \"m-test\"") && line.contains("model_reasoning_effort"));
        assert!(
            !line.contains("mcp_servers") && !line.contains("notify"),
            "{line}"
        );
    }
    let distinct: std::collections::HashSet<&str> =
        homes.iter().map(|l| l.split(' ').next().unwrap()).collect();
    assert_eq!(distinct.len(), 3, "one fresh home per check");
    for line in &homes {
        let home = line.split(' ').next().unwrap().trim_start_matches("home=");
        assert!(
            !Path::new(home).exists(),
            "isolated home removed after the job"
        );
    }
    assert!(log.contains("--disable shell_tool") && log.contains("web_search=\"disabled\""));
    assert!(!log.contains("resume") && !log.contains("dangerously"));
    let workflow = wf(&nav).workflow().unwrap();
    assert_eq!(workflow.findings.len(), 3);
    assert!(
        workflow.attempts[0]
            .checks
            .iter()
            .all(|c| c.args.iter().any(|a| a == "read-only"))
    );
    // Closing the view leaves the workflow state; nothing reaches a PTY.
    send(&mut nav, KeyCode::Esc);
    assert!(!nav.workflow_visible);
    assert_eq!(nav.mode(), Mode::Overview);
    drop(jobs);
}

#[test]
fn close_keeps_jobs_running_stop_review_cancels_and_quit_cleans_children() {
    let _serial = crate::contracts::process_test_lock();
    let state = Temp::new("state");
    let project = Temp::new("project");
    let bin = Temp::new("bin");
    fs::write(project.0.join("doc.md"), "# SLOW-REVIEW\n").unwrap();
    let program = provider(&bin.0);
    let mut jobs = fake_jobs(&bin.0);
    let mut nav = Navigation::default();
    nav.has_session = true;
    nav.process_active = true;
    nav.set_mode(Mode::Insert);
    open(&mut nav, &state.0, &project.0, program);
    send(&mut nav, KeyCode::Down);
    send(&mut nav, KeyCode::Enter); // Existing document
    send(&mut nav, KeyCode::Enter);
    type_text(&mut nav, "doc.md");
    send(&mut nav, KeyCode::Esc);
    for _ in 0..2 {
        send(&mut nav, KeyCode::Tab);
    }
    send(&mut nav, KeyCode::Enter); // [Import]
    assert!(wf(&nav).workflow().is_some());
    send(&mut nav, KeyCode::Char('R'));
    send(&mut nav, KeyCode::Enter);
    wait(&mut nav, &mut jobs, |_| {
        fs::read_to_string(bin.0.join("pids")).is_ok_and(|s| s.lines().count() == 1)
    });
    // Close the view: the job keeps running and focus does not jump to the PTY.
    send(&mut nav, KeyCode::Esc);
    assert!(!nav.workflow_visible);
    assert_eq!(
        nav.mode(),
        Mode::Normal,
        "never silently back to live input"
    );
    pump(&mut nav, &mut jobs);
    assert_eq!(jobs.active(), 1);
    // Reopen at the same place; stop the review from Jobs.
    open(&mut nav, &state.0, &project.0, PathBuf::from("unused"));
    send(&mut nav, KeyCode::Enter); // Continue
    send(&mut nav, KeyCode::Char('4'));
    send(&mut nav, KeyCode::Char('s')); // [s]top asks first
    assert_eq!(jobs.active(), 1, "nothing stops before the confirmation");
    send(&mut nav, KeyCode::Char('y'));
    wait(&mut nav, &mut jobs, |_| true);
    let deadline = Instant::now() + Duration::from_secs(10);
    while jobs.active() > 0 {
        assert!(Instant::now() < deadline);
        pump(&mut nav, &mut jobs);
        std::thread::sleep(Duration::from_millis(10));
    }
    pump(&mut nav, &mut jobs);
    let states: Vec<String> = wf(&nav).workflow().unwrap().attempts[0]
        .checks
        .iter()
        .map(|c| format!("{:?}", c.state))
        .collect();
    assert_eq!(states, ["Cancelled", "Cancelled", "Cancelled"]);
    assert_eq!(calls(&bin.0), 1, "queued checks never started");
    // Retry, then quit: shutdown stops every owned child.
    send(&mut nav, KeyCode::Char('t')); // re[t]ry asks first
    send(&mut nav, KeyCode::Char('y'));
    wait(&mut nav, &mut jobs, |_| {
        fs::read_to_string(bin.0.join("pids")).is_ok_and(|s| s.lines().count() == 2)
    });
    assert_eq!(nav.ux.workflow_jobs, 1);
    for event in jobs.shutdown(Duration::from_secs(5)) {
        nav.workflow.as_mut().unwrap().on_event(event);
    }
    assert_eq!(jobs.active(), 0);
    for pid in fs::read_to_string(bin.0.join("pids")).unwrap().lines() {
        let pid: i32 = pid.trim().parse().unwrap();
        // SAFETY: signal 0 only probes for existence.
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0);
    }
}

#[test]
fn comment_draft_survives_help_menu_views_and_paste_never_triggers_actions() {
    for vim in [false, true] {
        let state = Temp::new("state");
        let project = Temp::new("project");
        fs::write(project.0.join("doc.md"), "# Doc\n").unwrap();
        let mut nav = Navigation::default();
        nav.vim = vim;
        nav.has_session = true;
        nav.process_active = true;
        nav.set_mode(Mode::Normal);
        open(&mut nav, &state.0, &project.0, PathBuf::from("unused"));
        send(&mut nav, KeyCode::Down);
        send(&mut nav, KeyCode::Enter);
        send(&mut nav, KeyCode::Enter);
        type_text(&mut nav, "doc.md");
        send(&mut nav, KeyCode::Esc);
        send(&mut nav, KeyCode::Tab);
        send(&mut nav, KeyCode::Tab);
        send(&mut nav, KeyCode::Enter);
        // Inject one finding as if a review had produced it.
        let workflow = nav.workflow.as_mut().unwrap();
        workflow.inject_finding_for_tests();
        workflow.set_size(80, 24);
        send(&mut nav, KeyCode::Enter); // open detail (narrow)
        send(&mut nav, KeyCode::Char('c')); // [c]omment
        // Space is the Vim leader outside text entry; inside it is text.
        type_text(&mut nav, "jkar?/ q :x ");
        assert!(nav.ux.menu.is_none());
        let workflow = nav.workflow.as_mut().unwrap();
        workflow.paste("pasted\nlines");
        // Help opens and closes without losing text, cursor or target.
        nav.key(crate::presentation::shortcuts::event(nav.help_key), 24);
        assert!(nav.help);
        assert_eq!(
            crate::app::guidance::context(&nav),
            crate::app::guidance::Context::Workflow
        );
        nav.key(key(KeyCode::Esc), 24);
        assert!(!nav.help);
        let workflow = nav.workflow.as_ref().unwrap();
        assert!(workflow.text_entry());
        assert_eq!(workflow.comment.text, "jkar?/ q :x pasted\nlines");
        // Visit another view through Actions and return through Actions.
        nav.key(crate::presentation::shortcuts::event(nav.menu_key), 24);
        nav.ux.menu = Some(1); // Activity
        let _ = nav.key(key(KeyCode::Enter), 24);
        assert!(!nav.workflow_visible);
        open(&mut nav, &state.0, &project.0, PathBuf::from("unused"));
        send(&mut nav, KeyCode::Enter); // Continue
        let workflow = nav.workflow.as_mut().unwrap();
        workflow.set_size(120, 32);
        assert_eq!(workflow.comment.text, "jkar?/ q :x pasted\nlines");
        assert_eq!(workflow.current().unwrap().id, "F-1");
        // Back to assistant through Actions: Vim returns to NORMAL, direct to the
        // assistant; the workflow position is kept for the next visit.
        nav.key(crate::presentation::shortcuts::event(nav.menu_key), 24);
        nav.ux.menu = Some(0);
        let action = nav.key(key(KeyCode::Enter), 24);
        assert_eq!(action, Action::Live);
        assert!(!nav.workflow_visible);
        assert_eq!(nav.mode(), if vim { Mode::Normal } else { Mode::Insert });
        assert!(nav.workflow.as_ref().unwrap().workflow().is_some());
    }
}

#[test]
fn implement_after_approval_reaches_the_host_as_one_handoff_signal() {
    let state = Temp::new("state");
    let project = Temp::new("project");
    let bin = Temp::new("bin");
    fs::write(project.0.join("doc.md"), "# Plan\n").unwrap();
    let mut jobs = fake_jobs(&bin.0);
    let mut nav = Navigation::default();
    nav.has_session = true;
    nav.process_active = true;
    open(&mut nav, &state.0, &project.0, PathBuf::from("unused"));
    {
        let engine = nav.workflow.as_mut().unwrap().engine.as_mut().unwrap();
        engine.import("doc.md", "").unwrap();
        engine.approve().unwrap();
    }
    send(&mut nav, KeyCode::Enter); // Continue
    // pump tells the view an assistant is running, so it offers to paste.
    assert!(pump(&mut nav, &mut jobs).is_empty());
    assert!(wf(&nav).assistant);
    send(&mut nav, KeyCode::Char('I'));
    assert!(wf(&nav).page_buttons()[0].contains("Paste into the assistant"));
    send(&mut nav, KeyCode::Enter);
    let signals = pump(&mut nav, &mut jobs);
    assert!(
        matches!(signals.as_slice(), [Signal::Implement(text)] if text.contains("`doc.md`")),
        "{signals:?}"
    );
    assert_eq!(calls(&bin.0), 0, "the handoff runs no provider job");
    // No assistant: the view says the prompt goes to the clipboard instead.
    nav.process_active = false;
    pump(&mut nav, &mut jobs);
    assert!(!wf(&nav).assistant);
}

#[test]
fn vim_command_and_leader_reach_the_workflow_and_actions() {
    let mut nav = Navigation::default();
    nav.vim = true;
    assert_eq!(
        super::super::vim::command(&mut nav, "workflow"),
        Action::OpenWorkflow
    );
    let state = Temp::new("state");
    let project = Temp::new("project");
    open(&mut nav, &state.0, &project.0, PathBuf::from("unused"));
    // Outside text entry the Vim leader opens Actions instead of reaching the workflow.
    assert_eq!(nav.key(key(KeyCode::Char(' ')), 24), Action::None);
    assert!(nav.ux.menu.is_some());
    assert!(
        nav.workflow_visible,
        "the workflow stays underneath Actions"
    );
    nav.key(key(KeyCode::Esc), 24);
    assert!(nav.ux.menu.is_none());
    assert!(nav.workflow_visible);
}

#[test]
fn workflow_jobs_appear_as_agents_with_assignments_on_the_map() {
    use crate::contracts::workflow::{JobEvent, JobOutcome};
    let state = Temp::new("state");
    let project = Temp::new("project");
    fs::write(project.0.join("doc.md"), "# Doc\n").unwrap();
    let mut nav = Navigation::default();
    open(&mut nav, &state.0, &project.0, PathBuf::from("unused"));
    let workflow = nav.workflow.as_mut().unwrap();
    workflow
        .engine
        .as_mut()
        .unwrap()
        .import("doc.md", "")
        .unwrap();
    workflow.engine.as_mut().unwrap().start_review().unwrap();
    // First check finished with a finding, the second is running.
    let mut effects = workflow.take_effects();
    let crate::features::design_workflow::Effect::Start(first) = effects.remove(0) else {
        panic!("expected a job");
    };
    workflow.on_event(JobEvent::Finished {
        id: first.id.clone(),
        outcome: JobOutcome::Completed {
            message: r#"{"summary":"s","findings":[{"severity":"major","title":"Token renewal","explanation":"e","evidence":[],"recommendation":"r"}]}"#.into(),
            thread: None,
            tools: Vec::new(),
        },
    });
    let (records, calls) = workflow.map_overlay();
    assert_eq!(records.len(), 4, "coordinator and three reviewers");
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].status, "completed");
    assert_eq!(calls[1].status, "ongoing");
    assert!(calls[0].input.contains("Architecture review of frozen v1"));
    assert!(calls[0].output.contains("F-1 [MAJOR] Token renewal"));
    let mut snapshot = crate::contracts::Snapshot {
        entries: Vec::new(),
        activity: Default::default(),
        communications: Default::default(),
        timeline: Default::default(),
        mcp_messages: Default::default(),
        agent_records: Vec::new(),
        log_path: None,
        notes: Vec::new(),
        connected: false,
        clipped: 0,
        inventory_pending: false,
        mappings: Vec::new(),
        provider: crate::contracts::provider::Provider::Codex,
        version: "test".into(),
        hooks_enabled: false,
        attention: Default::default(),
    };
    snapshot.agent_records.extend(records);
    snapshot.communications.extend(calls);
    let theme = crate::presentation::theme::Theme::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 48)).unwrap();
    terminal
        .draw(|f| {
            crate::features::communication_map::draw(
                f,
                &mut nav.editor.map,
                Some(&snapshot),
                &theme,
                "Main process: none",
            )
        })
        .unwrap();
    let screen = format!("{:?}", terminal.backend().buffer());
    assert!(screen.contains("Design workflow"), "{screen}");
    // Factory's own jobs are shown without pressing x (the map rebuilds
    // its graph on the next draw, so draw twice like the live loop).
    let mut shown = String::new();
    for _ in 0..2 {
        terminal
            .draw(|f| {
                crate::features::communication_map::draw(
                    f,
                    &mut nav.editor.map,
                    Some(&snapshot),
                    &theme,
                    "Main process: none",
                )
            })
            .unwrap();
        shown = format!("{:?}", terminal.backend().buffer());
    }
    assert!(shown.contains("Reviewer: Architecture"), "{shown}");
    assert!(
        shown.contains("Author") || shown.contains("Reviewer: Requirements"),
        "{shown}"
    );
}

#[test]
fn an_approved_plan_is_split_implemented_verified_and_merged_by_key() {
    let _serial = crate::contracts::process_test_lock();
    let state = Temp::new("split-state");
    let project = Temp::new("split-project");
    let bin = Temp::new("split-bin");
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(&project.0)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?} {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    fs::create_dir(project.0.join("docs")).unwrap();
    fs::write(project.0.join("docs/plan.md"), "# Plan\n").unwrap();
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "t@example.invalid"]);
    git(&["config", "user.name", "T"]);
    git(&["config", "commit.gpgsign", "false"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "init"]);
    let quoted =
        |value: serde_json::Value| shell_quote(&serde_json::to_string(&value.to_string()).unwrap());
    let program = agent_session::fake_provider(
        &bin.0,
        &format!(
            r#"case "$(cat)" in
  *"You split an APPROVED"*) msg={split} ;;
  *"TASK 1"*) echo one > one.txt; msg={answer} ;;
  *) test -f one.txt && echo two > two.txt; msg={answer} ;;
esac
printf '{{"type":"item.completed","item":{{"type":"agent_message","text":%s}}}}\n' "$msg"
printf '{{"type":"turn.completed"}}\n'"#,
            split = quoted(serde_json::json!({"tasks": [
                {"title": "One", "instructions": "Create one.txt", "files": ["one.txt"], "depends_on": [], "verify": ["test -f one.txt"]},
                {"title": "Two", "instructions": "Create two.txt", "files": ["two.txt"], "depends_on": [1], "verify": ["test -f two.txt"]},
            ]})),
            answer = quoted(serde_json::json!({"summary": "done", "blocked": ""})),
        ),
    );
    let mut jobs = fake_jobs(&bin.0);
    let mut nav = Navigation::default();
    open(&mut nav, &state.0, &project.0, program);
    {
        let engine = nav.workflow.as_mut().unwrap().engine.as_mut().unwrap();
        engine.import("docs/plan.md", "").unwrap();
        engine.approve().unwrap();
    }
    let keys = |nav: &mut Navigation, text: &str| {
        for c in text.chars() {
            send(nav, KeyCode::Char(c));
        }
    };
    send(&mut nav, KeyCode::Enter);
    keys(&mut nav, "5py");
    wait(&mut nav, &mut jobs, |nav| wf(nav).tasks().len() == 2);
    for (select, number) in [("g", 1), ("G", 2)] {
        keys(&mut nav, select);
        let label = |nav: &Navigation| wf(nav).tasks()[number - 1].state.label();
        keys(&mut nav, "xy");
        wait(&mut nav, &mut jobs, |nav| label(nav) != "RUNNING");
        assert_eq!(label(&nav), "VERIFIED", "{:?}", wf(&nav).tasks());
        keys(&mut nav, "my");
        wait(&mut nav, &mut jobs, |nav| label(nav) != "RUNNING");
        assert_eq!(label(&nav), "MERGED", "{:?}", wf(&nav).tasks());
    }
    assert_eq!(git(&["log", "--format=%s"]), "Two\nOne\ninit");
    assert_eq!(git(&["status", "--porcelain"]), "");
    assert_eq!(git(&["worktree", "list"]).lines().count(), 1);
    assert_eq!(git(&["branch", "--format=%(refname:short)"]), "main");
}

#[test]
fn narrow_workflow_footer_keeps_the_views_own_keys_and_one_help_hint() {
    let state = Temp::new("hints-state");
    let project = Temp::new("hints-project");
    fs::create_dir(project.0.join("docs")).unwrap();
    fs::write(project.0.join("docs/plan.md"), "# Plan\n").unwrap();
    let mut nav = Navigation::default();
    open(&mut nav, &state.0, &project.0, "fake-codex".into());
    nav.workflow
        .as_mut()
        .unwrap()
        .engine
        .as_mut()
        .unwrap()
        .import("docs/plan.md", "")
        .unwrap();
    send(&mut nav, KeyCode::Enter);
    let config = crate::app::config::Config::parse(Vec::<std::ffi::OsString>::new()).unwrap();
    let theme = crate::presentation::theme::Theme::default();
    let footer = |width: u16| {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 24)).unwrap();
        terminal
            .draw(|f| super::super::guidance::draw_hints(f, &nav, &config, &theme))
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..width)
            .map(|x| buffer[(x, 23)].symbol().to_string())
            .collect::<String>()
    };
    let narrow = footer(80);
    for key in ["[a/r/d/u] Decide", "[c] Comment", "[f] Filter"] {
        assert!(narrow.contains(key), "{narrow}");
    }
    let wide = footer(160);
    assert!(
        wide.contains("[⇧W ⇧R ⇧A ⇧I] Steps") && wide.contains("[?] Help"),
        "{wide}"
    );
    assert!(
        !wide.contains("Alt+i") && !narrow.contains("Alt+i"),
        "{wide}"
    );
}
