//! Acceptance tests for the workflow engine and view with simulated provider
//! events. Real processes are exercised by the app-level tests with a fake CLI.
use super::{
    engine::Effect,
    model::*,
    store::Temp,
    ui::{DesignWorkflow, Outcome, Page, Stop},
};
use crate::contracts::workflow::{JobEvent, JobOutcome, JobRequest, JobRole};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::fs;

struct Fixture {
    state: Temp,
    project: Temp,
}
impl Fixture {
    fn new() -> Self {
        Self {
            state: Temp::new("wf-state"),
            project: Temp::new("wf-project"),
        }
    }
    /// Reopen like a restarted Factory. A child spawned by a parallel test may
    /// hold a duplicate of the lock descriptor until its exec, so retry briefly.
    fn open(&self) -> DesignWorkflow {
        for _ in 0..200 {
            let wf = DesignWorkflow::open(
                self.state.0.clone(),
                self.project.0.clone(),
                "fake-codex".into(),
            );
            if !matches!(&wf.engine, Err(e) if e.contains("another Factory")) {
                return wf;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("workflow store stayed locked");
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.project.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.project.0.join(path)).unwrap()
    }
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}
fn chars(wf: &mut DesignWorkflow, text: &str) {
    for ch in text.chars() {
        wf.key(key(KeyCode::Char(ch)));
    }
}
fn starts(wf: &mut DesignWorkflow) -> Vec<JobRequest> {
    wf.take_effects()
        .into_iter()
        .filter_map(|e| match e {
            Effect::Start(request) => Some(request),
            _ => None,
        })
        .collect()
}
/// Simulate a provider run of `request` ending with `outcome`.
fn run(wf: &mut DesignWorkflow, request: &JobRequest, outcome: JobOutcome) {
    wf.on_event(JobEvent::Started {
        id: request.id.clone(),
        args: vec!["exec".into(), "--json".into()],
    });
    wf.on_event(JobEvent::Finished {
        id: request.id.clone(),
        outcome,
    });
}
fn done(message: &str) -> JobOutcome {
    JobOutcome::Completed {
        message: message.into(),
        thread: None,
        tools: Vec::new(),
    }
}
const DRAFT: &str = r##"{"kind":"draft","questions":[],"markdown":"# Auth\n\n## Problem and goals\nRenew tokens.\n"}"##;
fn review(findings: &[(&str, &str)]) -> String {
    let items: Vec<String> = findings
        .iter()
        .map(|(severity, title)| {
            format!(
                r#"{{"severity":"{severity}","title":"{title}","explanation":"why","evidence":["Problem"],"recommendation":"fix"}}"#
            )
        })
        .collect();
    format!(r#"{{"summary":"s","findings":[{}]}}"#, items.join(","))
}
fn engine(wf: &mut DesignWorkflow) -> &mut super::engine::Engine {
    wf.engine.as_mut().unwrap()
}
fn workflow(wf: &DesignWorkflow) -> &Workflow {
    wf.workflow().unwrap()
}
/// Run the three checks of the active attempt with the given results.
fn review_all(wf: &mut DesignWorkflow, results: [JobOutcome; 3]) -> Vec<JobRequest> {
    let mut requests = Vec::new();
    for outcome in results {
        let started = starts(wf);
        assert!(started.len() <= 1, "checks must run one at a time");
        let Some(request) = started.into_iter().next() else {
            break;
        };
        run(wf, &request, outcome);
        requests.push(request);
    }
    requests
}

#[test]
fn ac1_brief_questions_answers_draft_and_restart() {
    let fx = Fixture::new();
    fx.write("src/lib.rs", "pub fn renew() {}\n");
    let mut wf = fx.open();
    // Actions -> Design workflow -> New brief.
    assert_eq!(wf.start_options(), ["New brief", "Existing document"]);
    wf.key(key(KeyCode::Enter));
    assert_eq!(wf.page, Page::Brief);
    // An empty brief is rejected and nothing is lost or started.
    for _ in 0..3 {
        wf.key(key(KeyCode::Tab));
    }
    wf.key(key(KeyCode::Enter));
    assert!(wf.form.error.as_deref().unwrap().contains("Describe"));
    assert!(starts(&mut wf).is_empty());
    wf.form.focus = 0;
    wf.key(key(KeyCode::Enter));
    chars(&mut wf, "Auth token renewal");
    wf.key(key(KeyCode::Enter));
    chars(&mut wf, "keep jkar?/ text");
    wf.key(key(KeyCode::Tab));
    wf.key(key(KeyCode::Tab));
    wf.key(key(KeyCode::Enter));
    chars(&mut wf, "src/lib.rs");
    wf.key(key(KeyCode::Esc));
    wf.form.focus = 4; // [Save and draft]
    wf.key(key(KeyCode::Enter));
    assert_eq!(wf.page, Page::Main, "{:?}", wf.form.error);
    let saved = workflow(&wf).clone();
    assert_eq!(saved.brief, "Auth token renewal\nkeep jkar?/ text");
    assert_eq!(saved.document, "docs/design/auth-token-renewal.md");
    assert_eq!(saved.evidence, ["src/lib.rs"]);
    let author = starts(&mut wf).pop().unwrap();
    assert_eq!(author.role, JobRole::Author);
    assert!(author.prompt.contains("pub fn renew()"));
    assert!(author.prompt.contains("keep jkar?/ text"));
    run(
        &mut wf,
        &author,
        done(r#"{"kind":"questions","questions":["Which tokens?","Expiry?"],"markdown":""}"#),
    );
    assert_eq!(wf.author_label(), "Questions");
    wf.key(key(KeyCode::Char('W')));
    assert_eq!(wf.page, Page::Questions);
    wf.key(key(KeyCode::Enter));
    chars(&mut wf, "OAuth refresh tokens");
    wf.key(key(KeyCode::Esc));
    // Answers persist at the boundary, before Continue.
    let reopened = DesignWorkflow::open(
        fx.state.0.clone(),
        fx.project.0.clone(),
        "fake-codex".into(),
    );
    assert!(matches!(reopened.engine, Err(ref e) if e.contains("another Factory")));
    drop(reopened);
    assert_eq!(
        workflow(&wf).exchanges[0].answers[0],
        "OAuth refresh tokens"
    );
    assert!(!workflow(&wf).exchanges[0].sent);
    wf.form.focus = 2; // [Continue]
    wf.key(key(KeyCode::Enter));
    assert_eq!(wf.page, Page::Main, "{:?}", wf.form.error);
    let second = starts(&mut wf).pop().unwrap();
    assert!(second.prompt.contains("Q1: Which tokens?"));
    assert!(second.prompt.contains("OAuth refresh tokens"));
    run(&mut wf, &second, done(DRAFT));
    assert_eq!(workflow(&wf).revisions.len(), 1);
    assert!(
        fx.read("docs/design/auth-token-renewal.md")
            .starts_with("# Auth")
    );
    // Restart: a new instance reads the same workflow and draft.
    drop(wf);
    let mut wf = fx.open();
    assert_eq!(wf.start_options()[0], "Continue saved workflow");
    wf.key(key(KeyCode::Enter));
    assert_eq!(wf.page, Page::Main);
    assert_eq!(
        engine(&mut wf).revision_text(1).unwrap(),
        fx.read("docs/design/auth-token-renewal.md")
    );
    assert_eq!(
        wf.status(),
        "DRAFT READY: not reviewed — [R]eview starts the reviewers"
    );
}

#[test]
fn ac2_ac3_import_and_three_isolated_sequential_reviews() {
    let fx = Fixture::new();
    fx.write("docs/a.md", "# Existing design\n");
    fx.write("notes.txt", "evidence body\n");
    let mut wf = fx.open();
    engine(&mut wf).import("docs/a.md", "notes.txt").unwrap();
    assert!(starts(&mut wf).is_empty(), "import never runs the author");
    assert_eq!(fx.read("docs/a.md"), "# Existing design\n");
    // Make author context exist that reviewers must not see.
    let e = engine(&mut wf);
    e.workflow.as_mut().unwrap().brief = "SECRET AUTHOR BRIEF".into();
    e.workflow.as_mut().unwrap().exchanges.push(Exchange {
        job: "j".into(),
        questions: vec!["AUTHOR QUESTION".into()],
        answers: vec!["AUTHOR ANSWER".into()],
        sent: true,
    });
    e.start_review().unwrap();
    let requests = review_all(
        &mut wf,
        [
            done(&review(&[("major", "PRIOR REPORT TITLE")])),
            done(&review(&[])),
            done(&review(&[("minor", "Naming")])),
        ],
    );
    assert_eq!(requests.len(), 3);
    let frozen = |prompt: &str| prompt[prompt.find("DOCUMENT UNDER REVIEW").unwrap()..].to_owned();
    for request in &requests {
        assert_eq!(request.role, JobRole::Reviewer);
        assert_eq!(frozen(&request.prompt), frozen(&requests[0].prompt));
        assert!(request.prompt.contains("evidence body"));
        for leaked in [
            "SECRET AUTHOR BRIEF",
            "AUTHOR QUESTION",
            "AUTHOR ANSWER",
            "PRIOR REPORT TITLE",
        ] {
            assert!(!request.prompt.contains(leaked), "{leaked} leaked");
        }
        assert!(
            request.cwd.starts_with(&fx.state.0),
            "reviewer cwd is the snapshot"
        );
        assert_ne!(request.id, requests[0].id.clone() + "x");
    }
    let ids: std::collections::HashSet<_> = requests.iter().map(|r| r.id.clone()).collect();
    assert_eq!(ids.len(), 3, "each check is its own fresh job");
    let attempt = &workflow(&wf).attempts[0];
    assert!(
        attempt
            .checks
            .iter()
            .all(|c| c.state == JobState::Succeeded)
    );
    assert!(
        attempt.checks[0]
            .context
            .contains("Own CODEX_HOME per check")
    );
    let homes: std::collections::HashSet<_> = requests
        .iter()
        .map(|r| {
            r.isolated_home
                .clone()
                .expect("reviewers get an isolated home")
        })
        .collect();
    assert_eq!(homes.len(), 3, "a fresh home per check");
    assert!(homes.iter().all(|h| h.starts_with(&fx.state.0)));
    assert_eq!(attempt.checks[0].args, ["exec", "--json"]);
    let findings = &workflow(&wf).findings;
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].attempt, attempt.id);
    assert_eq!(findings[0].revision, 1);
    assert_eq!(findings[0].perspective, Perspective::Architecture);
    assert_eq!(findings[0].workflow, workflow(&wf).id);
}

#[test]
fn ac4_dirty_working_tree_evidence_is_frozen_not_head() {
    let _serial = crate::contracts::process_test_lock();
    let fx = Fixture::new();
    fx.write("docs/a.md", "# Doc\n");
    fx.write("src/x.rs", "committed\n");
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&fx.project.0)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    };
    let have_git = git(&["init", "-q"]) && git(&["add", "."]) && git(&["commit", "-qm", "c"]);
    fx.write("src/x.rs", "uncommitted edit\n");
    let mut wf = fx.open();
    engine(&mut wf).import("docs/a.md", "src/x.rs").unwrap();
    engine(&mut wf).start_review().unwrap();
    let request = starts(&mut wf).pop().unwrap();
    assert!(request.prompt.contains("uncommitted edit"));
    assert!(!request.prompt.contains("committed\n````") || !have_git);
    let snapshot = &workflow(&wf).attempts[0];
    let frozen = fs::read_to_string(
        request
            .cwd
            .join("evidence")
            .join(&snapshot.evidence[0].frozen),
    )
    .unwrap();
    assert_eq!(frozen, "uncommitted edit\n");
}

