//! Role templates: which client, model and effort each workflow role uses, and
//! which reviewers run. Read from the user's `~/.config/fleetui/templates.json`
//! and the project's `.fleetui/roles.json` (the project wins); without either
//! the author and the three built-in reviewers use the defaults.
//!
//! Both files may name `templates` (client, model, effort under a name), which
//! any role uses as `{"template": "<name>"}`, and `jobs`: reviewers that a
//! workflow's team can switch on besides the built-in ones.
use super::{
    model::{Perspective, Role},
    store::{self, Result},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub const FILE: &str = ".fleetui/roles.json";
const MAX_FILE: u64 = 64 * 1024;
pub const MAX_REVIEWERS: usize = 8;
const MAX_INSTRUCTIONS: usize = 8 * 1024;

/// The user's templates, shared by every project.
pub fn global_file() -> Option<PathBuf> {
    // Tests never read the developer's own templates.
    if cfg!(any(test, feature = "test-support")) {
        return None;
    }
    crate::clients::env_dir("XDG_CONFIG_HOME")
        .or_else(|| crate::clients::home_dir(".config"))
        .map(|config| config.join("fleetui/templates.json"))
}

/// What a workflow's team can be built from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Library {
    /// Named presets, sorted by name; a project template replaces a global one.
    pub templates: Vec<(String, Role)>,
    /// Reviewers a team can switch on: the built-in ones, then the files' jobs.
    pub jobs: Vec<Reviewer>,
}

/// A workflow's coordinator (author and planner), implementer and reviewers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Roles {
    pub author: Role,
    /// Splits the approved document into tasks; the author unless set.
    pub planner: Role,
    pub implementer: Role,
    pub reviewers: Vec<Reviewer>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileRoles {
    #[serde(default)]
    templates: BTreeMap<String, Role>,
    #[serde(default)]
    jobs: Vec<FileReviewer>,
    author: Option<Role>,
    planner: Option<Role>,
    implementer: Option<Role>,
    reviewers: Option<Vec<FileReviewer>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileReviewer {
    name: String,
    template: Option<String>,
    provider: Option<crate::contracts::provider::Provider>,
    model: Option<String>,
    effort: Option<String>,
    instructions: Option<String>,
}

pub fn load(project: &Path) -> Result<Roles> {
    load_all(project).map(|(roles, _)| roles)
}

/// The default team and the library, from the global and the project file.
pub fn load_all(project: &Path) -> Result<(Roles, Library)> {
    let global = match global_file() {
        Some(path) if path.exists() => {
            let text = store::utf8("templates.json", store::read_bounded(&path, MAX_FILE)?)?;
            parse(&text).map_err(|error| format!("Invalid {}: {error}", path.display()))?
        }
        _ => FileRoles::default(),
    };
    let path = project.join(FILE);
    let local = if std::fs::symlink_metadata(&path)
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        FileRoles::default()
    } else {
        let (path, _) = store::resolve(project, FILE)?;
        let text = store::utf8(FILE, store::read_bounded(&path, MAX_FILE)?)?;
        parse(&text).map_err(|error| format!("Invalid {FILE}: {error}"))?
    };
    build(global, local).map_err(|error| format!("Invalid {FILE}: {error}"))
}

fn parse(text: &str) -> Result<FileRoles> {
    serde_json::from_str(text).map_err(|e| e.to_string())
}

/// The project's values win over the global ones, one role or list at a time.
fn build(global: FileRoles, local: FileRoles) -> Result<(Roles, Library)> {
    let mut templates = global.templates;
    templates.extend(local.templates);
    for (name, role) in &templates {
        if name.is_empty() || name.len() > 40 || name.chars().any(char::is_control) {
            return Err("a template name needs 1 to 40 printable characters.".into());
        }
        if role.template.is_some() {
            return Err(format!("template {name:?} cannot name another template."));
        }
        check(role)?;
    }
    let templates: Vec<(String, Role)> = templates.into_iter().collect();
    let resolve = |role: Role| resolve(&templates, role);
    let author = resolve(local.author.or(global.author).unwrap_or_default())?;
    let planner = match local.planner.or(global.planner) {
        Some(planner) => resolve(planner)?,
        None => author.clone(),
    };
    let implementer = resolve(local.implementer.or(global.implementer).unwrap_or_default())?;
    let reviewers = match local.reviewers.or(global.reviewers) {
        Some(list) => {
            if list.is_empty() || list.len() > MAX_REVIEWERS {
                return Err(format!("list 1 to {MAX_REVIEWERS} reviewers."));
            }
            parse_reviewers(list, &templates)?
        }
        None => Roles::default().reviewers,
    };
    let mut jobs = Roles::default().reviewers;
    for job in parse_reviewers(
        global.jobs.into_iter().chain(local.jobs).collect(),
        &templates,
    )? {
        // A file's job with a built-in name replaces that built-in.
        jobs.retain(|j| j.perspective != job.perspective);
        jobs.push(job);
    }
    let roles = Roles {
        author,
        planner,
        implementer,
        reviewers,
    };
    Ok((roles, Library { templates, jobs }))
}

