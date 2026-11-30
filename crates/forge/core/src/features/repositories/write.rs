//! Write actions of repositories: create (with an optional, separately tracked
//! clone), clone into an empty path, and edit a few settings.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};

use crate::shared::action::{
    Action, Builder, Ctx, Executor, Field, Outcome, Refresh, Reviewer, Spec, Style, Values,
    check_target,
};
use crate::shared::cli::{self, CliError};
use crate::shared::doc::{TextLine, Tone};
use crate::shared::identity::{HostRef, Provider, RepoRef, encode};

pub const CREATE: &str = "New repository";

pub fn object_actions(repo: &RepoRef) -> Vec<Action> {
    vec![
        Action::form("Edit settings", settings(repo)),
        Action::form("Clone", clone_action(repo)),
    ]
}

pub fn view_actions() -> Vec<Action> {
    vec![Action::form(CREATE, create())]
}

fn expand(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(rest),
        None => PathBuf::from(path),
    }
}

fn run_clone(repo: &RepoRef, path: &Path, op: &crate::shared::action::OpHandle) -> Outcome {
    if let Err(reason) = check_target(path) {
        return Outcome::failed(reason);
    }
    let target = path.display().to_string();
    let result = match repo.provider {
        Provider::GitHub => {
            cli::stream("gh", &["repo", "clone", &repo.web_url(), &target], None, op)
        }
        Provider::GitLab => cli::stream(
            "glab",
            &["repo", "clone", &repo.web_url(), &target],
            None,
            op,
        ),
    };
    match result {
        Ok(_) => {
            let mut outcome = Outcome::done(format!("Cloned {} into {target}", repo.full()));
            outcome.local_path = Some((repo.clone(), target));
            outcome
        }
        Err(_) if op.is_cancelled() => Outcome::cancelled(format!(
            "Clone cancelled; {target} may hold a partial clone — inspect or remove it yourself"
        )),
        Err(error) => Outcome::failed(format!("Clone failed: {error}")),
    }
}

fn clone_action(repo: &RepoRef) -> Builder {
    let repo = repo.clone();
    Arc::new(move |ctx: &Ctx| {
        let default = Path::new(&ctx.cwd).join(repo.path.rsplit('/').next().unwrap_or("repo"));
        let r = repo.clone();
        let execute: Executor = Arc::new(move |values: &Values, op| {
            Ok(run_clone(&r, &expand(&values.trimmed("path")), op))
        });
        Ok(Spec::new(
            format!("Clone {}", repo.full()),
            Style::Confirm,
            "Clone",
            execute,
        )
        .target(format!("Target: {}", repo.full()))
        .summary(vec![TextLine::tone(
            "The path must not exist or must be an empty directory.",
            Tone::Muted,
        )])
        .field(Field::info("URL", repo.web_url()))
        .field(Field::text("path", "Local path", &default.display().to_string()).required())
        .refresh(Refresh::Repos)
        .background()
        .activity(format!("Cloning {}", repo.full())))
    })
}