#[test]
fn ac5_empty_review_is_zero_findings_and_malformed_success_fails() {
    let fx = Fixture::new();
    fx.write("docs/a.md", "# Doc\n");
    let mut wf = fx.open();
    engine(&mut wf).import("docs/a.md", "").unwrap();
    engine(&mut wf).start_review().unwrap();
    review_all(
        &mut wf,
        [done(&review(&[])), done(&review(&[])), done(&review(&[]))],
    );
    wf.page = Page::Main;
    assert!(workflow(&wf).approvals.is_empty());
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 32)).unwrap();
    let theme = crate::presentation::theme::Theme::default();
    terminal.draw(|f| wf.draw(f, f.area(), &theme)).unwrap();
    let screen = format!("{:?}", terminal.backend().buffer());
    assert!(screen.contains("0 findings from all checks"), "{screen}");
    assert!(!screen.contains("APPROVED"));
    // Exit 0 with a malformed final response is Failed.
    fx.write("docs/a.md", "# Doc v2\n");
    engine(&mut wf).start_review().unwrap();
    let request = starts(&mut wf).pop().unwrap();
    run(&mut wf, &request, done("Sure! Here are my thoughts."));
    let check = &workflow(&wf).attempts[1].checks[0];
    assert_eq!(check.state, JobState::Failed);
    assert!(check.error.as_deref().unwrap().contains("Malformed"));
}

#[test]
fn ac6_partial_failure_keeps_reports_and_retry_is_explicit_new_attempt() {
    let fx = Fixture::new();
    fx.write("docs/a.md", "# Doc\n");
    let mut wf = fx.open();
    engine(&mut wf).import("docs/a.md", "").unwrap();
    engine(&mut wf).start_review().unwrap();
    let requests = review_all(
        &mut wf,
        [
            done(&review(&[("major", "Kept")])),
            JobOutcome::Failed("Provider exited with exit status: 1".into()),
            done(&review(&[])),
        ],
    );
    assert_eq!(requests.len(), 2, "no further check starts after a failure");
    assert!(starts(&mut wf).is_empty(), "no automatic paid retry");
    let attempt = workflow(&wf).attempts[0].clone();
    assert_eq!(
        attempt.checks.iter().map(|c| c.state).collect::<Vec<_>>(),
        [JobState::Succeeded, JobState::Failed, JobState::Cancelled]
    );
    assert_eq!(workflow(&wf).findings.len(), 1);
    assert!(wf.status().starts_with("PARTIAL: 1/3"));
    engine(&mut wf).retry(&attempt.id).unwrap();
    let retry = workflow(&wf).attempts[1].clone();
    assert_eq!((retry.number, retry.revision), (2, attempt.revision));
    assert_eq!(retry.snapshot, attempt.snapshot);
    assert_eq!(
        workflow(&wf).revisions.len(),
        1,
        "retry is not a new revision"
    );
    assert_eq!(
        retry
            .checks
            .iter()
            .map(|c| c.perspective.clone())
            .collect::<Vec<_>>(),
        [Perspective::Requirements, Perspective::Readiness]
    );
    let again = review_all(
        &mut wf,
        [
            done(&review(&[])),
            done(&review(&[("note", "N")])),
            done(""),
        ],
    );
    assert_eq!(again.len(), 2);
    assert_eq!(workflow(&wf).findings.len(), 2);
    assert_eq!(workflow(&wf).attempts[0].checks[0].findings, Some(1));
    assert!(
        engine(&mut wf).retry(&attempt.id).is_err(),
        "all checks done"
    );
}

fn reviewed(fx: &Fixture, results: [JobOutcome; 3]) -> DesignWorkflow {
    fx.write("docs/a.md", "# Doc\n");
    let mut wf = fx.open();
    engine(&mut wf).import("docs/a.md", "").unwrap();
    engine(&mut wf).start_review().unwrap();
    review_all(&mut wf, results);
    wf.page = Page::Main;
    wf
}

#[test]
fn ac7_accept_persists_leaves_document_and_is_reversible_after_reload() {
    let fx = Fixture::new();
    let mut wf = reviewed(
        &fx,
        [
            done(&review(&[("major", "Token renewal")])),
            done(&review(&[])),
            done(&review(&[])),
        ],
    );
    wf.set_size(120, 32);
    // `a` decides straight from the list.
    assert_eq!(wf.focus, Stop::List);
    wf.key(key(KeyCode::Char('a')));
    let finding = workflow(&wf).findings[0].clone();
    assert_eq!(finding.decision, Decision::Accepted);
    assert_eq!(finding.resolution, Resolution::NeedsChanges);
    assert_eq!(fx.read("docs/a.md"), "# Doc\n");
    drop(wf);
    let mut wf = fx.open();
    assert_eq!(workflow(&wf).findings[0].decision, Decision::Accepted);
    wf.key(key(KeyCode::Enter));
    wf.set_size(120, 32);
    // `r` rejects and starts typing the reason; Esc keeps it.
    wf.key(key(KeyCode::Char('r')));
    assert_eq!(workflow(&wf).findings[0].decision, Decision::Rejected);
    assert!(wf.text_entry() && wf.focus == Stop::Reason);
    chars(&mut wf, "dup of a");
    wf.key(key(KeyCode::Esc));
    assert!(!wf.text_entry());
    assert_eq!(workflow(&wf).findings[0].reason, "dup of a");
    assert_eq!(wf.focus, Stop::List);
}

#[test]
fn ac8_feedback_revision_rereview_and_explicit_approval() {
    let fx = Fixture::new();
    let mut wf = reviewed(
        &fx,
        [
            done(&review(&[("major", "Missing expiry")])),
            done(&review(&[])),
            done(&review(&[])),
        ],
    );
    let id = workflow(&wf).findings[0].id.clone();
    engine(&mut wf).decide(&id, Decision::Accepted).unwrap();
    engine(&mut wf)
        .set_text(&id, false, "Use 15 minutes")
        .unwrap();
    // [W]rite revision opens the feedback preview; nothing starts yet.
    wf.key(key(KeyCode::Char('W')));
    assert_eq!(wf.page, Page::Feedback);
    wf.key(key(KeyCode::Enter));
    chars(&mut wf, "Also add a diagram");
    wf.key(key(KeyCode::Esc));
    let (text, ids) = engine(&mut wf).feedback("Also add a diagram").unwrap();
    assert_eq!(ids, std::slice::from_ref(&id));
    assert!(text.contains("Use 15 minutes") && text.contains("Also add a diagram"));
    assert!(starts(&mut wf).is_empty(), "preview starts nothing");
    wf.form.focus = 1; // Submit to author
    wf.key(key(KeyCode::Enter));
    assert_eq!(wf.page, Page::Main, "{:?}", wf.form.error);
    let author = starts(&mut wf).pop().unwrap();
    assert!(
        author.prompt.contains("APPROVED FEEDBACK") && author.prompt.contains("Missing expiry")
    );
    assert!(author.prompt.contains("CURRENT DRAFT"));
    run(
        &mut wf,
        &author,
        done(r##"{"kind":"draft","questions":[],"markdown":"# Doc\n\nExpiry: 15 minutes.\n"}"##),
    );
    assert_eq!(workflow(&wf).revisions.len(), 2);
    assert_eq!(fx.read("docs/a.md"), "# Doc\n\nExpiry: 15 minutes.\n");
    assert_eq!(
        engine(&mut wf).revision_text(1).unwrap(),
        "# Doc\n",
        "v1 stays readable"
    );
    // Accepted major unresolved finding blocks approval until explicitly resolved.
    assert!(engine(&mut wf).approve().unwrap_err().contains(&id));
    assert_eq!(
        workflow(&wf).findings[0].resolution,
        Resolution::NeedsChanges,
        "never carried forward"
    );
    engine(&mut wf).start_review().unwrap();
    review_all(
        &mut wf,
        [done(&review(&[])), done(&review(&[])), done(&review(&[]))],
    );
    assert_eq!(workflow(&wf).attempts[1].revision, 2);
    engine(&mut wf).resolve(&id, Resolution::Resolved).unwrap();
    wf.key(key(KeyCode::Char('A')));
    assert_eq!(wf.page, Page::Approve);
    wf.key(key(KeyCode::Enter));
    let approval = workflow(&wf).approvals[0].clone();
    assert_eq!(approval.revision, 2);
    assert_eq!(approval.digest, workflow(&wf).revisions[1].digest);
    assert!(
        starts(&mut wf).is_empty(),
        "approval never starts implementation"
    );
    // Changing the document invalidates applicability.
    fx.write("docs/a.md", "# Doc\nchanged\n");
    engine(&mut wf).refresh_live();
    let (_, applies) = engine(&mut wf).approval().unwrap();
    assert!(!applies);
}

#[test]
fn ac9_document_change_during_review_is_stale_and_cannot_be_approved() {
    let fx = Fixture::new();
    fx.write("docs/a.md", "# Doc\n");
    fx.write("e.txt", "e1");
    let mut wf = fx.open();
    engine(&mut wf).import("docs/a.md", "e.txt").unwrap();
    engine(&mut wf).start_review().unwrap();
    let first = starts(&mut wf).pop().unwrap();
    fx.write("docs/a.md", "# Doc edited during review\n");
    fx.write("e.txt", "e2");
    run(&mut wf, &first, done(&review(&[])));
    let rest = review_all(&mut wf, [done(&review(&[])), done(&review(&[])), done("")]);
    for request in rest {
        assert!(request.prompt.contains("# Doc\n") && !request.prompt.contains("edited during"));
    }
    engine(&mut wf).refresh_live();
    wf.page = Page::Main;
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 32)).unwrap();
    let theme = crate::presentation::theme::Theme::default();
    terminal.draw(|f| wf.draw(f, f.area(), &theme)).unwrap();
    let screen = format!("{:?}", terminal.backend().buffer());
    assert!(
        screen.contains("STALE: the working document changed after Review 1 froze v1"),
        "{screen}"
    );
    assert!(
        engine(&mut wf)
            .approve()
            .unwrap_err()
            .contains("no longer matches v1")
    );
    assert_eq!(engine(&mut wf).live.evidence_changed, ["e.txt"]);
}

