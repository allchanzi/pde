//! Author and reviewer prompts, output schemas and output validation.
//!
//! The author keeps the brief, evidence and the persisted exchange. Each
//! reviewer receives only the frozen document, frozen evidence and its rubric.
use super::model::{Approval, Perspective, Severity, Task};
use serde_json::{Value, json};

pub const MAX_FINDINGS: usize = 40;
const MAX_FIELD: usize = 4000;
const MAX_QUESTIONS: usize = 12;

pub struct Source<'a> {
    pub path: &'a str,
    pub text: &'a str,
}

pub struct AuthorInput<'a> {
    pub project: &'a str,
    pub document: &'a str,
    pub brief: &'a str,
    pub evidence: Vec<Source<'a>>,
    /// (question, answer) pairs from every earlier author exchange.
    pub exchange: Vec<(&'a str, &'a str)>,
    pub draft: Option<&'a str>,
    pub feedback: Option<&'a str>,
}

pub fn author_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["kind", "questions", "markdown"],
        "properties": {
            "kind": {"type": "string", "enum": ["questions", "draft"]},
            "questions": {"type": "array", "items": {"type": "string"}},
            "markdown": {"type": "string"}
        }
    })
}

pub fn review_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["summary", "findings"],
        "properties": {
            "summary": {"type": "string"},
            "findings": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["severity", "title", "explanation", "evidence", "recommendation"],
                    "properties": {
                        "severity": {"type": "string", "enum": ["blocker", "major", "minor", "note"]},
                        "title": {"type": "string"},
                        "explanation": {"type": "string"},
                        "evidence": {"type": "array", "items": {"type": "string"}},
                        "recommendation": {"type": "string"}
                    }
                }
            }
        }
    })
}

fn fence(text: &str) -> String {
    // Choose a fence longer than any backtick run inside the content.
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat((longest + 1).max(4))
}

fn block(out: &mut String, label: &str, text: &str) {
    let fence = fence(text);
    out.push_str(&format!("\n{label}\n{fence}\n{text}\n{fence}\n"));
}

pub fn author(input: &AuthorInput<'_>) -> String {
    let mut out = String::from(
        "You are the AUTHOR of a software design document inside Factory's design workflow.\n\
         Work read-only: do not modify files; Factory saves your output itself.\n\
         Respond only with the JSON required by the output schema.\n\
         - If essential information is missing, return kind=\"questions\" with at most 8 concise questions and markdown=\"\".\n\
         - Otherwise return kind=\"draft\", questions=[] and the complete Markdown document in `markdown`.\n\
         The document must contain these sections: Problem and goals; Scope and non-goals; Constraints; \
         Proposed solution; Alternatives considered; Risks and open questions; Implementation steps; Verification.\n\
         Record assumptions and open questions explicitly. Never present invented facts as confirmed requirements.\n",
    );
    out.push_str(&format!(
        "\nProject directory: {}\nDocument path: {}\n",
        input.project, input.document
    ));
    block(&mut out, "BRIEF", input.brief);
    for source in &input.evidence {
        block(
            &mut out,
            &format!("EVIDENCE FILE {}", source.path),
            source.text,
        );
    }
    if !input.exchange.is_empty() {
        out.push_str("\nEARLIER QUESTIONS AND THE USER'S ANSWERS\n");
        for (index, (question, answer)) in input.exchange.iter().enumerate() {
            out.push_str(&format!("Q{}: {question}\n", index + 1));
            block(&mut out, &format!("A{}:", index + 1), answer);
        }
    }
    if let Some(draft) = input.draft {
        block(&mut out, "CURRENT DRAFT (revise this document)", draft);
    }
    if let Some(feedback) = input.feedback {
        block(
            &mut out,
            "APPROVED FEEDBACK TO ADDRESS (return the full revised document)",
            feedback,
        );
    }
    out
}

fn rubric(perspective: &Perspective) -> &str {
    match perspective {
        Perspective::Architecture => {
            "ARCHITECTURE: component boundaries, data ownership, dependencies, failure modes, \
             concurrency, security and operability. Flag designs that cannot work or will not scale \
             to the stated scope."
        }
        Perspective::Requirements => {
            "REQUIREMENTS AND CLARITY: missing or contradictory requirements, ambiguous terms, \
             untestable goals, unstated assumptions presented as facts, scope gaps and non-goals."
        }
        Perspective::Readiness => {
            "IMPLEMENTATION READINESS: whether an engineer could implement this without guessing: \
             concrete steps, interfaces, data formats, error handling, migration, verification and \
             acceptance criteria."
        }
        Perspective::Custom(_) => "",
    }
}