fn create() -> Builder {
    Arc::new(move |ctx: &Ctx| {
        if ctx.hosts.is_empty() {
            return Err(CliError::Missing(
                "no host with an installed gh or glab".into(),
            ));
        }
        let host_names: Vec<String> = ctx
            .hosts
            .iter()
            .map(|(h, _)| format!("{} / {}", h.provider.name(), h.host))
            .collect();
        let me = ctx
            .hosts
            .first()
            .and_then(|(_, login)| login.clone())
            .unwrap_or_default();
        let hosts = ctx.hosts.clone();
        let host_of = move |values: &Values| -> Option<(HostRef, Option<String>)> {
            hosts
                .iter()
                .find(|(h, _)| format!("{} / {}", h.provider.name(), h.host) == values.get("host"))
                .cloned()
        };
        let host_review = host_of.clone();
        let review: Reviewer = Arc::new(move |values: &Values| {
            let (host, _) = host_review(values).ok_or("Choose a host")?;
            let owner = values.trimmed("owner");
            let name = values.trimmed("name");
            if owner.is_empty() || name.contains('/') || name.contains(' ') {
                return Err("Owner is required; the name has no spaces or slashes".into());
            }
            let mut lines = vec![
                TextLine::tone(
                    format!("Remote: {}/{owner}/{name}", host.host),
                    Tone::Heading,
                ),
                TextLine::new(format!("Provider: {}", host.provider.name())),
                TextLine::new("Visibility: ")
                    .push(values.get("visibility").to_uppercase(), Tone::Accent),
                TextLine::new(format!(
                    "Initialize with README: {}",
                    if values.flag("readme") { "yes" } else { "no" }
                )),
                TextLine::new(format!("Description: {}", values.get("description"))),
            ];
            if values.flag("clone") {
                let path = expand(&values.trimmed("dir")).join(&name);
                check_target(&path)?;
                lines.push(TextLine::new(format!(
                    "Clone into: {} (a separate step)",
                    path.display()
                )));
            } else {
                lines.push(TextLine::tone("Not cloned", Tone::Muted));
            }
            Ok(lines)
        });
        let execute: Executor = Arc::new(move |values: &Values, op| {
            let (host, login) =
                host_of(values).ok_or_else(|| CliError::Other("no host chosen".into()))?;
            let owner = values.trimmed("owner");
            let name = values.trimmed("name");
            let visibility = values.get("visibility").to_lowercase();
            let repo = RepoRef::new(host.provider, host.host.clone(), &format!("{owner}/{name}"));
            match host.provider {
                Provider::GitHub => {
                    let full = format!("{owner}/{name}");
                    let flag = format!("--{visibility}");
                    let description = values.get("description").to_owned();
                    let mut args = vec![
                        "repo",
                        "create",
                        full.as_str(),
                        flag.as_str(),
                        "--description",
                        description.as_str(),
                    ];
                    if values.flag("readme") {
                        args.push("--add-readme");
                    }
                    // GH_HOST selects the host for `gh repo create`.
                    let out = std::process::Command::new("gh")
                        .args(&args)
                        .env("GH_HOST", &host.host)
                        .env("GH_PROMPT_DISABLED", "1")
                        .current_dir(cli::neutral_dir())
                        .output()
                        .map_err(|e| CliError::Other(format!("gh: {e}")))?;
                    if !out.status.success() {
                        let stderr = String::from_utf8_lossy(&out.stderr);
                        return Err(cli::classify("gh", &host.host, &stderr, ""));
                    }
                }
                Provider::GitLab => {
                    let namespace_id = if login.as_deref() == Some(owner.as_str()) {
                        None
                    } else {
                        let ns = cli::api_json(
                            host.provider,
                            &host.host,
                            &format!("namespaces/{}", encode(&owner)),
                        )?;
                        Some(
                            cli::num(&ns, "id")
                                .ok_or_else(|| CliError::NotFound(format!("namespace {owner}")))?,
                        )
                    };
                    let mut body = json!({
                        "name": name, "path": name, "visibility": visibility,
                        "description": values.get("description"),
                        "initialize_with_readme": values.flag("readme"),
                    });
                    if let Some(id) = namespace_id {
                        body["namespace_id"] = json!(id);
                    }
                    cli::api_write(host.provider, &host.host, "POST", "projects", &body)?;
                }
            }
            if !values.flag("clone") {
                return Ok(Outcome::done(format!("Created {}", repo.full())));
            }
            let path = expand(&values.trimmed("dir")).join(&name);
            let cloned = run_clone(&repo, &path, op);
            if cloned.local_path.is_some() {
                let mut outcome = Outcome::done(format!(
                    "Created {} · cloned into {}",
                    repo.full(),
                    path.display()
                ));
                outcome.local_path = cloned.local_path;
                Ok(outcome)
            } else {
                // The remote exists; only the clone failed. Retry clones only.
                let mut outcome = Outcome::failed(format!(
                    "Repository created · clone failed: {}",
                    cloned.message
                ));
                outcome.follow_up = Some(Action::form("Retry clone", clone_action(&repo)));
                Ok(outcome)
            }
        });
        Ok(
            Spec::new(CREATE, Style::Write, "Create repository", execute)
                .field(Field::choice(
                    "host",
                    "Host",
                    host_names.clone(),
                    &host_names[0],
                ))
                .field(Field::text("owner", "Owner / group", &me).required())
                .field(Field::text("name", "Name", "").required())
                .field(Field::choice(
                    "visibility",
                    "Visibility",
                    vec!["Private".into(), "Public".into(), "Internal".into()],
                    "Private",
                ))
                .field(Field::text("description", "Description", ""))
                .field(Field::toggle("readme", "Initialize with README", true))
                .field(Field::toggle("clone", "Clone after create", false))
                .field(Field::text("dir", "Clone into directory", &ctx.cwd))
                .review(review)
                .draft(format!("{}/new-repository", me))
                .refresh(Refresh::Repos)
                .activity("Creating repository"),
        )
    })
}

struct Settings {
    description: String,
    website: String,
    visibility: String,
    default_branch: String,
}

fn read_settings(repo: &RepoRef) -> Result<Settings, CliError> {
    let v = match repo.provider {
        Provider::GitHub => {
            cli::api_json(repo.provider, &repo.host, &format!("repos/{}", repo.path))?
        }
        Provider::GitLab => cli::api_json(
            repo.provider,
            &repo.host,
            &format!("projects/{}", repo.gl_id()),
        )?,
    };
    Ok(Settings {
        description: cli::s(&v, "description").into(),
        website: cli::s(&v, "homepage").into(),
        visibility: cli::s(&v, "visibility").to_owned(),
        default_branch: cli::s(&v, "default_branch").into(),
    })
}