#[test]
fn ac10_ac11_comment_text_paste_and_resize_preserve_state() {
    let fx = Fixture::new();
    let mut wf = reviewed(
        &fx,
        [
            done(&review(&[("major", "One"), ("minor", "Two")])),
            done(&review(&[])),
            done(&review(&[])),
        ],
    );
    wf.set_size(120, 32);
    wf.key(key(KeyCode::Char('j')));
    let target = wf.current().unwrap().id.clone();
    wf.key(key(KeyCode::Enter)); // detail
    assert_eq!(wf.focus, Stop::Text);
    wf.paste("ignored while not editing");
    assert!(wf.comment.text.is_empty());
    wf.key(key(KeyCode::Char('c')));
    assert_eq!(wf.focus, Stop::Comment);
    assert!(wf.text_entry());
    chars(&mut wf, "jkar?/ q1");
    wf.paste("line one\nline two");
    assert_eq!(wf.focus, Stop::Comment);
    assert!(starts(&mut wf).is_empty());
    assert_eq!(
        workflow(&wf)
            .findings
            .iter()
            .find(|f| f.id == target)
            .unwrap()
            .decision,
        Decision::Undecided
    );
    // 120x32 -> 80x24 -> wide keeps finding, focus and draft.
    for (w, h) in [(80, 24), (120, 32)] {
        wf.set_size(w, h);
        assert_eq!(wf.current().unwrap().id, target);
        assert_eq!(wf.focus, Stop::Comment);
        assert!(wf.text_entry());
        assert_eq!(wf.comment.text, "jkar?/ q1line one\nline two");
    }
    wf.set_size(80, 24);
    assert!(wf.detail_open);
    wf.key(key(KeyCode::Esc));
    assert!(!wf.text_entry());
    assert_eq!(wf.focus, Stop::Text, "editing returns to the detail");
    assert_eq!(
        workflow(&wf)
            .findings
            .iter()
            .find(|f| f.id == target)
            .unwrap()
            .comment,
        "jkar?/ q1line one\nline two",
        "draft saved at the boundary"
    );
    wf.key(key(KeyCode::Esc));
    assert_eq!(wf.focus, Stop::List);
    assert!(!wf.detail_open);
    assert_eq!(wf.key(key(KeyCode::Esc)), Outcome::Close);
    // Filter hides the selection with an explicit fallback and restores it.
    wf.key(key(KeyCode::Char('f'))); // Undecided: both still visible
    let id = workflow(&wf).findings[0].id.clone();
    engine(&mut wf).decide(&id, Decision::Accepted).unwrap();
    wf.selected = Some(id.clone());
    assert_eq!(wf.selection_hidden(), Some(id.as_str()));
    assert_ne!(wf.current().unwrap().id, id);
    for _ in 0..4 {
        wf.key(key(KeyCode::Char('f')));
    }
    assert_eq!(wf.current().unwrap().id, id);
}

#[test]
fn ac12_stop_review_targets_only_its_jobs() {
    let fx = Fixture::new();
    fx.write("docs/a.md", "# Doc\n");
    let mut wf = fx.open();
    engine(&mut wf).import("docs/a.md", "").unwrap();
    engine(&mut wf).start_review().unwrap();
    let running = starts(&mut wf).pop().unwrap();
    engine(&mut wf).stop_review().unwrap();
    let effects = wf.take_effects();
    assert!(matches!(effects.as_slice(), [Effect::Cancel(id)] if *id == running.id));
    wf.on_event(JobEvent::Finished {
        id: running.id.clone(),
        outcome: JobOutcome::Cancelled,
    });
    let states: Vec<_> = workflow(&wf).attempts[0]
        .checks
        .iter()
        .map(|c| c.state)
        .collect();
    assert_eq!(states, [JobState::Cancelled; 3]);
    assert!(starts(&mut wf).is_empty());
}

#[test]
fn ac13_restart_mid_job_is_interrupted_without_new_calls() {
    let fx = Fixture::new();
    let mut wf = reviewed(
        &fx,
        [
            done(&review(&[("major", "Kept")])),
            done(&review(&[])),
            done(&review(&[])),
        ],
    );
    let id = workflow(&wf).findings[0].id.clone();
    engine(&mut wf).decide(&id, Decision::Deferred).unwrap();
    fx.write("docs/a.md", "# Doc 2\n");
    engine(&mut wf).start_review().unwrap();
    let _running = starts(&mut wf);
    drop(wf); // Factory ends while the job runs.
    let mut wf = fx.open();
    assert!(starts(&mut wf).is_empty(), "no automatic new calls");
    let attempt = &workflow(&wf).attempts[1];
    assert_eq!(attempt.checks[0].state, JobState::Interrupted);
    assert_eq!(attempt.checks[1].state, JobState::Interrupted);
    assert!(fs::metadata(fx.state.0.join("workflows")).is_ok());
    assert_eq!(workflow(&wf).findings[0].decision, Decision::Deferred);
    assert!(wf.status().starts_with("INTERRUPTED"));
}