/// Reviewer input is only the frozen document, frozen evidence and the rubric.
pub fn reviewer(
    perspective: &Perspective,
    instructions: Option<&str>,
    document: &str,
    evidence: &[Source<'_>],
) -> String {
    let mut out = format!(
        "You are an independent design REVIEWER with a fresh context. Review only the frozen \
         document and evidence below; you have no other discussion or earlier reviews.\n\
         Do not modify files. Respond only with the JSON required by the output schema.\n\
         Perspective: {}\n\
         Report at most {MAX_FINDINGS} concrete findings, each with severity (blocker, major, minor, note), \
         a short title, explanation, evidence references (section names or evidence paths) and a \
         recommendation. An empty findings list is valid when you find no issues.\n",
        match instructions {
            Some(text) => format!("{}: {text}", perspective.title()),
            None => rubric(perspective).to_owned(),
        }
    );
    block(&mut out, "DOCUMENT UNDER REVIEW", document);
    for source in evidence {
        block(
            &mut out,
            &format!("EVIDENCE FILE {}", source.path),
            source.text,
        );
    }
    out
}

pub enum AuthorOutput {
    Questions(Vec<String>),
    Draft(String),
}

fn bounded(text: &str, limit: usize) -> String {
    let mut out: String = text
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .take(limit)
        .collect();
    if text.chars().count() > limit {
        out.push_str(" […]");
    }
    out
}

pub fn parse_author(message: &str) -> Result<AuthorOutput, String> {
    let value: Value = serde_json::from_str(message)
        .map_err(|e| format!("Malformed author response (not JSON: {e})."))?;
    match value.get("kind").and_then(Value::as_str) {
        Some("questions") => {
            let questions: Vec<String> = value
                .get("questions")
                .and_then(Value::as_array)
                .ok_or("Malformed author response: questions missing.")?
                .iter()
                .filter_map(Value::as_str)
                .map(|q| bounded(q.trim(), 1000))
                .filter(|q| !q.is_empty())
                .take(MAX_QUESTIONS)
                .collect();
            if questions.is_empty() {
                return Err("Malformed author response: no questions were asked.".into());
            }
            Ok(AuthorOutput::Questions(questions))
        }
        Some("draft") => {
            let markdown = value
                .get("markdown")
                .and_then(Value::as_str)
                .ok_or("Malformed author response: markdown missing.")?;
            if markdown.trim().is_empty() {
                return Err("Malformed author response: the draft is empty.".into());
            }
            if markdown.len() as u64 > super::store::MAX_DOCUMENT {
                return Err("The generated draft exceeds 512 KiB.".into());
            }
            Ok(AuthorOutput::Draft(markdown.replace("\r\n", "\n")))
        }
        _ => Err("Malformed author response: kind must be questions or draft.".into()),
    }
}

pub struct ReviewFinding {
    pub severity: Severity,
    pub title: String,
    pub explanation: String,
    pub evidence: Vec<String>,
    pub recommendation: String,
}

pub fn parse_review(message: &str) -> Result<(String, Vec<ReviewFinding>), String> {
    let value: Value = serde_json::from_str(message)
        .map_err(|e| format!("Malformed review result (not JSON: {e})."))?;
    let findings = value
        .get("findings")
        .and_then(Value::as_array)
        .ok_or("Malformed review result: findings missing.")?;
    if findings.len() > MAX_FINDINGS {
        return Err(format!(
            "Review returned {} findings; the limit is {MAX_FINDINGS}.",
            findings.len()
        ));
    }
    let text = |item: &Value, key: &str| -> Result<String, String> {
        item.get(key)
            .and_then(Value::as_str)
            .map(|s| bounded(s.trim(), MAX_FIELD))
            .ok_or_else(|| format!("Malformed review result: finding {key} missing."))
    };
    let mut parsed = Vec::new();
    for item in findings {
        let severity = match item.get("severity").and_then(Value::as_str) {
            Some("blocker") => Severity::Blocker,
            Some("major") => Severity::Major,
            Some("minor") => Severity::Minor,
            Some("note") => Severity::Note,
            _ => return Err("Malformed review result: unknown severity.".into()),
        };
        let title = text(item, "title")?;
        if title.is_empty() {
            return Err("Malformed review result: a finding has no title.".into());
        }
        parsed.push(ReviewFinding {
            severity,
            title: bounded(&title, 200),
            explanation: text(item, "explanation")?,
            evidence: item
                .get("evidence")
                .and_then(Value::as_array)
                .ok_or("Malformed review result: evidence missing.")?
                .iter()
                .filter_map(Value::as_str)
                .take(10)
                .map(|e| bounded(e, 300))
                .collect(),
            recommendation: text(item, "recommendation")?,
        });
    }
    let summary = value
        .get("summary")
        .and_then(Value::as_str)
        .map(|s| bounded(s, 1000))
        .unwrap_or_default();
    Ok((summary, parsed))
}

pub const MAX_TASKS: usize = 20;
const MAX_COMMANDS: usize = 8;

pub fn planner_schema() -> Value {
    let strings = json!({"type": "array", "items": {"type": "string"}});
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["tasks"],
        "properties": {"tasks": {"type": "array", "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["title", "instructions", "files", "depends_on", "verify"],
            "properties": {
                "title": {"type": "string"},
                "instructions": {"type": "string"},
                "files": strings,
                "depends_on": {"type": "array", "items": {"type": "integer"}},
                "verify": strings
            }
        }}}
    })
}

