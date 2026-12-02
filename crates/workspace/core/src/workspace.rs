use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::{process::ExternalCommand, root::home_dir};

#[derive(Debug, Deserialize)]
struct Registry {
    #[serde(default)]
    projects: Vec<Project>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Project {
    pub slug: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub layout_variant: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ProjectInspect {
    pub project: InspectProject,
    #[serde(default)]
    pub rows: Vec<WorkspaceRow>,
    #[serde(default)]
    pub sessions: Option<InspectSessions>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct InspectSessions {
    pub tmux: Vec<String>,
    pub zellij: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct InspectProject {
    pub name: String,
    pub slug: String,
    pub path: String,
    #[serde(default)]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub layout_variant: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct WorkspaceRow {
    pub kind: String,
    pub label: String,
    pub branch: Option<String>,
    pub path: String,
    pub session_name: String,
    #[serde(default)]
    pub tmux_active: bool,
    pub zellij_session_name: String,
    #[serde(default)]
    pub zellij_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRow {
    pub backend: SessionBackend,
    pub label: String,
    pub session: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionBackend {
    Tmux,
    Zellij,
}

pub fn active_project_sessions(detail: &ProjectInspect) -> Vec<SessionRow> {
    detail
        .rows
        .iter()
        .flat_map(|row| {
            [
                row.tmux_active.then(|| SessionRow {
                    backend: SessionBackend::Tmux,
                    label: row.label.clone(),
                    session: row.session_name.clone(),
                }),
                row.zellij_active.then(|| SessionRow {
                    backend: SessionBackend::Zellij,
                    label: row.label.clone(),
                    session: row.zellij_session_name.clone(),
                }),
            ]
            .into_iter()
            .flatten()
        })
        .collect()
}

pub fn load_global_sessions() -> Vec<SessionRow> {
    [
        list_sessions("tmux", &["list-sessions", "-F", "#S"], SessionBackend::Tmux),
        list_sessions(
            "zellij",
            &["list-sessions", "--short", "--no-formatting"],
            SessionBackend::Zellij,
        ),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn list_sessions(program: &str, args: &[&str], backend: SessionBackend) -> Vec<SessionRow> {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).to_string())
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|session| SessionRow {
            backend,
            label: session.to_string(),
            session: session.to_string(),
        })
        .collect()
}

pub fn load_projects() -> Result<Vec<Project>> {
    registry_file()
        .filter(|path| path.exists())
        .map(read_registry)
        .transpose()
        .map(|projects| projects.unwrap_or_default())
}

fn read_registry(path: PathBuf) -> Result<Vec<Project>> {
    fs::read_to_string(&path)
        .with_context(|| format!("failed to read {}", path.display()))
        .and_then(|raw| {
            serde_json::from_str::<Registry>(&raw)
                .with_context(|| format!("failed to parse {}", path.display()))
        })
        .map(|registry| sorted_projects(registry.projects))
}

fn sorted_projects(mut projects: Vec<Project>) -> Vec<Project> {
    projects.sort_by_key(|project| project.name.to_lowercase());
    projects
}

fn registry_file() -> Option<PathBuf> {
    Some(
        env::var_os("PDE_PROJECTS_FILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join(".config/pde/projects.json")),
    )
}

pub fn inspect_project(root: &Path, slug: &str) -> Result<ProjectInspect> {
    let output = Command::new(root.join("bin/core/pde/projects"))
        .args(["inspect", slug])
        .output()
        .with_context(|| format!("failed to inspect project {slug}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("failed to inspect project {slug}: {stderr}");
    }

    serde_json::from_slice(&output.stdout)
        .with_context(|| format!("invalid inspect JSON for {slug}"))
}

/// A tab of the project's session: its name and what runs in it (None: a login shell).
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Tab {
    pub name: String,
    pub argv: Option<Vec<String>>,
}

/// The project's session tabs, as `projects tabs` reads them from its layout.
pub fn project_tabs(root: &Path, slug: &str) -> Result<Vec<Tab>> {
    let output = Command::new(root.join("bin/core/pde/projects"))
        .args(["tabs", slug])
        .output()
        .with_context(|| format!("failed to read the tabs of {slug}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("failed to read the tabs of {slug}: {stderr}");
    }
    serde_json::from_slice(&output.stdout).with_context(|| format!("invalid tabs JSON for {slug}"))
}

pub fn inspect_sessions(sessions: &InspectSessions) -> Vec<SessionRow> {
    [
        (SessionBackend::Tmux, &sessions.tmux),
        (SessionBackend::Zellij, &sessions.zellij),
    ]
    .into_iter()
    .flat_map(|(backend, names)| {
        names.iter().map(move |session| SessionRow {
            backend,
            label: session.clone(),
            session: session.clone(),
        })
    })
    .collect()
}

pub fn find_project(slug: &str) -> Result<Project> {
    load_projects()?
        .into_iter()
        .find(|project| project.slug == slug)
        .with_context(|| format!("unknown project {slug}"))
}

pub fn find_session(name: &str) -> Option<SessionRow> {
    load_global_sessions()
        .into_iter()
        .find(|session| session.session == name)
}

pub fn update_command() -> ExternalCommand {
    ExternalCommand::PdeUpdate(vec![])
}

pub fn delete_project_command(slug: &str) -> ExternalCommand {
    ExternalCommand::Projects(vec!["delete".into(), slug.into(), "--yes".into()])
}

pub fn delete_worktree_command(slug: &str, branch: &str) -> ExternalCommand {
    ExternalCommand::Projects(vec![
        "open".into(),
        slug.into(),
        "--delete-worktree".into(),
        "-b".into(),
        branch.into(),
    ])
}

pub fn open_project_command(slug: &str, branch: Option<&str>) -> ExternalCommand {
    match branch {
        Some(branch) => {
            ExternalCommand::Projects(vec!["open".into(), slug.into(), "-b".into(), branch.into()])
        }
        None => ExternalCommand::Projects(vec!["open".into(), slug.into()]),
    }
}

pub fn attach_session_command(session: &SessionRow) -> ExternalCommand {
    match session.backend {
        SessionBackend::Tmux => ExternalCommand::Program {
            program: "tmux".into(),
            args: vec![
                "attach-session".into(),
                "-t".into(),
                session.session.clone(),
            ],
        },
        SessionBackend::Zellij => ExternalCommand::Program {
            program: "zellij".into(),
            args: vec!["attach".into(), session.session.clone()],
        },
    }
}

pub fn kill_session_command(session: &SessionRow) -> ExternalCommand {
    match session.backend {
        SessionBackend::Tmux => ExternalCommand::Program {
            program: "tmux".into(),
            args: vec!["kill-session".into(), "-t".into(), session.session.clone()],
        },
        SessionBackend::Zellij => ExternalCommand::Program {
            program: "zellij".into(),
            args: vec![
                "delete-session".into(),
                "--force".into(),
                session.session.clone(),
            ],
        },
    }
}