#[test]
fn ac14_invalid_input_and_store_errors_are_visible_and_recoverable() {
    let fx = Fixture::new();
    fx.write("docs/exists.md", "# x\n");
    fx.write("big.txt", &"x".repeat(300 * 1024));
    fs::write(fx.project.0.join("bin.dat"), [0xff, 0xfe]).unwrap();
    let mut wf = fx.open();
    let e = engine(&mut wf);
    assert!(
        e.create_brief("b", "docs/exists.md", "")
            .unwrap_err()
            .contains("already exists")
    );
    assert!(
        e.create_brief("b", "../out.md", "")
            .unwrap_err()
            .contains("outside")
    );
    assert!(
        e.create_brief("b", "x.txt", "")
            .unwrap_err()
            .contains(".md")
    );
    assert!(
        e.create_brief("b", "", "big.txt")
            .unwrap_err()
            .contains("larger")
    );
    assert!(
        e.create_brief("b", "", "bin.dat")
            .unwrap_err()
            .contains("UTF-8")
    );
    assert!(
        e.create_brief("b", "", "missing.rs")
            .unwrap_err()
            .contains("not a regular file")
    );
    assert!(e.import("missing.md", "").is_err());
    fs::create_dir(fx.project.0.join("locked")).unwrap();
    fs::set_permissions(
        fx.project.0.join("locked"),
        fs::Permissions::from_mode(0o500),
    )
    .unwrap();
    let locked = e.create_brief("b", "locked/new.md", "");
    fs::set_permissions(
        fx.project.0.join("locked"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    if unsafe { libc::geteuid() } != 0 {
        assert!(locked.unwrap_err().contains("not writable"));
    }
    assert!(
        e.workflow.is_none(),
        "nothing persisted on validation failure"
    );
    // The form keeps the user's input after a failure.
    wf.key(key(KeyCode::Enter));
    wf.key(key(KeyCode::Enter));
    chars(&mut wf, "brief");
    wf.key(key(KeyCode::Tab));
    wf.key(key(KeyCode::Enter));
    chars(&mut wf, "../x.md");
    wf.key(key(KeyCode::Enter));
    wf.form.focus = 3;
    wf.key(key(KeyCode::Enter));
    assert_eq!(wf.page, Page::Brief);
    assert!(wf.form.error.is_some());
    assert_eq!(wf.form.fields[0].text, "brief");
    drop(wf);
    // Newer schema: visible error, file preserved, New brief archives it.
    let root = fs::read_dir(fx.state.0.join("workflows"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(root.join("workflow.json"), br#"{"schema_version":7}"#).unwrap();
    let mut wf = fx.open();
    let error = engine(&mut wf).load_error.clone().unwrap();
    assert!(error.contains("schema 7"));
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 32)).unwrap();
    let theme = crate::presentation::theme::Theme::default();
    terminal.draw(|f| wf.draw(f, f.area(), &theme)).unwrap();
    assert!(
        format!("{:?}", terminal.backend().buffer())
            .contains("ERROR: The saved workflow uses schema 7")
    );
    engine(&mut wf).create_brief("b", "", "").unwrap();
    let archived = fs::read_dir(root.join("archive"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(fs::read(archived).unwrap(), br#"{"schema_version":7}"#);
    // A read-only store reports failure rather than claiming success.
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&root, fs::Permissions::from_mode(0o500)).unwrap();
    let id = "missing".to_owned();
    let result = engine(&mut wf).set_request("draft text");
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    if unsafe { libc::geteuid() } != 0 {
        assert!(result.is_err(), "{id}");
    }
    // Too small: explicit view, jobs unaffected.
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(50, 12)).unwrap();
    terminal.draw(|f| wf.draw(f, f.area(), &theme)).unwrap();
    assert!(format!("{:?}", terminal.backend().buffer()).contains("too small"));
}

#[test]
fn undecided_major_findings_on_the_approved_revision_block_approval() {
    let fx = Fixture::new();
    let mut wf = reviewed(
        &fx,
        [
            done(&review(&[("blocker", "B"), ("major", "M")])),
            done(&review(&[("minor", "m"), ("note", "n")])),
            done(&review(&[])),
        ],
    );
    let ids: Vec<String> = workflow(&wf)
        .findings
        .iter()
        .map(|f| f.id.clone())
        .collect();
    let check = engine(&mut wf).approval_check().unwrap();
    assert_eq!(
        check.undecided,
        ids[..2],
        "only major/blocker block; minor/note do not"
    );
    let error = engine(&mut wf).approve().unwrap_err();
    assert!(error.contains("Decide first") && error.contains(&ids[0]) && error.contains(&ids[1]));
    // The confirmation screen says why, in text.
    wf.key(key(KeyCode::Enter));
    wf.key(key(KeyCode::Char('A')));
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 32)).unwrap();
    let theme = crate::presentation::theme::Theme::default();
    terminal.draw(|f| wf.draw(f, f.area(), &theme)).unwrap();
    let text = screen(&mut wf, 120, 32);
    assert!(
        text.contains("✗ 2 undecided major/blocker finding(s) on v1"),
        "{text}"
    );
    assert!(text.contains("[Enter] Approve v1 (blocked)"), "{text}");
    assert!(
        text.contains("✓ The working document matches v1."),
        "{text}"
    );
    // Show undecided jumps to exactly those findings.
    let buttons = wf.page_buttons();
    assert_eq!(buttons[2], "[u] Show undecided");
    wf.key(key(KeyCode::Char('u')));
    assert_eq!(wf.page, Page::Main);
    assert_eq!(
        wf.visible()
            .iter()
            .map(|f| f.id.clone())
            .collect::<Vec<_>>(),
        ids.clone(),
        "undecided findings on v1, minor ones included"
    );
    wf.key(key(KeyCode::Char('A')));
    // Rejecting or deferring clears them; accepting moves them to the accepted rule.
    engine(&mut wf).decide(&ids[0], Decision::Rejected).unwrap();
    engine(&mut wf).decide(&ids[1], Decision::Accepted).unwrap();
    assert!(
        engine(&mut wf)
            .approve()
            .unwrap_err()
            .contains("accepted risks")
    );
    engine(&mut wf).accept_risks().unwrap();
    assert_eq!(engine(&mut wf).approve().unwrap(), 1);
    assert_eq!(workflow(&wf).approvals[0].accepted_risks, [ids[1].clone()]);
    // Undecided majors from an older revision do not block a newer one.
    fx.write("docs/a.md", "# Doc v2\n");
    engine(&mut wf).start_review().unwrap();
    review_all(
        &mut wf,
        [done(&review(&[])), done(&review(&[])), done(&review(&[]))],
    );
    engine(&mut wf)
        .decide(&ids[0], Decision::Undecided)
        .unwrap();
    assert!(
        engine(&mut wf)
            .approval_check()
            .unwrap()
            .undecided
            .is_empty()
    );
    assert_eq!(engine(&mut wf).approve().unwrap(), 2);
}

fn screen(wf: &mut DesignWorkflow, width: u16, height: u16) -> String {
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
    let theme = crate::presentation::theme::Theme::default();
    terminal.draw(|f| wf.draw(f, f.area(), &theme)).unwrap();
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}
fn click(wf: &mut DesignWorkflow, wanted: super::ui::Hit) {
    let rect = wf
        .hits
        .borrow()
        .iter()
        .rev()
        .find(|(_, hit)| *hit == wanted)
        .map(|(rect, _)| *rect)
        .unwrap_or_else(|| panic!("{wanted:?} not on screen"));
    wf.click(rect.x + rect.width / 2, rect.y);
}

#[test]
fn mouse_drives_the_brief_and_findings_and_explains_the_missing_document() {
    use super::ui::Hit;
    let fx = Fixture::new();
    let mut wf = fx.open();
    screen(&mut wf, 120, 32);
    click(&mut wf, Hit::Start(0)); // New brief
    assert_eq!(wf.page, Page::Brief);
    screen(&mut wf, 120, 32);
    click(&mut wf, Hit::Field(0));
    assert!(wf.text_entry() && wf.form.focus == 0);
    chars(&mut wf, "Token renewal");
    let text = screen(&mut wf, 120, 32);
    assert!(
        text.contains("Save creates docs/design/token-renewal.md as a skeleton"),
        "{text}"
    );
    assert!(text.contains("Context files (optional, one per line)"));
    assert!(text.contains("Project files the author reads"));
    // Clicking another field ends the edit and starts editing there.
    click(&mut wf, Hit::Field(1));
    assert_eq!(wf.form.focus, 1);
    assert_eq!(wf.form.fields[0].text, "Token renewal");
    screen(&mut wf, 120, 32);
    click(&mut wf, Hit::FormButton(0)); // Save brief
    assert_eq!(wf.page, Page::Main, "{:?}", wf.form.error);
    assert!(starts(&mut wf).is_empty(), "saving a brief starts no job");
    let text = screen(&mut wf, 120, 32);
    assert!(
        text.contains("skeleton at docs/design/token-renewal.md"),
        "{text}"
    );
    assert!(!text.contains("DOCUMENT:"), "{text}");
    let skeleton = fx.read("docs/design/token-renewal.md");
    assert!(skeleton.starts_with("# Token renewal") && skeleton.contains("## Verification"));
    click(&mut wf, Hit::Bar(1)); // [R]eview
    screen(&mut wf, 120, 32);
    click(&mut wf, Hit::PageButton(0)); // Start review
    assert!(
        wf.notice.contains("still the empty skeleton"),
        "{}",
        wf.notice
    );
    assert!(
        starts(&mut wf).is_empty(),
        "no paid review of an empty skeleton"
    );

    let fx = Fixture::new();
    let mut wf = reviewed(
        &fx,
        [
            done(&review(&[("major", "One"), ("minor", "Two")])),
            done(&review(&[])),
            done(&review(&[])),
        ],
    );
    let second = workflow(&wf).findings[1].id.clone();
    screen(&mut wf, 120, 32);
    click(&mut wf, Hit::Finding(second.clone()));
    assert_eq!(wf.current().unwrap().id, second);
    screen(&mut wf, 120, 32);
    click(&mut wf, Hit::Decision(0)); // Accept
    assert_eq!(workflow(&wf).findings[1].decision, Decision::Accepted);
    screen(&mut wf, 120, 32);
    click(&mut wf, Hit::Resolution(2)); // Resolved
    assert_eq!(workflow(&wf).findings[1].resolution, Resolution::Resolved);
    screen(&mut wf, 120, 32);
    click(&mut wf, Hit::Comment);
    assert!(wf.text_entry());
    chars(&mut wf, "ok");
    screen(&mut wf, 120, 32);
    let first = workflow(&wf).findings[0].id.clone();
    click(&mut wf, Hit::Finding(first));
    assert!(!wf.text_entry(), "a click elsewhere finishes editing");
    assert_eq!(
        workflow(&wf).findings[1].comment,
        "ok",
        "draft saved on the way out"
    );
    // Narrow layout: a second click on the selected row opens the detail.
    let first = workflow(&wf).findings[0].id.clone();
    let _ = &first;
    screen(&mut wf, 80, 24);
    click(&mut wf, Hit::Finding(first.clone()));
    click(&mut wf, Hit::Finding(first));
    assert!(wf.detail_open);
}

#[test]
fn skeleton_is_created_on_save_kept_when_edited_and_replaced_only_when_untouched() {
    let fx = Fixture::new();
    // Untouched skeleton: the first draft replaces it.
    let mut wf = fx.open();
    engine(&mut wf)
        .create_brief("Cache layer", "docs/cache.md", "")
        .unwrap();
    assert!(engine(&mut wf).is_skeleton());
    assert!(
        engine(&mut wf)
            .create_brief("Cache layer", "docs/cache.md", "")
            .unwrap_err()
            .contains("already exists")
    );
    engine(&mut wf).start_author(None).unwrap();
    let draft = starts(&mut wf).pop().unwrap();
    assert!(
        !draft.prompt.contains("CURRENT DRAFT"),
        "the skeleton is not a draft"
    );
    run(&mut wf, &draft, done(DRAFT));
    assert!(fx.read("docs/cache.md").starts_with("# Auth"));
    assert_eq!(workflow(&wf).revisions.len(), 1);
    drop(wf);
    // Edited skeleton: kept as a revision and given to the author as the base.
    let fx = Fixture::new();
    let mut wf = fx.open();
    engine(&mut wf)
        .create_brief("Queue", "docs/queue.md", "")
        .unwrap();
    let edited = fx.read("docs/queue.md").replace(
        "## Constraints\n\n_TODO_",
        "## Constraints\n\nMust run on one VM.",
    );
    fx.write("docs/queue.md", &edited);
    engine(&mut wf).refresh_live();
    assert!(!engine(&mut wf).is_skeleton());
    engine(&mut wf).start_author(None).unwrap();
    let draft = starts(&mut wf).pop().unwrap();
    assert!(draft.prompt.contains("CURRENT DRAFT") && draft.prompt.contains("Must run on one VM."));
    assert_eq!(
        workflow(&wf).revisions[0].source,
        RevisionSource::WorkingCopy
    );
    run(&mut wf, &draft, done(DRAFT));
    assert_eq!(workflow(&wf).revisions.len(), 2);
    assert_eq!(
        engine(&mut wf).revision_text(1).unwrap(),
        edited,
        "your edits stay readable"
    );
    assert!(fx.read("docs/queue.md").starts_with("# Auth"));
    // An edited skeleton can be reviewed without the author.
    let fx = Fixture::new();
    let mut wf = fx.open();
    engine(&mut wf)
        .create_brief("Search", "docs/search.md", "")
        .unwrap();
    fx.write("docs/search.md", "# Search\n\nWritten by hand.\n");
    engine(&mut wf).start_review().unwrap();
    assert_eq!(starts(&mut wf).len(), 1);
}

#[test]
fn brief_page_shows_the_saved_brief_context_and_answers_read_only() {
    use super::ui::Hit;
    let fx = Fixture::new();
    fx.write("src/lib.rs", "fn a() {}\n");
    let mut wf = fx.open();
    engine(&mut wf)
        .create_brief(
            "Cache layer\nKeep reads under 5 ms.",
            "docs/cache.md",
            "src/lib.rs",
        )
        .unwrap();
    engine(&mut wf).start_author(None).unwrap();
    let job = starts(&mut wf).pop().unwrap();
    run(
        &mut wf,
        &job,
        done(r#"{"kind":"questions","questions":["Which store?","Eviction?"],"markdown":""}"#),
    );
    engine(&mut wf).set_answer(0, "Redis").unwrap();
    wf.key(key(KeyCode::Enter)); // Continue saved workflow
    assert_eq!(wf.page, Page::Main);
    wf.key(key(KeyCode::Char('b')));
    assert_eq!(wf.page, Page::BriefView);
    let text = screen(&mut wf, 120, 32);
    for expected in [
        "ORIGINAL BRIEF",
        "Keep reads under 5 ms.",
        "Document: docs/cache.md",
        "Context files: src/lib.rs",
        "Round 1 — not sent yet",
        "Q1: Which store?",
        "   Redis",
        "Q2: Eviction?",
        "(no answer)",
    ] {
        assert!(text.contains(expected), "{expected} missing:\n{text}");
    }
    // Read-only: typing does not change the brief; Esc returns to the list.
    chars(&mut wf, "xyz");
    assert_eq!(workflow(&wf).brief, "Cache layer\nKeep reads under 5 ms.");
    wf.key(key(KeyCode::Esc));
    assert_eq!(wf.page, Page::Main);
    // Also reachable from the Document page, and closed with a click on Back.
    run_draft(&mut wf);
    wf.key(key(KeyCode::Char('2')));
    assert_eq!(wf.page, Page::Document);
    screen(&mut wf, 120, 32);
    click(&mut wf, Hit::Tab(2));
    assert_eq!(wf.page, Page::BriefView);
    wf.key(key(KeyCode::Char('[')));
    assert_eq!(
        wf.page,
        Page::Document,
        "[ cycles back like the inspector tabs"
    );
    wf.key(key(KeyCode::Esc));
    assert_eq!(wf.page, Page::Main);
    // An imported document says so instead of showing an empty brief.
    let fx = Fixture::new();
    fx.write("docs/a.md", "# A\n");
    let mut wf = fx.open();
    engine(&mut wf).import("docs/a.md", "").unwrap();
    wf.key(key(KeyCode::Enter));
    wf.key(key(KeyCode::Char('b')));
    assert!(screen(&mut wf, 120, 32).contains("Imported existing document docs/a.md"));
}

fn run_draft(wf: &mut DesignWorkflow) {
    let e = engine(wf);
    let answers = e
        .wf()
        .unwrap()
        .pending_questions()
        .map(|x| x.answers.len())
        .unwrap_or(0);
    for index in 0..answers {
        e.set_answer(index, "ok").unwrap();
    }
    if answers > 0 {
        e.continue_answers().unwrap();
    } else {
        e.start_author(None).unwrap();
    }
    let job = starts(wf).pop().unwrap();
    run(wf, &job, done(DRAFT));
}

#[test]
fn a_running_review_blocks_a_second_review_retry_and_author_job() {
    let fx = Fixture::new();
    fx.write("docs/a.md", "# Doc\n");
    let mut wf = fx.open();
    engine(&mut wf).import("docs/a.md", "").unwrap();
    engine(&mut wf).start_review().unwrap();
    let running = starts(&mut wf).pop().unwrap();
    assert!(
        engine(&mut wf)
            .start_review()
            .unwrap_err()
            .contains("Another job is active")
    );
    let attempt = workflow(&wf).attempts[0].id.clone();
    assert!(engine(&mut wf).retry(&attempt).is_err());
    assert!(engine(&mut wf).submit_feedback("x").is_err());
    // Also between checks: the next check is queued and running immediately.
    run(&mut wf, &running, done(&review(&[])));
    assert_eq!(starts(&mut wf).len(), 1);
    assert!(engine(&mut wf).start_review().is_err());
    // The confirmation page offers Jobs instead of Start and starts nothing.
    wf.key(key(KeyCode::Enter)); // Continue
    wf.key(key(KeyCode::Char('R')));
    assert_eq!(wf.page_buttons(), ["[Enter] Open Jobs", "[Esc] Cancel"]);
    let text = screen(&mut wf, 120, 32);
    assert!(
        text.contains("A new review starts only after the running job finishes"),
        "{text}"
    );
    wf.key(key(KeyCode::Enter));
    assert_eq!(wf.page, Page::Jobs);
    assert!(starts(&mut wf).is_empty());
    assert_eq!(workflow(&wf).attempts.len(), 1);
    // The bar names whose controls are whose; the detail starts with the agent's limits.
    let text = screen(&mut wf, 200, 48);
    assert!(text.contains("Selected job:"), "{text}");
    assert!(text.contains("Workflow:"), "{text}");
    assert!(text.contains("Limits ·"), "{text}");
    // [i] shows the exact prompt the selected job sent, and toggles back.
    wf.key(key(KeyCode::Char('i')));
    let text = screen(&mut wf, 160, 48);
    assert!(text.contains("Input sent to the model"), "{text}");
    assert!(text.contains("Prompt (stdin, exact)"), "{text}");
    assert!(!text.contains("Cannot read"), "{text}");
    wf.key(key(KeyCode::Char('i')));
    assert!(!screen(&mut wf, 160, 48).contains("Input sent to the model"));
}

#[test]
fn reviewer_tool_use_voids_the_check_and_author_tool_use_is_recorded() {
    let fx = Fixture::new();
    fx.write("docs/a.md", "# Doc\n");
    let mut wf = fx.open();
    engine(&mut wf).import("docs/a.md", "").unwrap();
    engine(&mut wf).start_review().unwrap();
    let first = starts(&mut wf).pop().unwrap();
    run(
        &mut wf,
        &first,
        JobOutcome::Completed {
            message: review(&[("major", "Looks fine")]),
            thread: None,
            tools: vec!["command_execution: cat ~/.codex/sessions/x.jsonl".into()],
        },
    );
    let check = workflow(&wf).attempts[0].checks[0].clone();
    assert_eq!(check.state, JobState::Failed);
    assert!(check.error.unwrap().contains("Context not clean"));
    assert_eq!(
        check.tools,
        ["command_execution: cat ~/.codex/sessions/x.jsonl"]
    );
    assert!(
        workflow(&wf).findings.is_empty(),
        "the result is not counted"
    );
    let text = {
        wf.key(key(KeyCode::Enter));
        wf.key(key(KeyCode::Char('4')));
        // Jobs lists newest attempt first; the failed check is the first row.
        screen(&mut wf, 120, 40)
    };
    assert!(text.contains("Context not clean"), "{text}");
    // The author (elephant) may read the project: recorded, not voided.
    let fx = Fixture::new();
    let mut wf = fx.open();
    engine(&mut wf).create_brief("B", "docs/b.md", "").unwrap();
    engine(&mut wf).start_author(None).unwrap();
    let job = starts(&mut wf).pop().unwrap();
    assert!(
        job.isolated_home.is_none(),
        "the author keeps the user's Codex home"
    );
    run(
        &mut wf,
        &job,
        JobOutcome::Completed {
            message: DRAFT.into(),
            thread: None,
            tools: vec!["command_execution: rg TODO".into()],
        },
    );
    let author = workflow(&wf).author_jobs[0].clone();
    assert_eq!(author.state, JobState::Succeeded);
    assert_eq!(author.tools, ["command_execution: rg TODO"]);
}

fn ch(c: char) -> KeyEvent {
    key(KeyCode::Char(c))
}

#[test]
fn triage_decides_from_the_list_and_moves_to_the_next_undecided() {
    let fx = Fixture::new();
    let mut wf = reviewed(
        &fx,
        [
            done(&review(&[("major", "One"), ("minor", "Two")])),
            done(&review(&[("note", "Three")])),
            done(&review(&[])),
        ],
    );
    wf.set_size(120, 32);
    let ids: Vec<String> = workflow(&wf)
        .findings
        .iter()
        .map(|f| f.id.clone())
        .collect();
    let decision = |wf: &DesignWorkflow, i: usize| workflow(wf).findings[i].decision;
    // One key per decision; the cursor follows the next undecided finding.
    wf.key(ch('a'));
    assert_eq!(decision(&wf, 0), Decision::Accepted);
    assert_eq!(wf.current().unwrap().id, ids[1]);
    wf.key(ch('d'));
    assert_eq!(decision(&wf, 1), Decision::Deferred);
    assert_eq!(wf.current().unwrap().id, ids[2]);
    // u undoes and stays; a later decision on a decided finding does not move.
    wf.key(ch('k'));
    wf.key(ch('u'));
    assert_eq!(decision(&wf, 1), Decision::Undecided);
    assert_eq!(wf.current().unwrap().id, ids[1]);
    wf.key(ch('k'));
    wf.key(ch('d'));
    assert_eq!(decision(&wf, 0), Decision::Deferred);
    assert_eq!(
        wf.current().unwrap().id,
        ids[0],
        "re-deciding keeps the cursor"
    );
    // e cycles the resolution only of accepted findings.
    wf.key(ch('e'));
    assert!(
        wf.notice_error && wf.notice.contains("[a]ccept it first"),
        "{}",
        wf.notice
    );
    wf.key(ch('a'));
    wf.key(ch('e'));
    assert_eq!(
        workflow(&wf).findings[0].resolution,
        Resolution::NeedsVerification
    );
    // Under the Undecided filter a rejected finding disappears from the list,
    // yet its reason is typed into that finding, not the next one.
    wf.filter = super::ui::Filter::Undecided;
    wf.selected = Some(ids[1].clone());
    wf.key(ch('r'));
    assert!(wf.text_entry());
    assert_eq!(wf.current().unwrap().id, ids[1]);
    chars(&mut wf, "not in scope q j");
    wf.key(key(KeyCode::Esc));
    assert_eq!(workflow(&wf).findings[1].reason, "not in scope q j");
    assert_eq!(decision(&wf, 1), Decision::Rejected);
    assert_eq!(
        wf.current().unwrap().id,
        ids[2],
        "moved on after the reason"
    );
    assert!(starts(&mut wf).is_empty(), "triage never starts a job");
}

#[test]
fn digits_only_switch_views_and_paid_steps_ask_first() {
    let fx = Fixture::new();
    let mut wf = fx.open();
    engine(&mut wf)
        .create_brief("Cache", "docs/cache.md", "")
        .unwrap();
    wf.key(key(KeyCode::Enter)); // Continue saved workflow
    assert_eq!(wf.page, Page::Main);
    for c in ['1', '2', '3', '4', ']', '[', '1'] {
        wf.key(ch(c));
        assert!(starts(&mut wf).is_empty(), "{c} started a job");
    }
    // No revision yet: Document explains instead of opening empty.
    wf.key(ch('2'));
    assert_eq!(wf.page, Page::Main);
    assert!(wf.notice.contains("[W]rite draft"), "{}", wf.notice);
    wf.key(ch('3'));
    assert_eq!(wf.page, Page::BriefView);
    // [W]rite draft asks on the bottom line; n cancels, y starts exactly one job.
    wf.key(ch('W'));
    assert!(wf.confirm.is_some());
    let text = screen(&mut wf, 120, 32);
    assert!(
        text.contains("Start a draft job for docs/cache.md?"),
        "{text}"
    );
    assert!(
        text.contains("[y] Yes") && text.contains("[n] No"),
        "{text}"
    );
    wf.key(ch('2'));
    assert!(wf.confirm.is_some(), "other keys do not dismiss or confirm");
    wf.key(ch('n'));
    assert!(wf.confirm.is_none() && starts(&mut wf).is_empty());
    wf.key(ch('W'));
    wf.key(ch('y'));
    assert_eq!(starts(&mut wf).len(), 1);
    assert_eq!(
        wf.page,
        Page::BriefView,
        "confirming does not move the view"
    );
    // Jobs: stop asks first and only for a running job.
    wf.key(ch('4'));
    assert_eq!(wf.page, Page::Jobs);
    wf.key(ch('s'));
    assert!(wf.confirm.is_some());
    wf.key(key(KeyCode::Esc));
    let cancels = |wf: &mut DesignWorkflow| {
        wf.take_effects()
            .iter()
            .filter(|e| matches!(e, Effect::Cancel(_)))
            .count()
    };
    assert_eq!(cancels(&mut wf), 0, "Esc kept the job");
    assert!(workflow(&wf).active_author().is_some());
    wf.key(ch('s'));
    wf.key(key(KeyCode::Enter));
    assert_eq!(cancels(&mut wf), 1, "Enter confirmed the stop");
    // ? asks for help, q closes, from any view.
    assert_eq!(wf.key(ch('?')), Outcome::Help);
    assert_eq!(wf.key(ch('q')), Outcome::Close);
}

#[test]
fn an_unsaved_brief_survives_esc_and_cancel_discards_it() {
    let fx = Fixture::new();
    let mut wf = fx.open();
    wf.key(key(KeyCode::Enter)); // New brief
    assert_eq!(wf.page, Page::Brief);
    wf.key(key(KeyCode::Enter));
    chars(&mut wf, "Half-typed brief");
    wf.key(key(KeyCode::Esc)); // finish editing
    wf.key(key(KeyCode::Esc)); // back to Start
    assert_eq!(wf.page, Page::Start);
    wf.key(key(KeyCode::Enter));
    assert_eq!(
        wf.form.fields[0].text, "Half-typed brief",
        "kept across Esc"
    );
    // Ctrl+s runs the primary button (Save brief), which starts no job.
    wf.key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    assert_eq!(wf.page, Page::Main, "{:?}", wf.form.error);
    assert_eq!(workflow(&wf).brief, "Half-typed brief");
    assert!(starts(&mut wf).is_empty());
    // Cancel discards.
    let fx = Fixture::new();
    let mut wf = fx.open();
    wf.key(key(KeyCode::Enter));
    wf.key(key(KeyCode::Enter));
    chars(&mut wf, "Throwaway");
    wf.key(key(KeyCode::Esc));
    wf.form.focus = 5; // [Cancel]
    wf.key(key(KeyCode::Enter));
    wf.key(key(KeyCode::Enter));
    assert!(wf.form.fields[0].text.is_empty());
}

#[test]
fn implement_hands_the_approved_plan_over_and_records_it() {
    let fx = Fixture::new();
    let mut wf = reviewed(
        &fx,
        [done(&review(&[])), done(&review(&[])), done(&review(&[]))],
    );
    // Before approval: blocked, with the reason, and nothing is emitted.
    wf.key(ch('I'));
    assert_eq!(wf.page, Page::Implement);
    let text = screen(&mut wf, 120, 32);
    assert!(text.contains("Approve a revision first"), "{text}");
    assert!(text.contains("(blocked)"), "{text}");
    wf.key(key(KeyCode::Enter));
    assert!(wf.notice_error);
    assert!(
        !wf.take_effects()
            .iter()
            .any(|e| matches!(e, Effect::Implement(_)))
    );
    wf.key(key(KeyCode::Esc));
    // Approve, then the status line names the next step.
    wf.key(ch('A'));
    wf.key(key(KeyCode::Enter));
    assert_eq!(workflow(&wf).approvals.len(), 1);
    assert!(wf.status().contains("[I]mplement"), "{}", wf.status());
    assert!(wf.notice.contains("[I]mplement"), "{}", wf.notice);
    // Implement shows the exact prompt and where it goes.
    wf.assistant = true;
    wf.key(ch('I'));
    let text = screen(&mut wf, 120, 40);
    for expected in [
        "PLAN v1 of docs/a.md",
        "Pasted into the running assistant session and NOT sent",
        "Implement the approved design document `docs/a.md`",
        "Do not edit `docs/a.md`",
        "[Enter] Paste into the assistant",
    ] {
        assert!(text.contains(expected), "{expected} missing:\n{text}");
    }
    wf.key(key(KeyCode::Enter));
    let prompt = wf
        .take_effects()
        .into_iter()
        .find_map(|e| match e {
            Effect::Implement(text) => Some(text),
            _ => None,
        })
        .expect("handoff emitted");
    assert!(prompt.contains("approved revision v1") && prompt.contains("SHA-256"));
    let handoff = workflow(&wf).handoffs[0].clone();
    assert_eq!(handoff.revision, 1);
    assert_eq!(handoff.target, "assistant session");
    assert_eq!(fs::read_to_string(&handoff.prompt).unwrap(), prompt);
    assert!(wf.status().starts_with("HANDED OFF: v1"), "{}", wf.status());
    // Persisted with the workflow.
    drop(wf);
    let mut wf = fx.open();
    assert_eq!(workflow(&wf).handoffs.len(), 1);
    // A changed document blocks a new handoff until it is approved again.
    fx.write("docs/a.md", "# Doc\nedited\n");
    engine(&mut wf).refresh_live();
    assert!(
        engine(&mut wf)
            .implementation_prompt()
            .unwrap_err()
            .contains("changed after v1 was approved")
    );
    // Without an assistant the same step copies to the clipboard.
    fx.write("docs/a.md", "# Doc\n");
    engine(&mut wf).refresh_live();
    wf.key(key(KeyCode::Enter)); // Continue
    wf.assistant = false;
    wf.key(ch('I'));
    assert!(wf.page_buttons()[0].contains("Copy to clipboard"));
    wf.key(key(KeyCode::Enter));
    assert_eq!(workflow(&wf).handoffs[1].target, "clipboard");
    assert!(wf.notice.contains("clipboard"), "{}", wf.notice);
}

#[test]
fn a_finished_author_job_opens_as_a_chat_and_a_reviewer_does_not() {
    let fx = Fixture::new();
    fx.write("docs/a.md", "# Doc\n");
    let mut wf = fx.open();
    engine(&mut wf).import("docs/a.md", "").unwrap();
    engine(&mut wf).start_review().unwrap();
    for _ in 0..3 {
        let check = starts(&mut wf).remove(0);
        run(&mut wf, &check, done(&review(&[])));
    }
    engine(&mut wf).submit_feedback("Shorten it.").unwrap();
    let author = starts(&mut wf).remove(0);
    std::fs::write(
        author.schema.with_file_name("events.jsonl"),
        "{\"type\":\"thread.started\",\"thread_id\":\"thread-7\"}\n",
    )
    .unwrap();
    run(&mut wf, &author, JobOutcome::Cancelled);
    wf.key(key(KeyCode::Enter)); // Continue
    wf.key(ch('4'));
    assert_eq!(wf.page, Page::Jobs);
    let rows = wf.job_rows();
    wf.jobs_cursor = rows
        .iter()
        .position(|r| matches!(r, super::ui::JobRow::Check { .. }))
        .unwrap();
    wf.key(ch('o'));
    assert!(wf.notice.contains("keep no conversation"), "{}", wf.notice);
    wf.jobs_cursor = rows
        .iter()
        .position(|r| matches!(r, super::ui::JobRow::Author(_)))
        .unwrap();
    wf.key(ch('o'));
    let chat = wf
        .take_effects()
        .into_iter()
        .find_map(|e| match e {
            Effect::Chat { cwd, resume, .. } => Some((cwd, resume)),
            _ => None,
        })
        .expect("a chat effect");
    assert_eq!(chat.1, "thread-7");
    assert_eq!(chat.0, std::fs::canonicalize(&fx.project.0).unwrap());
}

#[test]
fn team_page_sets_the_coordinator_and_goldfish_jobs_from_templates() {
    use crate::contracts::provider::Provider;
    let claude = Provider::parse("claude").unwrap();
    let fx = Fixture::new();
    fx.write("docs/a.md", "# Doc\n");
    fx.write(
        ".fleetui/roles.json",
        r#"{"templates":{"luna":{"provider":"codex","model":"luna","effort":"high"},
                         "opus":{"provider":"claude","model":"opus"}},
            "jobs":[{"name":"Edge cases","template":"opus","instructions":"Find edge cases."}],
            "reviewers":[{"name":"Architecture","template":"luna"}]}"#,
    );
    let mut wf = fx.open();
    engine(&mut wf).import("docs/a.md", "").unwrap();
    assert!(workflow(&wf).team.is_none());
    wf.key(key(KeyCode::Enter)); // Continue
    wf.key(ch('6'));
    assert_eq!(wf.page, Page::Team);
    let text = screen(&mut wf, 140, 32);
    assert!(text.contains("[ ] Edge cases"), "{text}");
    // Coordinator: defaults → luna → opus.
    wf.key(ch('l'));
    wf.key(ch('l'));
    let team = workflow(&wf).team.clone().unwrap();
    assert_eq!(team.author.template.as_deref(), Some("opus"));
    assert_eq!(team.planner, team.author);
    // The last job row is Edge cases; Space switches it on with its own template.
    wf.key(ch('G'));
    wf.key(ch(' '));
    assert!(screen(&mut wf, 140, 32).contains("[x] Edge cases"));

    engine(&mut wf).start_review().unwrap();
    let first = starts(&mut wf).remove(0);
    assert_eq!(first.model.as_deref(), Some("luna"));
    assert_eq!(first.effort.as_deref(), Some("high"));
    run(&mut wf, &first, done(&review(&[])));
    let second = starts(&mut wf).remove(0);
    assert_eq!(second.provider, claude);
    assert_eq!(second.model.as_deref(), Some("opus"));
    assert!(second.prompt.contains("Find edge cases."));
    run(&mut wf, &second, done(&review(&[])));
    // The team survives a restart, and the author runs as the coordinator.
    drop(wf);
    let mut wf = fx.open();
    engine(&mut wf).submit_feedback("Shorten it.").unwrap();
    let author = starts(&mut wf).remove(0);
    assert_eq!(author.provider, claude);
    assert_eq!(author.model.as_deref(), Some("opus"));
}

#[test]
fn role_templates_choose_client_model_and_reviewers() {
    use crate::contracts::provider::Provider;
    let claude = Provider::parse("claude").unwrap();
    let fx = Fixture::new();
    fx.write("docs/a.md", "# Doc\n");
    let template = |docs_model: &str| {
        format!(
            r#"{{"author":{{"provider":"claude","model":"opus"}},
                "reviewers":[{{"name":"Architecture","model":"big","effort":"high"}},
                             {{"name":"Docs","provider":"claude","model":"{docs_model}","instructions":"Check the wording."}}]}}"#
        )
    };
    fx.write(".fleetui/roles.json", &template("typo"));
    let mut wf = fx.open();
    engine(&mut wf).import("docs/a.md", "").unwrap();
    engine(&mut wf).start_review().unwrap();
    let first = starts(&mut wf).remove(0);
    assert_eq!(first.provider, Provider::default());
    assert_eq!(first.program, std::path::PathBuf::from("fake-codex"));
    assert_eq!(first.model.as_deref(), Some("big"));
    assert_eq!(first.effort.as_deref(), Some("high"));
    run(&mut wf, &first, done(&review(&[])));
    let second = starts(&mut wf).remove(0);
    assert_eq!(second.provider, claude);
    assert_eq!(second.program, std::path::PathBuf::from("claude"));
    assert_eq!(second.role, JobRole::Reviewer);
    assert!(second.prompt.contains("Docs: Check the wording."));
    run(&mut wf, &second, JobOutcome::Failed("unknown model".into()));
    assert!(wf.status().starts_with("PARTIAL: 1/2"), "{}", wf.status());

    // The stored record survives a restart; a retry uses the corrected template.
    drop(wf);
    fx.write(".fleetui/roles.json", &template("haiku"));
    let mut wf = fx.open();
    let attempt = workflow(&wf).attempts[0].clone();
    assert_eq!(attempt.provider, "codex, claude");
    assert_eq!(
        attempt.checks[1].perspective,
        Perspective::Custom("Docs".into())
    );
    engine(&mut wf).retry(&attempt.id).unwrap();
    let retried = starts(&mut wf).remove(0);
    assert_eq!(retried.model.as_deref(), Some("haiku"));
    run(&mut wf, &retried, done(&review(&[("minor", "Wording")])));
    // An undecided finding makes deciding the next action, with a gauge.
    assert_eq!(wf.status(), "DECIDE  [░░░░░░░░░░] 0/1 decided");
    let id = workflow(&wf).findings[0].id.clone();
    engine(&mut wf).decide(&id, Decision::Deferred).unwrap();
    assert_eq!(
        wf.status(),
        "REVIEW COMPLETE: 1/1 — [⇧W]rite revision or [⇧A]pprove"
    );

    // The author has its own template, and an invalid file starts nothing.
    let feedback = engine(&mut wf).submit_feedback("Shorten it.");
    feedback.unwrap();
    let author = starts(&mut wf).remove(0);
    assert_eq!(author.provider, claude);
    assert_eq!(author.model.as_deref(), Some("opus"));
    run(&mut wf, &author, JobOutcome::Cancelled);
    fx.write(".fleetui/roles.json", "{\"reviewers\":[]}");
    let error = engine(&mut wf).start_review().unwrap_err();
    assert!(error.contains(".fleetui/roles.json"), "{error}");
    assert!(starts(&mut wf).is_empty());
}