pub fn implementer_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["summary", "blocked"],
        "properties": {"summary": {"type": "string"}, "blocked": {"type": "string"}}
    })
}

pub fn planner(path: &str, document: &str, merged: &[&str]) -> String {
    let mut out = format!(
        "You split an APPROVED design document into implementation tasks inside Factory.\n\
         Work read-only. You may read the project to find the right files. Respond only with the JSON required by the output schema.\n\
         - Between 1 and {MAX_TASKS} tasks, numbered by their position starting at 1. Prefer few, cohesive tasks.\n\
         - Each task is done by a separate agent that sees only the document and its own task, in its own copy of the repository. \
         Make `instructions` complete and state the interfaces it shares with other tasks.\n\
         - Tasks that do not depend on each other may run at the same time: they must not change the same files.\n\
         - `depends_on` lists numbers of earlier tasks that must be merged first.\n\
         - `files` lists the expected paths.\n\
         - `verify` lists 1 to {MAX_COMMANDS} shell commands, run from the project directory, that exit non-zero when the task is not done. \
         Take them from the document and the project's own checks. They must not need network access, credentials or input, \
         must not change tracked files and must not deploy, publish or delete anything.\n\
         - Cover the whole document and nothing beyond it. The document itself is never edited.\n"
    );
    if !merged.is_empty() {
        out.push_str(&format!(
            "\nAlready implemented and merged: {}.\n",
            merged.join("; ")
        ));
    }
    block(&mut out, &format!("APPROVED DOCUMENT {path}"), document);
    out
}

pub fn implementer(path: &str, document: &str, approval: &Approval, task: &Task) -> String {
    let list = |items: &[String]| {
        if items.is_empty() {
            "none".to_owned()
        } else {
            items.join("; ")
        }
    };
    let mut out = format!(
        "You implement ONE task of an approved design document, in your own git worktree.\n\
         - Change only what this task needs; other tasks are done by other agents.\n\
         - Do not edit `{path}`. If the task or the document is wrong or contradicts the code, change nothing more and explain it in `blocked`; otherwise leave `blocked` empty.\n\
         - Do not commit, switch branches or use git to change history; Factory commits your files after the verification passes.\n\
         - Factory runs these commands afterwards; they must pass: {}\n\
         - Accepted risks: {}. Findings left open at approval: {}.\n\
         - Respond only with the JSON required by the output schema; `summary` says what changed and what is not done.\n\
         \nTASK {}: {}\nExpected files: {}\n",
        list(&task.verify),
        list(&approval.accepted_risks),
        list(&approval.remaining),
        task.number,
        task.title,
        list(&task.files),
    );
    block(&mut out, "TASK INSTRUCTIONS", &task.instructions);
    block(&mut out, &format!("APPROVED DOCUMENT {path}"), document);
    out
}