fn settings(repo: &RepoRef) -> Builder {
    let repo = repo.clone();
    Arc::new(move |ctx: &Ctx| {
        let now = read_settings(&repo)?;
        let branches_path = match repo.provider {
            Provider::GitHub => format!("repos/{}/branches?per_page=100", repo.path),
            Provider::GitLab => {
                format!("projects/{}/repository/branches?per_page=100", repo.gl_id())
            }
        };
        let mut branches: Vec<String> =
            cli::array(cli::api_json(repo.provider, &repo.host, &branches_path)?)?
                .iter()
                .map(|b| cli::s(b, "name").to_owned())
                .collect();
        if !branches.contains(&now.default_branch) {
            branches.insert(0, now.default_branch.clone());
        }
        let visibilities: Vec<String> =
            ["private", "public", "internal"].map(String::from).to_vec();
        let website = Field::text("website", "Website", &now.website);
        let website = if repo.provider == Provider::GitLab {
            website.unsupported("not a GitLab project setting")
        } else {
            website
        };
        let old = (
            now.description.clone(),
            now.website.clone(),
            now.visibility.clone(),
            now.default_branch.clone(),
        );
        let review_old = old.clone();
        let review: Reviewer = Arc::new(move |values: &Values| {
            let mut lines = Vec::new();
            let pairs = [
                ("Description", &review_old.0, values.get("description")),
                ("Website", &review_old.1, values.get("website")),
                ("Visibility", &review_old.2, values.get("visibility")),
                ("Default branch", &review_old.3, values.get("branch")),
            ];
            for (name, old, new) in pairs {
                if old.as_str() != new && !(name == "Website" && new.is_empty() && old.is_empty()) {
                    lines.push(TextLine::tone(name, Tone::Heading));
                    lines.push(TextLine::tone(format!("- {old}"), Tone::Removed));
                    lines.push(TextLine::tone(format!("+ {new}"), Tone::Added));
                }
            }
            if values.get("visibility") != review_old.2 {
                lines.push(TextLine::tone(
                    "Changing visibility changes who can see code, issues and packages.",
                    Tone::Warn,
                ));
            }
            if values.get("branch") != review_old.3 {
                lines.push(TextLine::tone(
                    "Changing the default branch retargets new requests and clones.",
                    Tone::Warn,
                ));
            }
            if lines.is_empty() {
                return Err("Nothing changed".into());
            }
            lines.push(TextLine::tone(
                "Only the fields above are written.",
                Tone::Muted,
            ));
            Ok(lines)
        });
        let r = repo.clone();
        let execute: Executor = Arc::new(move |values: &Values, _| {
            let fresh = read_settings(&r)?;
            if (
                fresh.description,
                fresh.website,
                fresh.visibility,
                fresh.default_branch,
            ) != old
            {
                return Ok(Outcome::conflict(
                    "Settings changed remotely since you opened the form",
                ));
            }
            let mut change = serde_json::Map::new();
            let mut put = |key: &str, old: &str, new: &str| {
                if old != new {
                    change.insert(key.to_owned(), Value::String(new.to_owned()));
                }
            };
            put("description", &old.0, values.get("description"));
            if r.provider == Provider::GitHub {
                put("homepage", &old.1, values.get("website"));
            }
            put("visibility", &old.2, values.get("visibility"));
            put("default_branch", &old.3, values.get("branch"));
            let (method, endpoint) = match r.provider {
                Provider::GitHub => ("PATCH", format!("repos/{}", r.path)),
                Provider::GitLab => ("PUT", format!("projects/{}", r.gl_id())),
            };
            cli::api_write(
                r.provider,
                &r.host,
                method,
                &endpoint,
                &Value::Object(change),
            )?;
            Ok(Outcome::done(format!("Saved settings of {}", r.full())))
        });
        Ok(Spec::new(
            format!("Repository settings · {}", repo.full()),
            Style::Write,
            "Save settings",
            execute,
        )
        .target(format!("Target: {}", repo.full()))
        .target(format!(
            "Account: {}",
            ctx.me.as_deref().unwrap_or("UNKNOWN")
        ))
        .field(Field::text("description", "Description", &now.description))
        .field(website)
        .field(Field::choice(
            "visibility",
            "Visibility",
            visibilities,
            &now.visibility,
        ))
        .field(Field::choice(
            "branch",
            "Default branch",
            branches,
            &now.default_branch,
        ))
        .review(review)
        .refresh(Refresh::Repos)
        .activity(format!("Saving settings of {}", repo.full())))
    })
}