const SPLIT: &str = r#"{"tasks":[
    {"title":"Store","instructions":"Add it.","files":["a"],"depends_on":[],"verify":["test -f a"]},
    {"title":"Use store","instructions":"Use it.","files":["b"],"depends_on":[1],"verify":["test -f b"]},
    {"title":"Docs","instructions":"Write.","files":["c"],"depends_on":[],"verify":["test -f c"]}]}"#;

fn approved(fx: &Fixture) -> DesignWorkflow {
    fx.write("docs/a.md", "# Doc\n");
    let git = std::process::Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&fx.project.0)
        .status();
    assert!(git.unwrap().success());
    let mut wf = fx.open();
    engine(&mut wf).import("docs/a.md", "").unwrap();
    wf.key(key(KeyCode::Enter));
    engine(&mut wf).approve().unwrap();
    wf
}
fn task_starts(wf: &mut DesignWorkflow) -> Vec<crate::contracts::workflow::TaskRequest> {
    wf.take_effects()
        .into_iter()
        .filter_map(|e| match e {
            Effect::StartTask(request) => Some(request),
            _ => None,
        })
        .collect()
}
fn press(wf: &mut DesignWorkflow, keys: &str) {
    for c in keys.chars() {
        wf.key(key(KeyCode::Char(c)));
    }
}

