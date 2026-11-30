//! Registry write actions: pull one version/tag with Docker or Podman into an
//! explicitly shown image store, registry login through the engine, and
//! deleting one GHCR version or one GitLab tag after a scope check.
use std::sync::Arc;

use crate::shared::action::{
    Action, Builder, Ctx, Executor, Field, OpHandle, Outcome, Refresh, Spec, Style, Values,
};
use crate::shared::cli::{self, CliError};
use crate::shared::doc::{TextLine, Tone};
use crate::shared::identity::{RepoRef, encode};
use crate::shared::system;

/// Whether `program` is on PATH, without running it.
fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

/// The registry host of an image reference (`ghcr.io/owner/name` → `ghcr.io`).
fn registry_host(image: &str) -> String {
    image.split('/').next().unwrap_or(image).to_owned()
}

fn login(image: &str) -> Action {
    let host = registry_host(image);
    let engine = if on_path("docker") {
        "docker"
    } else {
        "podman"
    };
    Action::handoff("Login to registry", engine, vec!["login".into(), host])
}

/// Where an image goes: the engine's real endpoint, or why it is unknown.
struct Engine {
    name: &'static str,
    target: Result<String, String>,
}

fn quiet(program: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn engines() -> Vec<Engine> {
    let mut found = Vec::new();
    if on_path("docker") {
        let target = if let Ok(host) = std::env::var("DOCKER_HOST") {
            Ok(format!("DOCKER_HOST {host}"))
        } else {
            match quiet("docker", &["context", "show"]) {
                Some(context) => quiet(
                    "docker",
                    &[
                        "context",
                        "inspect",
                        &context,
                        "--format",
                        "{{.Endpoints.docker.Host}}",
                    ],
                )
                .filter(|e| !e.is_empty())
                .map(|endpoint| format!("context {context} · {endpoint}"))
                .ok_or_else(|| format!("Docker context {context} has no readable endpoint")),
                None => Err("cannot determine the Docker context".into()),
            }
        };
        found.push(Engine {
            name: "docker",
            target,
        });
    }
    if on_path("podman") {
        let target = if let Ok(host) = std::env::var("CONTAINER_HOST") {
            Ok(format!("CONTAINER_HOST {host}"))
        } else {
            let default = quiet(
                "podman",
                &[
                    "system",
                    "connection",
                    "list",
                    "--format",
                    "{{.Name}} {{.URI}} {{.Default}}",
                ],
            )
            .and_then(|list| {
                list.lines()
                    .find(|l| l.ends_with(" true"))
                    .map(str::to_owned)
            });
            match default {
                Some(line) => {
                    let mut parts = line.split_whitespace();
                    Ok(format!(
                        "connection {} · {}",
                        parts.next().unwrap_or("?"),
                        parts.next().unwrap_or("?")
                    ))
                }
                None => quiet("podman", &["info", "--format", "{{.Store.GraphRoot}}"])
                    .filter(|r| !r.is_empty())
                    .map(|root| format!("local storage {root}"))
                    .ok_or_else(|| "cannot determine Podman storage".to_owned()),
            }
        };
        found.push(Engine {
            name: "podman",
            target,
        });
    }
    found
}

/// Actions of one GHCR version.
pub fn gh_version_actions(
    repo: &RepoRef,
    base: &str,
    package: &str,
    id: &str,
    image: &str,
) -> Vec<Action> {
    let fetch = gh_fetch(repo, base, package, id);
    vec![
        Action::form("Pull image", pull(image, fetch.clone())),
        Action::form(
            "Delete version",
            gh_delete(repo, base, package, id, image, fetch),
        ),
        login(image),
    ]
}

/// Actions of one GitLab tag.
pub fn gl_tag_actions(repo: &RepoRef, registry_id: u64, tag: &str, image: &str) -> Vec<Action> {
    let fetch = gl_fetch(repo, registry_id, tag);
    vec![
        Action::form("Pull image", pull(image, fetch.clone())),
        Action::form(
            "Delete tag",
            gl_delete(repo, registry_id, tag, image, fetch),
        ),
        login(image),
    ]
}

/// An image row without a chosen version: pull needs a version or tag first.
pub fn image_actions(image: &str) -> Vec<Action> {
    vec![
        Action::blocked(
            "Pull image",
            "open the image with Enter and choose a version or tag first; latest is never assumed",
        ),
        login(image),
    ]
}

/// Digest and tags of one version/tag, read fresh.
type Fetch = Arc<dyn Fn() -> Result<(String, Vec<String>), CliError> + Send + Sync>;

fn gh_fetch(repo: &RepoRef, base: &str, package: &str, id: &str) -> Fetch {
    let (repo, path) = (
        repo.clone(),
        format!(
            "{base}/packages/container/{}/versions/{id}",
            encode(package)
        ),
    );
    Arc::new(move || {
        let v = cli::api_json(repo.provider, &repo.host, &path)?;
        let tags = cli::path(&v, &["metadata", "container", "tags"])
            .as_array()
            .map(|t| {
                t.iter()
                    .filter_map(|t| t.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        Ok((cli::s(&v, "name").to_owned(), tags))
    })
}

fn gl_fetch(repo: &RepoRef, registry_id: u64, tag: &str) -> Fetch {
    let path = format!(
        "projects/{}/registry/repositories/{registry_id}/tags/{}",
        repo.gl_id(),
        encode(tag)
    );
    let (repo, tag) = (repo.clone(), tag.to_owned());
    Arc::new(move || {
        let v = cli::api_json(repo.provider, &repo.host, &path)?;
        Ok((cli::s(&v, "digest").to_owned(), vec![tag.clone()]))
    })
}

fn pull(image: &str, fetch: Fetch) -> Builder {
    let image = image.to_owned();
    Arc::new(move |ctx: &Ctx| {
        let found = engines();
        if found.is_empty() {
            return Err(CliError::Missing(
                "neither docker nor podman is installed; Copy pull command still works".into(),
            ));
        }
        let (digest, tags) = fetch()?;
        let mut references = Vec::new();
        if digest.starts_with("sha256:") {
            references.push(format!("{image}@{digest}"));
        }
        references.extend(tags.iter().map(|t| format!("{image}:{t} (Tag can change)")));
        if references.is_empty() {
            return Err(CliError::Unsupported(
                "this version has neither a digest nor a tag".into(),
            ));
        }
        let mut names: Vec<String> = found.iter().map(|e| e.name.to_owned()).collect();
        if let Some(preferred) = &ctx.engine
            && let Some(i) = names.iter().position(|n| n == preferred)
        {
            names.swap(0, i);
        }
        let mut summary: Vec<TextLine> = found
            .iter()
            .map(|e| match &e.target {
                Ok(target) => TextLine::new(format!("{} target: {target}", e.name)),
                Err(reason) => TextLine::tone(
                    format!("{} target unknown: {reason} — pull is blocked", e.name),
                    Tone::Bad,
                ),
            })
            .collect();
        summary.push(TextLine::tone(
            "The image goes to that engine's image store, not to the repository directory.",
            Tone::Muted,
        ));
        if system::over_ssh() {
            summary.push(TextLine::tone(
                "gtui runs over SSH: the image is stored on this machine's engine, not on your laptop.",
                Tone::Warn,
            ));
        }
        summary.push(TextLine::tone(
            "Digest pulls may not create a local tag. gtui does not start a container.",
            Tone::Muted,
        ));
        let targets: Vec<(String, Result<String, String>)> = found
            .into_iter()
            .map(|e| (e.name.to_owned(), e.target))
            .collect();
        let execute: Executor =
            Arc::new(move |values: &Values, op| execute_pull(values, op, &targets));
        Ok(Spec::new(
            format!("Pull image · {image}"),
            Style::Confirm,
            "Pull",
            execute,
        )
        .target(format!("Target image: {image}"))
        .summary(summary)
        .field(Field::choice("engine", "Engine", names.clone(), &names[0]))
        .field(Field::choice(
            "reference",
            "Reference",
            references.clone(),
            &references[0],
        ))
        .field(Field::choice(
            "platform",
            "Platform",
            [
                "Default (engine's choice)",
                "linux/amd64",
                "linux/arm64",
                "linux/arm/v7",
            ]
            .map(String::from)
            .to_vec(),
            "Default (engine's choice)",
        ))
        .refresh(Refresh::Nothing)
        .background()
        .activity(format!("Pulling {image}")))
    })
}

fn execute_pull(
    values: &Values,
    op: &OpHandle,
    targets: &[(String, Result<String, String>)],
) -> Result<Outcome, CliError> {
    let engine = values.get("engine").to_owned();
    match targets.iter().find(|(n, _)| *n == engine).map(|(_, t)| t) {
        Some(Ok(target)) => op.log(&format!("Engine {engine} · {target}")),
        Some(Err(reason)) => return Ok(Outcome::failed(format!("Pull blocked: {reason}"))),
        None => return Ok(Outcome::failed(format!("{engine} is not available"))),
    }
    // The reference and platform are fixed from here on.
    let reference = values
        .get("reference")
        .trim_end_matches(" (Tag can change)")
        .to_owned();
    let platform = values.get("platform");
    let mut args: Vec<&str> = if engine == "docker" {
        vec!["image", "pull"]
    } else {
        vec!["pull"]
    };
    if !platform.starts_with("Default") {
        args.extend(["--platform", platform]);
    }
    args.push(&reference);
    let result = cli::stream(&engine, &args, None, op);
    let mut outcome = match result {
        Ok(output) => {
            let present =
                output.contains("Image is up to date") || output.contains("already present");
            let verify = cli::run(
                &engine,
                &["image", "inspect", &reference, "--format", "{{.Id}}"],
                "",
            );
            let stored = match verify {
                Ok(id) => format!(
                    " · verified in the image store ({})",
                    id.trim().chars().take(19).collect::<String>()
                ),
                Err(_) => " · could not verify it in the image store".to_owned(),
            };
            if present {
                Outcome::done(format!("Already present: {reference}{stored}"))
            } else {
                Outcome::done(format!("Downloaded {reference}{stored}"))
            }
        }
        Err(_) if op.is_cancelled() => Outcome::cancelled(
            "Pull cancelled; partial layers are not removed — check the engine before retrying",
        ),
        Err(error) => {
            let text = format!("{} {}", error.detail(), op.text()).to_lowercase();
            let reason = if text.contains("unauthorized")
                || text.contains("denied")
                || text.contains("authentication required")
            {
                "registry login required: Space Space → Login to registry"
            } else if text.contains("no space left") {
                "not enough disk space for the image"
            } else if text.contains("no matching manifest") || text.contains("platform") {
                "the image has no manifest for this platform"
            } else if text.contains("cannot connect")
                || text.contains("daemon")
                || text.contains("connection refused")
            {
                "the engine is not reachable"
            } else if text.contains("not found") || text.contains("manifest unknown") {
                "the reference was not found in the registry"
            } else {
                "see the output in Activity"
            };
            Outcome::failed(format!("Pull failed: {reason}"))
        }
    };
    outcome.engine = Some(engine);
    Ok(outcome)
}

fn delete_summary(
    image: &str,
    kind: &str,
    id: &str,
    digest: &str,
    tags: &[String],
) -> Vec<TextLine> {
    let mut lines = vec![
        TextLine::new(format!("Registry: {}", registry_host(image))),
        TextLine::new(format!("Image: {image}")),
        TextLine::new(format!("{kind}: {id}")),
        TextLine::new(format!(
            "Digest: {}",
            if digest.is_empty() { "UNKNOWN" } else { digest }
        )),
        TextLine::new(format!(
            "Tags affected: {}",
            if tags.is_empty() {
                "none (untagged)".into()
            } else {
                tags.join(", ")
            }
        )),
    ];
    lines.push(TextLine::tone(
        "Checked again right before deleting; the API has no atomic condition, so a concurrent change remains possible.",
        Tone::Muted,
    ));
    lines.push(TextLine::tone(
        "Storage is not freed immediately. There is no universal undo.",
        Tone::Muted,
    ));
    lines
}

fn gh_delete(
    repo: &RepoRef,
    base: &str,
    package: &str,
    id: &str,
    image: &str,
    fetch: Fetch,
) -> Builder {
    let (repo, base, package, id, image) = (
        repo.clone(),
        base.to_owned(),
        package.to_owned(),
        id.to_owned(),
        image.to_owned(),
    );
    Arc::new(move |ctx: &Ctx| {
        let (digest, tags) = fetch()?;
        let mut summary = delete_summary(&image, "Version ID", &id, &digest, &tags);
        summary.insert(
            0,
            TextLine::tone(
                format!(
                    "Delete version removes the whole version: all {} tags listed below.",
                    tags.len()
                ),
                Tone::Warn,
            ),
        );
        let reviewed = (digest.clone(), tags.clone());
        let fetch = fetch.clone();
        let r = repo.clone();
        let path = format!(
            "{base}/packages/container/{}/versions/{id}",
            encode(&package)
        );
        let version = id.clone();
        let execute: Executor = Arc::new(move |_, _| {
            if fetch()? != reviewed {
                return Ok(Outcome::conflict(
                    "The digest or tags changed since review; check again",
                ));
            }
            cli::api_delete(r.provider, &r.host, &path)?;
            Ok(match fetch() {
                Err(CliError::NotFound(_)) => Outcome::done(format!("Deleted version {version}")),
                Err(CliError::Timeout(_)) => Outcome::from_error(&CliError::Timeout(String::new())),
                _ => Outcome::pending(format!("Deletion requested for version {version}")),
            })
        });
        let mut spec = Spec::new(
            format!("Delete version {id}"),
            Style::Confirm,
            format!("Delete version {id}"),
            execute,
        )
        .target(format!("Target: {image} version {id}"))
        .target(format!(
            "Account: {}",
            ctx.me.as_deref().unwrap_or("UNKNOWN")
        ))
        .summary(summary)
        .refresh(Refresh::Both)
        .activity(format!("Deleting version {id} of {image}"));
        if tags.len() > 1 {
            spec = spec
                .field(Field::text("confirm", "Type the image name", ""))
                .typed(package.clone());
        }
        Ok(spec)
    })
}

fn gl_delete(repo: &RepoRef, registry_id: u64, tag: &str, image: &str, fetch: Fetch) -> Builder {
    let (repo, tag, image) = (repo.clone(), tag.to_owned(), image.to_owned());
    Arc::new(move |ctx: &Ctx| {
        let (digest, _) = fetch()?;
        let mut summary = delete_summary(&image, "Tag", &tag, &digest, std::slice::from_ref(&tag));
        summary.insert(
            0,
            TextLine::tone(
                "Delete tag removes only this tag, not the image repository or other tags.",
                Tone::Warn,
            ),
        );
        let fetch = fetch.clone();
        let r = repo.clone();
        let path = format!(
            "projects/{}/registry/repositories/{registry_id}/tags/{}",
            repo.gl_id(),
            encode(&tag)
        );
        let name = tag.clone();
        let execute: Executor = Arc::new(move |_, _| {
            if fetch()?.0 != digest {
                return Ok(Outcome::conflict(
                    "Tag moved to another digest since review; check again",
                ));
            }
            cli::api_delete(r.provider, &r.host, &path)?;
            Ok(match fetch() {
                Err(CliError::NotFound(_)) => Outcome::done(format!("Deleted tag {name}")),
                _ => Outcome::pending(format!("Deletion requested for tag {name}")),
            })
        });
        Ok(Spec::new(
            format!("Delete tag {tag}"),
            Style::Confirm,
            format!("Delete tag {tag}"),
            execute,
        )
        .target(format!("Target: {image}:{tag}"))
        .target(format!(
            "Account: {}",
            ctx.me.as_deref().unwrap_or("UNKNOWN")
        ))
        .summary(summary)
        .refresh(Refresh::Both)
        .activity(format!("Deleting tag {tag} of {image}")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_host_of_reference() {
        assert_eq!(registry_host("ghcr.io/team/payments/api"), "ghcr.io");
        assert_eq!(
            registry_host("registry.gitlab.example.com/platform/payments"),
            "registry.gitlab.example.com"
        );
    }
}