/// Fill a role's unset values from its template.
fn resolve(templates: &[(String, Role)], role: Role) -> Result<Role> {
    let role = match &role.template {
        None => role,
        Some(name) => {
            let (_, base) = templates
                .iter()
                .find(|(n, _)| n == name)
                .ok_or_else(|| format!("there is no template {name:?}."))?;
            Role {
                provider: role.provider.or(base.provider),
                model: role.model.or(base.model.clone()),
                effort: role.effort.or(base.effort.clone()),
                template: role.template,
            }
        }
    };
    check(&role)?;
    Ok(role)
}

fn parse_reviewers(list: Vec<FileReviewer>, templates: &[(String, Role)]) -> Result<Vec<Reviewer>> {
    let mut parsed: Vec<Reviewer> = Vec::new();
    for reviewer in list {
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
        let role = resolve(
            templates,
            Role {
                provider: reviewer.provider,
                model: reviewer.model,
                effort: reviewer.effort,
                template: reviewer.template,
            },
        )?;
        parsed.push(Reviewer {
            perspective,
            role,
            instructions,
        });
    }
    Ok(parsed)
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

    fn roles(text: &str) -> Result<Roles> {
        build(FileRoles::default(), parse(text)?).map(|(roles, _)| roles)
    }

    #[test]
    fn templates_set_models_and_reviewers_and_bad_files_are_errors() {
        let team = roles(
            r#"{"author":{"provider":"claude","model":"opus","effort":"high"},
                "implementer":{"model":"medium"},
                "reviewers":[{"name":"Architecture","model":"big"},
                             {"name":"Docs","provider":"claude","model":"haiku","instructions":"Check wording."}]}"#,
        )
        .unwrap();
        assert_eq!(team.author.model.as_deref(), Some("opus"));
        assert_eq!(team.planner, team.author);
        assert_eq!(team.implementer.model.as_deref(), Some("medium"));
        assert_eq!(team.reviewers[0].perspective, Perspective::Architecture);
        assert_eq!(
            team.reviewers[1].perspective,
            Perspective::Custom("Docs".into())
        );
        assert_eq!(roles("{}").unwrap(), Roles::default());
        for bad in [
            r#"{"reviewers":[]}"#,
            r#"{"reviewers":[{"name":"Docs"}]}"#,
            r#"{"reviewers":[{"name":"readiness"},{"name":"Implementation readiness"}]}"#,
            r#"{"reviewers":[{"name":"D","instructions":"x"},{"name":"d","instructions":"x"}]}"#,
            r#"{"author":{"model":"--dangerously-x"}}"#,
            r#"{"author":{"effort":"x\" evil=\"1"}}"#,
            r#"{"author":{"provider":"other"}}"#,
            r#"{"author":{"typo":"x"}}"#,
            r#"{"author":{"template":"missing"}}"#,
            r#"{"templates":{"a":{"template":"b"}}}"#,
        ] {
            assert!(roles(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn global_templates_and_jobs_are_shared_and_the_project_wins() {
        let global = parse(
            r#"{"templates":{"opus":{"provider":"claude","model":"opus"},
                             "luna":{"provider":"codex","model":"luna","effort":"high"}},
                "author":{"template":"opus"},
                "jobs":[{"name":"Edge cases","template":"opus","instructions":"Find edge cases."}]}"#,
        )
        .unwrap();
        let local = parse(
            r#"{"templates":{"luna":{"provider":"codex","model":"luna-2"}},
                "reviewers":[{"name":"Architecture","template":"luna","effort":"low"}]}"#,
        )
        .unwrap();
        let (team, library) = build(global, local).unwrap();
        assert_eq!(team.author.model.as_deref(), Some("opus"));
        assert_eq!(team.author.template.as_deref(), Some("opus"));
        assert_eq!(team.planner, team.author);
        // The project's template replaced the global one; the role's own effort wins.
        assert_eq!(team.reviewers[0].role.model.as_deref(), Some("luna-2"));
        assert_eq!(team.reviewers[0].role.effort.as_deref(), Some("low"));
        let names: Vec<_> = library.templates.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["luna", "opus"]);
        let jobs: Vec<_> = library.jobs.iter().map(|j| j.perspective.title()).collect();
        assert_eq!(
            jobs,
            [
                "Architecture",
                "Requirements and clarity",
                "Implementation readiness",
                "Edge cases"
            ]
        );
        assert_eq!(library.jobs[3].role.model.as_deref(), Some("opus"));
    }
}
