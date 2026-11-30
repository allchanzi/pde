/// Progress of a Pants process while it runs, one line at a time, then how it ended.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum RunEvent {
    Stdout {
        line: String,
    },
    Stderr {
        line: String,
    },
    Done {
        success: bool,
        exit_code: Option<i32>,
    },
}

impl RunEvent {
    /// The variant name in snake_case, as used for SSE event names.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Stdout { .. } => "stdout",
            Self::Stderr { .. } => "stderr",
            Self::Done { .. } => "done",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    Running,
    Passed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunItem {
    pub spec: String,
    pub status: RunStatus,
    pub output: String,
}

impl RunItem {
    pub fn running(spec: impl Into<String>) -> Self {
        Self {
            spec: spec.into(),
            status: RunStatus::Running,
            output: String::new(),
        }
    }

    pub fn finish(&mut self, success: bool, stdout: String, stderr: String) {
        self.status = if success {
            RunStatus::Passed
        } else {
            RunStatus::Failed
        };
        self.output = format!("{stdout}\n{stderr}").trim().to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finishing_a_run_combines_output_and_sets_status() {
        let mut run = RunItem::running("tests/api:test");

        run.finish(false, String::from("out"), String::from("err"));

        assert_eq!(run.status, RunStatus::Failed);
        assert_eq!(run.output, "out\nerr");
    }
}
