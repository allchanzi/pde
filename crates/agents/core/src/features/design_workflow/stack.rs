//! Test stack for the QA phase: the project's compose file, with the services
//! this branch touched built from the checkout and the others pulled at the
//! versions the user chose. Needs Pants (`docker_image` targets) and Docker.
use super::{
    engine::{Effect, Engine},
    store::Result,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
};

/// Tag of the images built from the checkout.
const LOCAL_TAG: &str = "factory-local";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stack {
    /// Compose file, relative to the project.
    pub compose: String,
    /// `service=branch|tag|commit`, one per line.
    pub versions: String,
}

/// A `docker_image` target and its registry repository.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Target {
    pub address: String,
    pub repository: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Touched by the branch: built from the checkout.
    Checkout,
    /// Built from a temporary worktree at this commit.
    Commit(String),
    /// Pulled with this tag.
    Registry(String),
    /// Pulled as written (`repo:tag`, the version had a `:`).
    Image(String),
}

/// A version naming a whole image; git refs cannot contain `:`.
fn explicit(reference: &str) -> Option<Source> {
    reference
        .contains(':')
        .then(|| Source::Image(reference.to_owned()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    pub service: String,
    pub target: Target,
    pub source: Source,
    /// Defined in the compose file (its build, command and volumes are reset).
    pub in_compose: bool,
}

/// The directory a target builds, e.g. `a/b/api` for `a/b/api/docker:image`.
fn owner(address: &str) -> String {
    let dir = address.split(':').next().unwrap_or_default();
    Path::new(dir)
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn by_repository<'a>(service: &str, targets: &'a [Target]) -> Option<&'a Target> {
    let wanted = service.replace('-', "_");
    targets
        .iter()
        .find(|t| t.repository.rsplit('/').next() == Some(wanted.as_str()))
}

/// The target a compose service runs: the one whose directory its definition
/// names (`dir:run` command or a Dockerfile under it), else the one whose
/// repository is named like the service.
fn compose_target<'a>(service: &str, text: &str, targets: &'a [Target]) -> Option<&'a Target> {
    targets
        .iter()
        .filter(|t| {
            let o = owner(&t.address);
            !o.is_empty() && (text.contains(&format!("{o}/")) || text.contains(&format!("{o}:")))
        })
        .max_by_key(|t| owner(&t.address).len())
        .or_else(|| by_repository(service, targets))
}

fn valid_service(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Decide what runs where. `classify` turns a user's ref into a source.
pub fn plan(
    compose: &serde_yaml::Value,
    targets: &[Target],
    touched: &[String],
    versions: &str,
    classify: impl Fn(&str) -> Source,
) -> Result<Vec<Planned>> {
    let mut wanted = Vec::new();
    for line in versions.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Some((service, reference)) = line.split_once('=') else {
            return Err(format!("Write versions as service=ref, not `{line}`."));
        };
        let (service, reference) = (service.trim(), reference.trim());
        if !valid_service(service) || reference.is_empty() || reference.starts_with('-') {
            return Err(format!("Invalid version line `{line}`."));
        }
        wanted.push((service.to_owned(), reference.to_owned()));
    }
    let services = compose
        .get("services")
        .and_then(serde_yaml::Value::as_mapping)
        .ok_or("The compose file has no services.")?;
    let mut planned = Vec::new();
    for (name, definition) in services {
        let Some(name) = name.as_str() else { continue };
        let text = serde_yaml::to_string(definition).unwrap_or_default();
        let target = compose_target(name, &text, targets);
        let version = wanted.iter().find(|(s, _)| s == name);
        let source = match (target, version) {
            (_, Some((_, reference))) if explicit(reference).is_some() => {
                explicit(reference).unwrap()
            }
            (Some(t), _) if touched.contains(&t.address) => Source::Checkout,
            (Some(_), Some((_, reference))) => classify(reference),
            (None, Some(_)) => {
                return Err(format!("No docker_image target found for service {name}."));
            }
            _ => continue,
        };
        planned.push(Planned {
            service: name.to_owned(),
            target: target.cloned().unwrap_or_default(),
            source,
            in_compose: true,
        });
    }
    for (service, reference) in &wanted {
        if planned.iter().any(|p| &p.service == service) || services.contains_key(service.as_str())
        {
            continue;
        }
        if let Some(source) = explicit(reference) {
            planned.push(Planned {
                service: service.clone(),
                target: Target::default(),
                source,
                in_compose: false,
            });
            continue;
        }
        let target = by_repository(service, targets).ok_or(format!(
            "No docker_image target whose repository is named {}.",
            service.replace('-', "_")
        ))?;
        planned.push(Planned {
            service: service.clone(),
            target: target.clone(),
            source: if touched.contains(&target.address) {
                Source::Checkout
            } else {
                classify(reference)
            },
            in_compose: false,
        });
    }
    Ok(planned)
}