#[test]
fn tasks_follow_their_dependencies_and_survive_a_restart() {
    use crate::contracts::workflow::{TaskOutcome, TaskStep};
    let _serial = crate::contracts::process_test_lock();
    let fx = Fixture::new();
    let mut wf = approved(&fx);
    press(&mut wf, "5x");
    assert!(wf.notice.contains("no tasks yet"), "{}", wf.notice);
    press(&mut wf, "p");
    assert!(starts(&mut wf).is_empty(), "planning asks first");
    press(&mut wf, "y");
    let planner = starts(&mut wf).remove(0);
    assert_eq!(planner.role, JobRole::Author);
    assert!(planner.prompt.contains("# Doc"));
    run(&mut wf, &planner, done(SPLIT));
    assert_eq!(wf.tasks().len(), 3);
    let text = screen(&mut wf, 100, 30);
    assert!(text.contains("$ test -f a"), "{text}");
    assert!(text.contains("2 Use store (after 1)"), "{text}");

    // A dependent task waits; independent ones run at the same time.
    press(&mut wf, "jx");
    assert!(wf.confirm.is_none() && wf.notice.contains("Merge task(s) 1 first"));
    press(&mut wf, "kx");
    assert!(task_starts(&mut wf).is_empty(), "running asks first");
    let text = screen(&mut wf, 60, 16);
    assert!(
        text.contains("Run task 1 and its checks unsandboxed?"),
        "{text}"
    );
    assert!(text.contains("$ test -f a"), "{text}");
    press(&mut wf, "yGxy");
    let running = task_starts(&mut wf);
    assert_eq!(running.len(), 2);
    let TaskStep::Run(first) = &running[0].step else {
        panic!("{:?}", running[0].step)
    };
    assert_eq!(first.job.role, JobRole::Implementer);
    assert_eq!(first.verify, ["test -f a"]);
    assert_eq!(first.document, "docs/a.md");
    assert!(first.job.prompt.contains("TASK 1: Store"));
    assert!(running[0].place.worktree.starts_with(&fx.state.0));
    assert_ne!(running[0].place.branch, running[1].place.branch);
    assert_eq!(running[0].place.target, "main");
    let finish = |wf: &mut DesignWorkflow, id: &str, outcome: TaskOutcome| {
        wf.on_event(JobEvent::TaskFinished {
            id: id.into(),
            outcome,
        });
    };
    wf.on_event(JobEvent::Progress {
        id: running[0].id.clone(),
        text: "verifying 1/1".into(),
    });
    assert!(screen(&mut wf, 100, 30).contains("verifying 1/1"));
    let verified = |commit: &str| TaskOutcome::Verified {
        commit: commit.into(),
        summary: Some("done".into()),
    };
    finish(&mut wf, &running[0].id, verified("abc"));
    // A late event of the same run changes nothing.
    finish(&mut wf, &running[0].id, TaskOutcome::Discarded);
    assert_eq!(wf.tasks()[0].state, TaskState::Verified);

    // Factory ends while task 3 runs and task 1 is being merged.
    press(&mut wf, "gmy");
    let merge = task_starts(&mut wf).remove(0);
    assert!(matches!(&merge.step, TaskStep::Integrate { commit, .. } if commit == "abc"));
    drop(wf);
    let mut wf = fx.open();
    wf.key(key(KeyCode::Enter));
    press(&mut wf, "5");
    assert_eq!(wf.tasks()[0].state, TaskState::Verified);
    assert_eq!(wf.tasks()[2].state, TaskState::Interrupted);

    // Planning again or a new workflow would orphan the worktrees.
    press(&mut wf, "p");
    assert!(wf.notice.contains("open task(s) 1, 3"), "{}", wf.notice);
    wf.show_start();
    wf.start_cursor = 1;
    wf.key(key(KeyCode::Enter));
    assert!(wf.notice.contains("new workflow"), "{}", wf.notice);
    wf.start_cursor = 0;
    wf.key(key(KeyCode::Enter));
    press(&mut wf, "5gmy");
    let merge = task_starts(&mut wf).remove(0);
    finish(&mut wf, &merge.id, TaskOutcome::Merged { note: None });
    press(&mut wf, "jxy");
    let second = task_starts(&mut wf).remove(0);
    finish(
        &mut wf,
        &second.id,
        TaskOutcome::Failed {
            error: "Verification still fails".into(),
            log: "$ test -f b\nboom".into(),
        },
    );
    assert!(screen(&mut wf, 100, 30).contains("boom"));
    press(&mut wf, "xy");
    let again = task_starts(&mut wf).remove(0);
    let TaskStep::Run(again_run) = &again.step else {
        panic!()
    };
    assert!(again_run.feedback.as_deref().unwrap().contains("boom"));
    press(&mut wf, "sy");
    assert!(
        wf.take_effects()
            .iter()
            .any(|e| matches!(e, Effect::Cancel(id) if id == &again.id))
    );
    finish(&mut wf, &again.id, TaskOutcome::Cancelled);
    // Plain d and r do nothing in Tasks; Shift+D asks with the task's title.
    press(&mut wf, "dr");
    assert!(wf.confirm.is_none() && task_starts(&mut wf).is_empty());
    press(&mut wf, "D");
    let text = screen(&mut wf, 130, 40);
    assert!(text.contains("Discard task 2 \"Use store\"?"), "{text}");
    press(&mut wf, "y");
    let discard = task_starts(&mut wf).remove(0);
    finish(&mut wf, &discard.id, TaskOutcome::Discarded);
    assert_eq!(wf.tasks()[1].state, TaskState::Planned);

    // A changed document is no longer the approved plan.
    fx.write("docs/a.md", "# Changed\n");
    press(&mut wf, "x");
    assert!(
        wf.notice.contains("not the current approval"),
        "{}",
        wf.notice
    );
}

