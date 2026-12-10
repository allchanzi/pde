//! Fix requests sent from sentui and gtui to factory through Temporal.
//!
//! Each request is a `FixRequest` workflow execution on the `pde-fixes` task
//! queue, started over Temporal's HTTP API. No worker runs it: a running
//! execution is a pending fix, and factory closes it (terminates it with a
//! reason) when the fix becomes a brief or is dismissed. The request is kept in
//! the memo so one list call returns everything.
//! shortcut: no Temporal worker (Rust has no stable SDK and the HTTP API has no
//! task polling); write one if fixes ever need retries or activities.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const WORKFLOW_TYPE: &str = "FixRequest";
pub const TASK_QUEUE: &str = "pde-fixes";
/// Bodies above this are cut so the brief stays under factory's 64 KiB limit.
const MAX_BODY: usize = 48 * 1024;

/// What should be fixed, and where.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Fix {
    /// Sending tool and kind, e.g. `sentry issue` or `gitlab issues`.
    pub source: String,
    pub title: String,
    /// Everything the fixer needs: messages, stack traces, logs, links.
    pub body: String,
    /// Local checkout the fix belongs to; empty when unknown.
    #[serde(default)]
    pub project: String,
}

impl Fix {
    /// The design workflow brief: title on the first line, then the details.
    pub fn brief(&self) -> String {
        format!(
            "Fix: {}\n\nFrom {}.\n\n{}",
            self.title, self.source, self.body
        )
    }
}

/// A fix waiting in the queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub id: String,
    pub started: String,
    pub fix: Fix,
}

pub struct Queue {
    base: String,
    http: reqwest::blocking::Client,
}

impl Queue {
    /// `PDE_TEMPORAL_HTTP` (default `http://127.0.0.1:7243`) and
    /// `PDE_TEMPORAL_NAMESPACE` (default `default`).
    pub fn from_env() -> Self {
        let url =
            std::env::var("PDE_TEMPORAL_HTTP").unwrap_or_else(|_| "http://127.0.0.1:7243".into());
        let namespace =
            std::env::var("PDE_TEMPORAL_NAMESPACE").unwrap_or_else(|_| "default".into());
        Self::new(&url, &namespace)
    }

    pub fn new(url: &str, namespace: &str) -> Self {
        let http = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_millis(500))
            .timeout(Duration::from_secs(5))
            .build()
            .expect("the HTTP client builds with static settings");
        Self {
            base: format!(
                "{}/api/v1/namespaces/{namespace}",
                url.trim_end_matches('/')
            ),
            http,
        }
    }

    /// Queue a fix; returns its workflow id.
    pub fn send(&self, fix: &Fix) -> Result<String, String> {
        let mut fix = fix.clone();
        if fix.body.len() > MAX_BODY {
            let mut cut = MAX_BODY;
            while !fix.body.is_char_boundary(cut) {
                cut -= 1;
            }
            fix.body.truncate(cut);
            fix.body.push_str("\n… (cut)");
        }
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let id = format!("fix-{nanos}");
        let body = json!({
            "workflowType": {"name": WORKFLOW_TYPE},
            "taskQueue": {"name": TASK_QUEUE},
            "input": [fix],
            "memo": {"fields": {"fix": fix}},
        });
        self.call(
            self.http
                .post(format!("{}/workflows/{id}", self.base))
                .json(&body),
        )?;
        Ok(id)
    }

    /// Fixes nobody has taken yet, newest first.
    pub fn pending(&self) -> Result<Vec<Pending>, String> {
        let query = format!("WorkflowType='{WORKFLOW_TYPE}' AND ExecutionStatus='Running'");
        // shortcut: first page only (100 fixes); page with nextPageToken if the queue grows.
        let request = self
            .http
            .get(format!("{}/workflows", self.base))
            .query(&[("query", query.as_str()), ("pageSize", "100")]);
        Ok(parse_pending(&self.call(request)?))
    }

    /// Close a fix with the reason shown in Temporal's UI.
    pub fn close(&self, id: &str, reason: &str) -> Result<(), String> {
        let request = self
            .http
            .post(format!("{}/workflows/{id}/terminate", self.base))
            .json(&json!({"reason": reason}));
        self.call(request).map(|_| ())
    }

    fn call(&self, request: reqwest::blocking::RequestBuilder) -> Result<Value, String> {
        let unreachable =
            |e: reqwest::Error| format!("Temporal is not reachable at {}: {e}", self.base);
        let response = request.send().map_err(unreachable)?;
        let status = response.status();
        let value: Value = response.json().unwrap_or(Value::Null);
        if !status.is_success() {
            let message = value["message"].as_str().unwrap_or("no details");
            return Err(format!("Temporal answered {status}: {message}"));
        }
        Ok(value)
    }
}

fn parse_pending(list: &Value) -> Vec<Pending> {
    let Some(executions) = list["executions"].as_array() else {
        return Vec::new();
    };
    executions
        .iter()
        .filter_map(|e| {
            Some(Pending {
                id: e["execution"]["workflowId"].as_str()?.to_owned(),
                started: e["startTime"].as_str().unwrap_or_default().to_owned(),
                fix: serde_json::from_value(e["memo"]["fields"]["fix"].clone()).ok()?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_fixes_from_a_list_response_and_skips_foreign_executions() {
        // Shape of Temporal's HTTP ListWorkflowExecutions answer (JSON payload shorthand).
        let list = json!({"executions": [
            {"execution": {"workflowId": "fix-1"}, "startTime": "2026-12-10T16:42:38Z",
             "memo": {"fields": {"fix": {"source": "sentry issue", "title": "boom", "body": "trace", "project": "/repo"}}}},
            {"execution": {"workflowId": "other"}, "memo": {}},
        ]});
        assert_eq!(
            parse_pending(&list),
            vec![Pending {
                id: "fix-1".into(),
                started: "2026-12-10T16:42:38Z".into(),
                fix: Fix {
                    source: "sentry issue".into(),
                    title: "boom".into(),
                    body: "trace".into(),
                    project: "/repo".into(),
                },
            }]
        );
        assert!(parse_pending(&json!({})).is_empty());
    }

    #[test]
    fn brief_starts_with_the_title() {
        let fix = Fix {
            source: "gtui".into(),
            title: "t".into(),
            ..Fix::default()
        };
        assert!(fix.brief().starts_with("Fix: t\n"));
    }

    /// Needs a dev server: `PDE_TEMPORAL_HTTP=http://127.0.0.1:7243 cargo test -p fixes -- --ignored`.
    #[test]
    #[ignore]
    fn round_trip_against_a_running_server() {
        let queue = Queue::from_env();
        let fix = Fix {
            source: "test".into(),
            title: "round trip".into(),
            body: "é".repeat(MAX_BODY),
            project: "/tmp".into(),
        };
        let id = queue.send(&fix).unwrap();
        let found = queue
            .pending()
            .unwrap()
            .into_iter()
            .find(|p| p.id == id)
            .unwrap();
        assert!(found.fix.body.ends_with("(cut)") && found.fix.body.len() <= MAX_BODY + 16);
        queue.close(&id, "test done").unwrap();
        assert!(!queue.pending().unwrap().iter().any(|p| p.id == id));
    }
}