pub fn image(planned: &Planned) -> String {
    let tag = match &planned.source {
        Source::Image(image) => return image.clone(),
        Source::Checkout => LOCAL_TAG,
        Source::Commit(sha) | Source::Registry(sha) => sha,
    };
    format!("{}:{tag}", planned.target.repository)
}

/// Compose override: each planned service runs its image instead of the
/// project's build, command and source volumes.
pub fn render_override(planned: &[Planned]) -> String {
    let mut out = String::from("services:\n");
    for p in planned {
        // JSON strings are valid YAML scalars.
        out.push_str(&format!(
            "  {}:\n    image: {}\n    pull_policy: never\n",
            p.service,
            serde_json::to_string(&image(p)).unwrap()
        ));
        if p.in_compose {
            out.push_str(
                "    build: !reset null\n    command: !reset null\n    working_dir: !reset null\n    volumes: !reset []\n",
            );
        }
    }
    out
}

/// CI's image tag for a branch (GitLab's CI_COMMIT_REF_SLUG).
pub fn ref_slug(reference: &str) -> String {
    let slug: String = reference
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    slug.chars()
        .take(63)
        .collect::<String>()
        .trim_matches('-')
        .to_owned()
}

fn pairs(env: &[(String, String)]) -> Vec<(&str, &str)> {
    env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

struct Runner {
    log: File,
}
impl Runner {
    fn run(&self, cwd: &Path, program: &str, args: &[&str], env: &[(&str, &str)]) -> Result<()> {
        let output = self.log.try_clone().map_err(|e| e.to_string())?;
        let errors = self.log.try_clone().map_err(|e| e.to_string())?;
        let status = Command::new(program)
            .args(args)
            .envs(env.iter().copied())
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(output)
            .stderr(errors)
            .status()
            .map_err(|e| format!("Cannot run {program}: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("`{program} {}` failed ({status}).", args.join(" ")))
        }
    }
}

fn capture(cwd: &Path, program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Cannot run {program}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "`{program} {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Build, pull and start the stack; progress goes to `log`. Blocking.
pub fn up(project: &Path, stack: &Stack, dir: &Path, log: &Path) -> Result<String> {
    run_up(project, stack, dir, log).map_err(|e| format!("{e} Log: {}", log.display()))
}

/// Build args of a local `pants package`: `GIT_TAG`, and the GitLab CI
/// variables Dockerfiles commonly read, from git unless already set.
fn build_env(cwd: &Path, tag: &str) -> Vec<(String, String)> {
    let git = |args: &[&str]| capture(cwd, "git", args).unwrap_or_default();
    let sha = git(&["rev-parse", "HEAD"]);
    let branch = git(&["branch", "--show-current"]);
    let reference = if branch.is_empty() {
        sha.clone()
    } else {
        branch.clone()
    };
    let mut env = vec![("GIT_TAG".to_owned(), tag.to_owned())];
    for (name, value) in [
        ("CI_COMMIT_SHA", sha),
        ("CI_COMMIT_BRANCH", branch),
        ("CI_COMMIT_REF_NAME", reference),
        ("CI_COMMIT_TAG", String::new()),
    ] {
        if std::env::var_os(name).is_none() {
            env.push((name.to_owned(), value));
        }
    }
    env
}

fn run_up(project: &Path, stack: &Stack, dir: &Path, log: &Path) -> Result<String> {
    if !project.join("pants.toml").is_file() {
        return Err("The test stack needs a Pants project (pants.toml).".into());
    }
    let compose_path = project.join(&stack.compose);
    let compose: serde_yaml::Value = serde_yaml::from_str(
        &std::fs::read_to_string(&compose_path)
            .map_err(|e| format!("Cannot read {}: {e}", compose_path.display()))?,
    )
    .map_err(|e| format!("{}: {e}", stack.compose))?;
    let runner = Runner {
        log: File::create(log).map_err(|e| format!("Cannot write {}: {e}", log.display()))?,
    };
    let peek = capture(
        project,
        "pants",
        &["--filter-target-type=docker_image", "peek", "::"],
    )?;
    let peek: Vec<serde_json::Value> =
        serde_json::from_str(&peek).map_err(|e| format!("pants peek: {e}"))?;
    // shortcut: only targets named `image` (the CI ones); add a field to Stack if a
    // project names its registry images differently.
    let targets: Vec<Target> = peek
        .iter()
        .filter_map(|t| {
            Some(Target {
                address: t.get("address")?.as_str()?.to_owned(),
                repository: t.get("repository")?.as_str()?.to_owned(),
            })
        })
        .filter(|t| t.address.ends_with(":image"))
        .collect();
    let base = capture(project, "git", &["merge-base", "origin/HEAD", "HEAD"])?;
    let touched: Vec<String> = capture(
        project,
        "pants",
        &[
            &format!("--changed-since={base}"),
            "--changed-dependents=transitive",
            "--filter-target-type=docker_image",
            "list",
        ],
    )?
    .lines()
    .map(str::to_owned)
    .collect();
    let classify = |reference: &str| {
        let hex =
            (7..=40).contains(&reference.len()) && reference.chars().all(|c| c.is_ascii_hexdigit());
        let tag =
            capture(project, "git", &["tag", "--list", reference]).is_ok_and(|t| !t.is_empty());
        if hex && !tag {
            Source::Commit(reference.to_owned())
        } else if tag {
            Source::Registry(reference.to_owned())
        } else {
            Source::Registry(ref_slug(reference))
        }
    };
    let planned = plan(&compose, &targets, &touched, &stack.versions, classify)?;
    if planned.is_empty() {
        return Err("Nothing to start: no touched service and no versions given.".into());
    }
    // Local builds first: a missing registry login then fails after the slow part.
    let mut order: Vec<&Planned> = planned.iter().collect();
    order.sort_by_key(|p| matches!(p.source, Source::Registry(_) | Source::Image(_)));
    for p in order {
        match &p.source {
            Source::Checkout => runner.run(
                project,
                "pants",
                &["package", &p.target.address],
                &pairs(&build_env(project, LOCAL_TAG)),
            )?,
            Source::Commit(sha) => {
                let tree = dir.join(format!("src-{sha}"));
                let tree_arg = tree.to_string_lossy().into_owned();
                let _ = runner.run(
                    project,
                    "git",
                    &["worktree", "remove", "--force", &tree_arg],
                    &[],
                );
                runner.run(
                    project,
                    "git",
                    &["worktree", "add", "--detach", &tree_arg, sha],
                    &[],
                )?;
                let built = runner.run(
                    &tree,
                    "pants",
                    &["package", &p.target.address],
                    &pairs(&build_env(&tree, sha)),
                );
                let _ = runner.run(
                    project,
                    "git",
                    &["worktree", "remove", "--force", &tree_arg],
                    &[],
                );
                built?;
            }
            Source::Registry(_) | Source::Image(_) => {
                runner.run(project, "docker", &["pull", &image(p)], &[])?
            }
        }
    }
    let override_path = dir.join("compose.override.yml");
    std::fs::write(&override_path, render_override(&planned))
        .map_err(|e| format!("Cannot write {}: {e}", override_path.display()))?;
    let (compose_arg, override_arg) = (
        compose_path.to_string_lossy().into_owned(),
        override_path.to_string_lossy().into_owned(),
    );
    runner.run(
        project,
        "docker",
        &[
            "compose",
            "-f",
            &compose_arg,
            "-f",
            &override_arg,
            "up",
            "-d",
        ],
        &[],
    )?;
    Ok(planned
        .iter()
        .map(|p| format!("{} = {}", p.service, image(p)))
        .collect::<Vec<_>>()
        .join(", "))
}

impl Engine {
    pub fn set_stack(&mut self, stack: Stack) -> Result<()> {
        self.wf_mut()?.stack = stack;
        self.save()
    }
    /// The stack's working directory and log file.
    fn stack_paths(&self) -> Result<(PathBuf, PathBuf)> {
        let dir = self.store.workflow_dir(&self.wf()?.id)?.join("stack");
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
        let log = dir.join("stack.log");
        Ok((dir, log))
    }
    /// Run [`up`] in the foreground (CLI).
    pub fn stack_up(&mut self) -> Result<String> {
        let (dir, log) = self.stack_paths()?;
        up(self.store.project(), &self.wf()?.stack, &dir, &log)
    }
    /// Run [`up`] on a thread (TUI); [`Engine::poll_stack`] reports the end.
    /// Returns the log path.
    pub fn start_stack(&mut self) -> Result<String> {
        if self.stack_run.is_some() {
            return Err("The test stack is still starting.".into());
        }
        let (dir, log) = self.stack_paths()?;
        let (project, stack) = (self.store.project().to_path_buf(), self.wf()?.stack.clone());
        let (send, receive) = mpsc::channel();
        let shown = log.to_string_lossy().into_owned();
        std::thread::spawn(move || {
            let _ = send.send(up(&project, &stack, &dir, &log));
        });
        self.stack_run = Some(receive);
        Ok(shown)
    }
    pub fn poll_stack(&mut self) {
        let Some(result) = self.stack_run.as_ref().and_then(|r| r.try_recv().ok()) else {
            return;
        };
        self.stack_run = None;
        self.effects.push(Effect::Notify(match result {
            Ok(images) => format!("Test stack up: {images}."),
            Err(error) => format!("Test stack failed: {error}"),
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMPOSE: &str = r#"
services:
  auth:
    image: auth-dev:local
    build:
      context: ../..
      dockerfile: shared/deployable/auth/docker/Dockerfile
  gate-api:
    command: ["pants", "run", "projects/gate/deployable/api:run"]
    volumes: ["../..:/app"]
  web-api:
    command: ["pants", "run", "projects/web/deployable/api:run"]
  redis:
    image: redis:7
"#;

    fn targets() -> Vec<Target> {
        [
            (
                "shared/deployable/auth/docker:image",
                "registry.example/auth",
            ),
            (
                "projects/gate/deployable/api/docker:image",
                "registry.example/gate",
            ),
            (
                "projects/web/deployable/api/docker:image",
                "registry.example/web",
            ),
            (
                "projects/web/deployable/billing_api/docker:image",
                "registry.example/billing_api",
            ),
        ]
        .map(|(address, repository)| Target {
            address: address.into(),
            repository: repository.into(),
        })
        .to_vec()
    }

    #[test]
    fn touched_build_locally_versions_pull_and_unknown_services_need_a_repository() {
        let compose: serde_yaml::Value = serde_yaml::from_str(COMPOSE).unwrap();
        let touched = vec!["projects/gate/deployable/api/docker:image".to_owned()];
        let classify = |r: &str| {
            if r == "abc1234" {
                Source::Commit(r.into())
            } else {
                Source::Registry(ref_slug(r))
            }
        };
        let planned = plan(
            &compose,
            &targets(),
            &touched,
            "auth=Feature/X\nbilling-api=abc1234\ngate-api=main",
            classify,
        )
        .unwrap();
        let got: Vec<_> = planned
            .iter()
            .map(|p| (p.service.as_str(), image(p), p.in_compose))
            .collect();
        assert_eq!(
            got,
            [
                ("auth", "registry.example/auth:feature-x".into(), true),
                (
                    "gate-api",
                    "registry.example/gate:factory-local".into(),
                    true
                ),
                (
                    "billing-api",
                    "registry.example/billing_api:abc1234".into(),
                    false
                ),
            ]
        );
        let yaml = render_override(&planned);
        assert!(yaml.contains("  gate-api:\n    image: \"registry.example/gate:factory-local\"\n"));
        assert!(yaml.contains("    volumes: !reset []\n"));
        assert!(!yaml.contains("redis") && !yaml.contains("web-api"));
        assert!(serde_yaml::from_str::<serde_yaml::Value>(&yaml).is_ok());

        // A version with `:` is a whole image and wins, even over a touched target.
        let explicit = plan(
            &compose,
            &targets(),
            &touched,
            "gate-api=reg/gate-dev:v1\nextra=reg/extra:2",
            classify,
        )
        .unwrap();
        let got: Vec<_> = explicit
            .iter()
            .map(|p| (p.service.as_str(), image(p)))
            .collect();
        assert_eq!(
            got,
            [
                ("gate-api", "reg/gate-dev:v1".into()),
                ("extra", "reg/extra:2".into())
            ]
        );

        let error = plan(&compose, &targets(), &[], "nope=main", classify).unwrap_err();
        assert!(error.contains("nope"), "{error}");
        assert!(plan(&compose, &targets(), &[], "auth=--help", classify).is_err());
    }

    #[test]
    fn build_env_fills_ci_variables_from_git() {
        let env = build_env(Path::new(env!("CARGO_MANIFEST_DIR")), "t");
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("GIT_TAG"), Some("t"));
        if std::env::var_os("CI_COMMIT_SHA").is_none() {
            assert_eq!(get("CI_COMMIT_SHA").map(str::len), Some(40));
        }
    }

    #[test]
    fn ref_slug_matches_ci() {
        assert_eq!(ref_slug("Feature/ABC_12"), "feature-abc-12");
        assert_eq!(ref_slug("-x-"), "x");
    }
}