#[test]
fn all_tabs_fit_the_smallest_window() {
    let fx = Fixture::new();
    fx.write("docs/a.md", "# Doc\n");
    let mut wf = fx.open();
    engine(&mut wf).import("docs/a.md", "").unwrap();
    wf.key(key(KeyCode::Enter));
    for (digit, label) in [('1', "▶[1] Findings"), ('5', "▶[5] Tasks")] {
        press(&mut wf, &digit.to_string());
        let text = screen(&mut wf, 60, 16);
        assert!(text.contains(label) && text.contains("[5] Tasks"), "{text}");
    }
    click(&mut wf, super::ui::Hit::Tab(4));
    assert_eq!(wf.page, Page::Tasks);
}

#[test]
fn ship_appends_review_notes_approves_and_plans_tasks() {
    let fx = Fixture::new();
    let git = std::process::Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&fx.project.0)
        .status();
    assert!(git.unwrap().success());
    let mut wf = reviewed(
        &fx,
        [
            done(&review(&[("major", "Missing expiry")])),
            done(&review(&[("major", "Undecided one")])),
            done(&review(&[])),
        ],
    );
    let (first, second) = {
        let f = &workflow(&wf).findings;
        (f[0].id.clone(), f[1].id.clone())
    };
    engine(&mut wf).decide(&first, Decision::Accepted).unwrap();
    // An undecided major finding refuses before the document changes.
    let error = engine(&mut wf).ship("").unwrap_err();
    assert!(error.contains(&second), "{error}");
    assert_eq!(fx.read("docs/a.md"), "# Doc\n");
    engine(&mut wf).decide(&second, Decision::Rejected).unwrap();

    wf.key(key(KeyCode::Char('W')));
    assert_eq!(wf.page, Page::Feedback);
    wf.form.focus = 2; // Ship to tasks
    wf.key(key(KeyCode::Enter));
    assert_eq!(wf.page, Page::Stack, "{:?}", wf.form.error);
    // The stack versions asked before implementation are kept with the workflow.
    wf.form.fields[0].text = "stack/compose.yml".into();
    wf.form.fields[1].text = "auth=main".into();
    wf.form.focus = 2; // Save
    wf.key(key(KeyCode::Enter));
    assert_eq!(wf.page, Page::Main, "{:?}", wf.form.error);
    assert_eq!(workflow(&wf).stack.versions, "auth=main");
    let doc = fx.read("docs/a.md");
    assert!(doc.starts_with("# Doc\n\n## Review notes (v1)\n"), "{doc}");
    assert!(doc.contains("Missing expiry") && !doc.contains("Undecided one"));
    let w = workflow(&wf);
    assert_eq!(w.revisions.len(), 2);
    assert_eq!(w.approvals.last().unwrap().revision, 2);
    assert_eq!(w.findings[0].resolution, Resolution::Resolved);
    let planner = starts(&mut wf).pop().unwrap();
    assert!(planner.prompt.contains("## Review notes (v1)"));
}

