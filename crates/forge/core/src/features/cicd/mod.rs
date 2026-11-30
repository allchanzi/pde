//! CI/CD slice: GitHub workflow runs/jobs and GitLab pipelines/jobs, logs,
//! environments and deployments. The native hierarchy of each provider is kept.
mod github;
mod gitlab;
mod log;
mod write;

pub use write::view_actions;

use std::sync::Arc;

use crate::shared::cli::CliError;
use crate::shared::doc::{Loader, Page};
use crate::shared::form::{Field, Filters};
use crate::shared::identity::{Provider, RepoRef};

pub const PAGE: usize = 30;

pub fn filters(provider: Provider) -> Filters {
    match provider {
        Provider::GitHub => Filters::new(vec![
            Field::choice("dataset", "Dataset", &["Runs", "Workflows", "Environments"]).shown(),
            Field::text("branch", "Branch/ref"),
            Field::choice(
                "status",
                "Status",
                &[
                    "Any",
                    "queued",
                    "in_progress",
                    "completed",
                    "success",
                    "failure",
                    "cancelled",
                    "waiting",
                    "action_required",
                ],
            ),
            Field::text("workflow", "Workflow"),
        ]),
        Provider::GitLab => Filters::new(vec![
            Field::choice("dataset", "Dataset", &["Pipelines", "Environments"]).shown(),
            Field::text("branch", "Branch/ref"),
            Field::choice(
                "status",
                "Status",
                &[
                    "Any",
                    "running",
                    "pending",
                    "success",
                    "failed",
                    "canceled",
                    "skipped",
                    "manual",
                    "created",
                    "scheduled",
                ],
            ),
            Field::text("workflow", "Workflow")
                .unsupported("GitLab pipelines have no workflow name"),
        ]),
    }
}

/// Title of the work list for the chosen dataset.
pub fn title(provider: Provider, filters: &Filters) -> &'static str {
    match (provider, filters.get("dataset").as_str()) {
        (_, "Environments") => "Environments",
        (Provider::GitHub, "Workflows") => "Workflows",
        (Provider::GitHub, _) => "Workflow runs",
        (Provider::GitLab, _) => "Pipelines",
    }
}

pub fn load_page(repo: &RepoRef, filters: &Filters, page: usize) -> Result<Page, CliError> {
    match repo.provider {
        Provider::GitHub => github::list(repo, filters, page),
        Provider::GitLab => gitlab::list(repo, filters, page),
    }
}

/// Detail of a GitHub run or GitLab pipeline, used by checks that link to it.
pub fn run_detail(repo: &RepoRef, id: &str) -> Loader {
    let repo = repo.clone();
    let id = id.to_owned();
    Arc::new(move || match repo.provider {
        Provider::GitHub => github::run_detail(&repo, &id),
        Provider::GitLab => gitlab::pipeline_detail(&repo, &id),
    })
}

/// `IN_PROGRESS` while running, then the conclusion (`SUCCESS`, `FAILURE`, …).
fn gh_state(status: &str, conclusion: &str) -> String {
    if status.eq_ignore_ascii_case("completed") && !conclusion.is_empty() {
        conclusion.to_uppercase()
    } else if status.is_empty() {
        "UNKNOWN".into()
    } else {
        status.to_uppercase()
    }
}

fn short_sha(sha: &str) -> String {
    sha.chars().take(7).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_follow_dataset() {
        let mut f = filters(Provider::GitHub);
        assert_eq!(title(Provider::GitHub, &f), "Workflow runs");
        f.set("dataset", "Environments");
        assert_eq!(title(Provider::GitHub, &f), "Environments");
        let gl = filters(Provider::GitLab);
        assert_eq!(title(Provider::GitLab, &gl), "Pipelines");
        assert_eq!(gl.get("workflow"), "");
    }

    #[test]
    fn github_states() {
        assert_eq!(gh_state("completed", "success"), "SUCCESS");
        assert_eq!(gh_state("in_progress", ""), "IN_PROGRESS");
        assert_eq!(gh_state("", ""), "UNKNOWN");
    }
}
