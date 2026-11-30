//! Role templates: which client, model and effort each workflow role uses, and
//! which reviewers run. Read from the project's `.fleetui/roles.json`; without
//! that file the author and the three built-in reviewers use the defaults.
use super::{
    model::{Perspective, Role},
    store::{self, Result},
};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const FILE: &str = ".fleetui/roles.json";
const MAX_FILE: u64 = 64 * 1024;
const MAX_REVIEWERS: usize = 8;
const MAX_INSTRUCTIONS: usize = 8 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Roles {
    pub author: Role,
    /// Splits the approved document into tasks; the author unless set.
    pub planner: Role,
    pub implementer: Role,
    pub reviewers: Vec<Reviewer>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Reviewer {
    pub perspective: Perspective,
    pub role: Role,
    /// Replaces the built-in rubric; required for a custom reviewer.
    pub instructions: Option<String>,
}
impl Default for Roles {
    fn default() -> Self {
        Self {
            author: Role::default(),
            planner: Role::default(),
            implementer: Role::default(),
            reviewers: Perspective::BUILT_IN
                .map(|perspective| Reviewer {
                    perspective,
                    role: Role::default(),
                    instructions: None,
                })
                .into(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileRoles {
    #[serde(default)]
    author: Role,
    planner: Option<Role>,
    #[serde(default)]
    implementer: Role,
    reviewers: Option<Vec<FileReviewer>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileReviewer {
    name: String,
    provider: Option<crate::contracts::provider::Provider>,
    model: Option<String>,
    effort: Option<String>,
    instructions: Option<String>,
}

pub fn load(project: &Path) -> Result<Roles> {
    let path = project.join(FILE);
    if std::fs::symlink_metadata(&path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return Ok(Roles::default());
    }
    let (path, _) = store::resolve(project, FILE)?;
    let text = store::utf8(FILE, store::read_bounded(&path, MAX_FILE)?)?;
    parse(&text).map_err(|error| format!("Invalid {FILE}: {error}"))
}

fn parse(text: &str) -> Result<Roles> {
    let file: FileRoles = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let planner = file.planner.unwrap_or_else(|| file.author.clone());
    for role in [&file.author, &planner, &file.implementer] {
        check(role)?;
    }
    let Some(reviewers) = file.reviewers else {
        return Ok(Roles {
            author: file.author,
            planner,
            implementer: file.implementer,
            ..Roles::default()
        });
    };
    if reviewers.is_empty() || reviewers.len() > MAX_REVIEWERS {
        return Err(format!("list 1 to {MAX_REVIEWERS} reviewers."));
    }
    let mut parsed: Vec<Reviewer> = Vec::new();
    for reviewer in reviewers {
        let name = reviewer.name.trim();
        if name.is_empty() || name.len() > 60 || name.chars().any(char::is_control) {
            return Err("a reviewer name needs 1 to 60 printable characters.".into());
        }
        let perspective = Perspective::named(name);
        if parsed.iter().any(|r| {
            r.perspective
                .title()
                .eq_ignore_ascii_case(perspective.title())
        }) {
            return Err(format!("reviewer {name:?} is listed twice."));
        }
        let instructions = reviewer
            .instructions
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty());
        if instructions.is_none() && matches!(perspective, Perspective::Custom(_)) {
            return Err(format!("reviewer {name:?} needs instructions."));
        }
        if instructions
            .as_ref()
            .is_some_and(|t| t.len() > MAX_INSTRUCTIONS)
        {
            return Err(format!("instructions of {name:?} exceed 8 KiB."));
        }
        let role = Role {
            provider: reviewer.provider,
            model: reviewer.model,
            effort: reviewer.effort,
        };
        check(&role)?;
        parsed.push(Reviewer {
            perspective,
            role,
            instructions,
        });
    }
    Ok(Roles {
        author: file.author,
        planner,
        implementer: file.implementer,
        reviewers: parsed,
    })
}

/// Both values become CLI arguments and the effort a quoted config value.
fn check(role: &Role) -> Result<()> {
    if role.model.as_ref().is_some_and(|model| {
        model.is_empty()
            || model.len() > 100
            || model.starts_with('-')
            || !model
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.:/[]@".contains(c))
    }) {
        return Err("a model is a plain model name.".into());
    }
    if role.effort.as_ref().is_some_and(|effort| {
        effort.is_empty() || effort.len() > 16 || !effort.chars().all(|c| c.is_ascii_lowercase())
    }) {
        return Err("effort is one lowercase word such as \"low\" or \"high\".".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_set_models_and_reviewers_and_bad_files_are_errors() {
        let roles = parse(
            r#"{"author":{"provider":"claude","model":"opus","effort":"high"},
                "implementer":{"model":"medium"},
                "reviewers":[{"name":"Architecture","model":"big"},
                             {"name":"Docs","provider":"claude","model":"haiku","instructions":"Check wording."}]}"#,
        )
        .unwrap();
        assert_eq!(roles.author.model.as_deref(), Some("opus"));
        assert_eq!(roles.planner, roles.author);
        assert_eq!(roles.implementer.model.as_deref(), Some("medium"));
        assert_eq!(roles.reviewers[0].perspective, Perspective::Architecture);
        assert_eq!(
            roles.reviewers[1].perspective,
            Perspective::Custom("Docs".into())
        );
        assert_eq!(parse("{}").unwrap(), Roles::default());
        for bad in [
            r#"{"reviewers":[]}"#,
            r#"{"reviewers":[{"name":"Docs"}]}"#,
            r#"{"reviewers":[{"name":"readiness"},{"name":"Implementation readiness"}]}"#,
            r#"{"reviewers":[{"name":"D","instructions":"x"},{"name":"d","instructions":"x"}]}"#,
            r#"{"author":{"model":"--dangerously-x"}}"#,
            r#"{"author":{"effort":"x\" evil=\"1"}}"#,
            r#"{"author":{"provider":"other"}}"#,
            r#"{"author":{"typo":"x"}}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