#[test]
fn fix_inbox_lists_fixes_and_opens_this_projects_fix_as_a_brief() {
    let fx = Fixture::new();
    let mut wf = fx.open();
    let pending = |id: &str, title: &str, project: &std::path::Path| fixes::Pending {
        id: id.into(),
        started: "2026-12-10T16:42:38.288Z".into(),
        fix: fixes::Fix {
            source: "sentui".into(),
            title: title.into(),
            body: "KeyError in app/view.py:42".into(),
            project: project.display().to_string(),
        },
    };
    wf.fixes = vec![
        pending("fix-1", "KeyError: x", &fx.project.0),
        pending(
            "fix-2",
            "Elsewhere",
            std::path::Path::new("/nonexistent/repo"),
        ),
    ];
    let text = screen(&mut wf, 120, 32);
    assert!(text.contains("Fix inbox (2)"), "{text}");
    assert!(
        text.contains("KeyError: x · sentui · 2026-12-10T16:42"),
        "{text}"
    );
    assert!(text.contains("Elsewhere · sentui · 2026-12-10T16:42 · for /nonexistent/repo"));
    // New brief, Existing document, then the fixes.
    wf.key(key(KeyCode::Char('G')));
    wf.key(key(KeyCode::Enter));
    assert_eq!(wf.page, Page::Start);
    assert!(wf.notice.contains("open Factory there"), "{}", wf.notice);
    wf.key(key(KeyCode::Char('k')));
    wf.key(key(KeyCode::Enter));
    assert_eq!(wf.page, Page::Brief);
    assert!(
        wf.form.fields[0]
            .text
            .starts_with("Fix: KeyError: x\n\nFrom sentui.\n\nKeyError in app/view.py:42")
    );
}

/// The bottom row of a screen, without trailing blanks.
fn bar(text: &str) -> String {
    text.lines().last().unwrap().trim_end().to_owned()
}

#[test]
fn findings_show_focus_glyphs_next_action_and_cut_titles_with_an_ellipsis() {
    let fx = Fixture::new();
    let long = "A very long finding title that cannot possibly fit into the findings list";
    let mut wf = reviewed(
        &fx,
        [
            done(&review(&[("major", long), ("blocker", "Two")])),
            done(&review(&[])),
            done(&review(&[])),
        ],
    );
    for (width, height) in [(130, 40), (80, 24)] {
        let text = screen(&mut wf, width, height);
        assert!(
            text.contains("◐ DECIDE  [░░░░░░░░░░] 0/2 decided"),
            "{text}"
        );
        assert!(!text.contains("ACTIVE") && !text.contains("REVIEW COMPLETE"));
        assert!(text.contains("▶[1] Findings"), "{text}");
        // Focus is the rounded border, not a word or color alone.
        assert!(text.contains('╭'), "{text}");
        assert!(
            text.contains("▲ major") && text.contains("◆ blocker"),
            "{text}"
        );
        assert!(text.contains("? open") && text.contains('…'), "{text}");
        assert!(bar(&text).contains("[⇧W]rite revision"), "{text}");
    }
    wf.key(key(KeyCode::Char('d')));
    let text = screen(&mut wf, 130, 40);
    assert!(text.contains("⧗ deferred"), "{text}");
    assert!(text.contains("[█████░░░░░] 1/2 decided"), "{text}");

    // A missing working document is expected until exported: muted, not ▲.
    fs::remove_file(fx.project.0.join("docs/a.md")).unwrap();
    engine(&mut wf).refresh_live();
    let text = screen(&mut wf, 130, 40);
    assert!(
        text.contains("○ document not written yet — [e] in Jobs"),
        "{text}"
    );
    assert!(!text.contains("▲ DOCUMENT"), "{text}");
    // Jobs: `w` no longer writes, [e]xport does.
    press(&mut wf, "4w");
    assert!(!fx.project.0.join("docs/a.md").exists());
    let text = screen(&mut wf, 130, 40);
    assert!(bar(&text).contains("[e]xport to file"), "{text}");
    assert!(!text.contains("[w]rite"), "{text}");
    press(&mut wf, "e");
    assert_eq!(fx.read("docs/a.md"), "# Doc\n");
}

#[test]
fn bars_end_on_whole_labels_and_team_has_no_leading_separator() {
    let fx = Fixture::new();
    fx.write("docs/a.md", "# Doc\n");
    let mut wf = fx.open();
    engine(&mut wf).import("docs/a.md", "").unwrap();
    wf.key(key(KeyCode::Enter));
    press(&mut wf, "5");
    let text = screen(&mut wf, 130, 40);
    let line = bar(&text);
    for label in ["e[x]ecute", "[⇧D]iscard", "[⇧I]mplement"] {
        assert!(line.contains(label), "{line}");
    }
    assert!(!text.contains("[r]un") && !text.contains("[d]iscard"));
    // No tasks: one hint line instead of an empty detail box.
    assert!(text.contains("Task detail shows here once"), "{text}");
    assert!(!text.contains("Task detail ─"), "{text}");
    // Narrower: labels that do not fit are left out whole, never cut.
    let line = bar(&screen(&mut wf, 90, 24));
    let mut labels = wf.page_buttons();
    labels.extend(wf.bar().into_iter().map(|(label, _)| label));
    assert!(labels.iter().any(|l| line.ends_with(l.as_str())), "{line}");
    press(&mut wf, "6");
    let line = bar(&screen(&mut wf, 130, 40));
    assert!(line.trim_start().starts_with("Workflow:"), "{line}");
}

#[test]
fn start_reloads_the_inbox_only_with_ctrl_r() {
    let fx = Fixture::new();
    let mut wf = fx.open();
    assert_eq!(wf.page, Page::Start);
    wf.key(key(KeyCode::Char('r')));
    assert!(wf.notice.is_empty(), "{}", wf.notice);
    wf.key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
    assert!(wf.notice.starts_with("Fix inbox:"), "{}", wf.notice);
    assert!(wf.hints().contains(&"[Ctrl+r] Reload inbox".to_owned()));
}

#[test]
fn help_starts_with_the_views_keys_and_names_all_six_views() {
    let fx = Fixture::new();
    let mut wf = reviewed(
        &fx,
        [done(&review(&[])), done(&review(&[])), done(&review(&[]))],
    );
    let help = wf.help();
    assert_eq!(help[0], "◆ KEYS IN THIS VIEW");
    assert!(
        help[1].contains("[j/k]") && help[1].contains("Move"),
        "{help:?}"
    );
    assert!(help.contains(&"◆ FINDINGS".to_owned()) && help.contains(&"◆ JOBS".to_owned()));
    assert!(
        help.iter().any(|l| l.contains("5 Tasks, 6 Team")),
        "{help:?}"
    );
    // The plain footer style spells Shift out.
    wf.plain = true;
    assert!(wf.bar()[0].0.starts_with("[Shift+W]"), "{:?}", wf.bar());
    assert!(
        wf.hints()
            .iter()
            .any(|h| h == "[Shift+W Shift+R Shift+A Shift+I] Steps")
    );
}