pub fn parse_split(message: &str) -> Result<Vec<Task>, String> {
    let bad = |what: &str| format!("Malformed task plan: {what}.");
    let value: Value = serde_json::from_str(message).map_err(|e| bad(&format!("not JSON: {e}")))?;
    let items = value["tasks"].as_array().ok_or_else(|| bad("no tasks"))?;
    if items.is_empty() || items.len() > MAX_TASKS {
        return Err(bad(&format!(
            "{} tasks; 1 to {MAX_TASKS} allowed",
            items.len()
        )));
    }
    let mut tasks = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let number = index as u32 + 1;
        let text = |key: &str| {
            item[key]
                .as_str()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .ok_or_else(|| bad(&format!("task {number} has no {key}")))
        };
        let strings = |key: &str| -> Vec<String> {
            item[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect()
        };
        let verify = strings("verify");
        // Shown in full before they run: one line each, nothing invisible.
        if verify.is_empty()
            || verify.len() > MAX_COMMANDS
            || verify
                .iter()
                .any(|c| c.len() > 400 || c.chars().any(hidden))
        {
            return Err(bad(&format!(
                "task {number} needs 1 to {MAX_COMMANDS} one-line verification commands"
            )));
        }
        let mut depends = Vec::new();
        for dependency in item["depends_on"].as_array().into_iter().flatten() {
            match dependency.as_u64().and_then(|d| u32::try_from(d).ok()) {
                // Only earlier tasks, so there are no cycles.
                Some(d) if d >= 1 && d < number => depends.push(d),
                _ => {
                    return Err(bad(&format!(
                        "task {number} depends on {dependency}, which is not an earlier task"
                    )));
                }
            }
        }
        tasks.push(Task {
            number,
            title: bounded(&text("title")?.replace('\n', " "), 120),
            instructions: bounded(text("instructions")?, 16 * 1024),
            files: strings("files")
                .iter()
                .take(50)
                .map(|f| bounded(f, 300))
                .collect(),
            depends,
            verify,
            ..Task::default()
        });
    }
    Ok(tasks)
}

/// Characters that could make a command look different from what runs.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviewer_prompt_contains_only_frozen_input_and_rubric() {
        let prompt = reviewer(
            &Perspective::Architecture,
            None,
            "# Doc\nbody",
            &[Source {
                path: "src/a.rs",
                text: "fn a() {}",
            }],
        );
        assert!(prompt.contains("# Doc\nbody"));
        assert!(prompt.contains("EVIDENCE FILE src/a.rs"));
        assert!(prompt.contains("ARCHITECTURE"));
        assert!(!prompt.contains("BRIEF"));
        assert!(!prompt.contains("ANSWERS"));
    }

    #[test]
    fn outputs_are_validated_and_empty_findings_are_valid() {
        assert!(matches!(
            parse_author(r#"{"kind":"questions","questions":["Who?"],"markdown":""}"#),
            Ok(AuthorOutput::Questions(q)) if q == ["Who?"]
        ));
        assert!(parse_author(r#"{"kind":"draft","questions":[],"markdown":"  "}"#).is_err());
        assert!(parse_author("not json").is_err());
        let (summary, findings) = parse_review(r#"{"summary":"fine","findings":[]}"#).unwrap();
        assert_eq!((summary.as_str(), findings.len()), ("fine", 0));
        assert!(parse_review(r#"{"summary":"x"}"#).is_err());
        assert!(
            parse_review(
                r#"{"summary":"","findings":[{"severity":"huge","title":"t","explanation":"","evidence":[],"recommendation":""}]}"#
            )
            .is_err()
        );
        assert_eq!(fence("a ```` b"), "`````");
    }

    #[test]
    fn task_plans_are_validated() {
        let task = |depends: &str, verify: &str| {
            format!(
                r#"{{"title":"T","instructions":"I","files":["a"],"depends_on":{depends},"verify":{verify}}}"#
            )
        };
        let plan = |tasks: &[String]| format!(r#"{{"tasks":[{}]}}"#, tasks.join(","));
        let good = plan(&[task("[]", r#"["true"]"#), task("[1]", r#"["cargo test"]"#)]);
        let tasks = parse_split(&good).unwrap();
        assert_eq!((tasks[1].number, &tasks[1].depends[..]), (2, &[1][..]));
        for bad in [
            plan(&[]),
            plan(&[task("[1]", r#"["true"]"#)]),
            plan(&[task("[]", "[]")]),
            plan(&[task("[]", r#"["true\nrm -rf x"]"#)]),
            plan(&[task("[]", r#"["true \u202e x"]"#)]),
            "{}".into(),
        ] {
            assert!(parse_split(&bad).is_err(), "{bad}");
        }
    }
}
