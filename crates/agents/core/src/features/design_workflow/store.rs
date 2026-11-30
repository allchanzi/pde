//! Project-keyed workflow store under FleetUI's state directory.
//!
//! Layout: `<state>/workflows/<project-key>/workflow.json` is the active
//! workflow; `<project-key>/<workflow-id>/` holds immutable revisions, frozen
//! review snapshots, job files and feedback exports. One FleetUI instance
//! holds `lock` while it may mutate the project's workflows.
use super::{
    digest::sha256,
    model::{SCHEMA_VERSION, Workflow},
};
use std::{
    fs::{self, File, OpenOptions},
    io::Read,
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
};

pub type Result<T> = std::result::Result<T, String>;

pub const MAX_DOCUMENT: u64 = 512 * 1024;
pub const MAX_EVIDENCE_FILE: u64 = 256 * 1024;
pub const MAX_EVIDENCE_TOTAL: u64 = 1024 * 1024;
pub const MAX_BRIEF: usize = 64 * 1024;
const MAX_STORE: u64 = 16 * 1024 * 1024;

pub struct Store {
    root: PathBuf,
    project: PathBuf,
    _lock: File,
}

fn private_dir(path: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|e| format!("Cannot create workflow store {}: {e}", path.display()))?;
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    // SAFETY: geteuid has no preconditions.
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(format!(
            "Workflow store {} must be a directory owned by you with mode 0700.",
            path.display()
        ));
    }
    Ok(())
}

/// `contracts::atomic_write` with the store's error text.
pub fn atomic_write(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    crate::contracts::atomic_write(path, bytes, mode)
        .map_err(|error| format!("Could not save {}: {error}", path.display()))
}

/// Read at most `limit` bytes; larger files are an explicit error.
pub fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file = File::open(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    if bytes.len() as u64 > limit {
        return Err(format!(
            "{} is larger than {} KiB.",
            path.display(),
            limit / 1024
        ));
    }
    Ok(bytes)
}

pub fn utf8(path: &str, bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes).map_err(|_| format!("{path} is not valid UTF-8 text."))
}

/// Resolve a user path inside the project. Existing paths are canonicalized,
/// so symlinks cannot escape; new paths must have no `..` and an in-project parent.
pub fn resolve(project: &Path, input: &str) -> Result<(PathBuf, String)> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Enter a path.".into());
    }
    if input.chars().any(char::is_control) {
        return Err("Paths cannot contain control characters.".into());
    }
    let candidate = if Path::new(input).is_absolute() {
        PathBuf::from(input)
    } else {
        project.join(input)
    };
    // symlink_metadata, not exists(): a dangling symlink must be resolved (and rejected),
    // never treated as a new file, or a write would follow it outside the project.
    let resolved = if candidate.symlink_metadata().is_ok() {
        candidate
            .canonicalize()
            .map_err(|e| format!("Cannot resolve {input}: {e}"))?
    } else {
        if candidate
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(format!(
                "{input} may point outside the project: `..` is not allowed in new paths."
            ));
        }
        let mut existing = candidate.parent().map(Path::to_path_buf);
        while let Some(path) = existing.clone() {
            if path.symlink_metadata().is_ok() {
                break;
            }
            existing = path.parent().map(Path::to_path_buf);
        }
        let base = existing
            .ok_or_else(|| format!("{input} has no existing parent directory."))?
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if !base.starts_with(project) {
            return Err(format!("{input} is outside the project."));
        }
        candidate
    };
    if !resolved.starts_with(project) {
        return Err(format!(
            "{input} is outside the project {}.",
            project.display()
        ));
    }
    let relative = resolved
        .strip_prefix(project)
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .into_owned();
    if relative.is_empty() {
        return Err(format!("{input} is the project directory, not a file."));
    }
    Ok((resolved, relative))
}

/// Safe file-name segment derived from free text.
pub fn safe_name(text: &str) -> String {
    let mut name = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            name.push(ch.to_ascii_lowercase());
        } else if !name.ends_with('-') && !name.is_empty() {
            name.push('-');
        }
        if name.len() >= 48 {
            break;
        }
    }
    let name = name.trim_matches('-').to_owned();
    if name.is_empty() {
        "design".into()
    } else {
        name
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

impl Store {
    /// Open and lock the project's store. A second FleetUI gets an explicit error.
    pub fn open(state: &Path, project: &Path) -> Result<Self> {
        let project = project
            .canonicalize()
            .map_err(|e| format!("Cannot open project {}: {e}", project.display()))?;
        let key = sha256(project.as_os_str().as_encoded_bytes());
        let root = state.join("workflows").join(&key[..24]);
        private_dir(&state.join("workflows"))?;
        private_dir(&root)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(root.join("lock"))
            .map_err(|e| format!("Cannot open the workflow lock: {e}"))?;
        // SAFETY: flock borrows a valid descriptor owned by `lock`.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(
                "This project's design workflow is open in another FleetUI. Close it there, then try again."
                    .into(),
            );
        }
        Ok(Self {
            root,
            project,
            _lock: lock,
        })
    }
    pub fn project(&self) -> &Path {
        &self.project
    }
    fn active_path(&self) -> PathBuf {
        self.root.join("workflow.json")
    }
    pub fn workflow_dir(&self, id: &str) -> Result<PathBuf> {
        if !valid_id(id) {
            return Err("Invalid workflow ID in store.".into());
        }
        let path = self.root.join(id);
        private_dir(&path)?;
        Ok(path)
    }
    /// Load the active workflow. Corrupt or newer data is an error, never replaced silently.
    pub fn load(&self) -> Result<Option<Workflow>> {
        let path = self.active_path();
        if !path.exists() {
            return Ok(None);
        }
        let bytes = read_bounded(&path, MAX_STORE)?;
        let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| {
            format!(
                "The saved workflow {} is unreadable ({e}). It was left unchanged; New brief archives it.",
                path.display()
            )
        })?;
        let version = value
            .get("schema_version")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        if version > u64::from(SCHEMA_VERSION) {
            return Err(format!(
                "The saved workflow uses schema {version}; this FleetUI supports {SCHEMA_VERSION}. Update FleetUI. The file was left unchanged."
            ));
        }
        if version != u64::from(SCHEMA_VERSION) {
            return Err(format!(
                "The saved workflow has unsupported schema {version}. It was left unchanged."
            ));
        }
        let workflow: Workflow = serde_json::from_value(value)
            .map_err(|e| format!("The saved workflow is invalid ({e}). It was left unchanged."))?;
        if !valid_id(&workflow.id) || Path::new(&workflow.project) != self.project {
            return Err(
                "The saved workflow belongs to another project or has an invalid ID.".into(),
            );
        }
        Ok(Some(workflow))
    }
    pub fn save(&self, workflow: &Workflow) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(workflow).map_err(|e| e.to_string())?;
        atomic_write(&self.active_path(), &bytes, 0o600)
    }
    /// Move the active workflow file aside (kept, never deleted).
    pub fn archive_active(&self) -> Result<()> {
        let path = self.active_path();
        if !path.exists() {
            return Ok(());
        }
        let archive = self.root.join("archive");
        private_dir(&archive)?;
        let target = archive.join(format!(
            "{}-{}.json",
            crate::contracts::now(),
            crate::contracts::new_id().map_err(|e| e.to_string())?
        ));
        fs::rename(&path, &target).map_err(|e| format!("Could not archive the workflow: {e}"))
    }
    fn revision_path(&self, workflow: &str, number: u32) -> Result<PathBuf> {
        let dir = self.workflow_dir(workflow)?.join("revisions");
        private_dir(&dir)?;
        Ok(dir.join(format!("v{number}.md")))
    }
    /// Revisions are immutable: an existing file must already hold the same bytes.
    pub fn put_revision(&self, workflow: &str, number: u32, bytes: &[u8]) -> Result<()> {
        let path = self.revision_path(workflow, number)?;
        if path.exists() {
            let existing = read_bounded(&path, MAX_DOCUMENT)?;
            return if existing == bytes {
                Ok(())
            } else {
                Err(format!(
                    "Revision v{number} already exists with different content."
                ))
            };
        }
        atomic_write(&path, bytes, 0o600)
    }
    pub fn revision(&self, workflow: &str, number: u32) -> Result<String> {
        let path = self.revision_path(workflow, number)?;
        utf8(&format!("v{number}"), read_bounded(&path, MAX_DOCUMENT)?)
    }
    /// A directory for a frozen review snapshot, away from workflow.json and
    /// any provider conversation store.
    pub fn snapshot_dir(&self, workflow: &str, snapshot: &str) -> Result<PathBuf> {
        if !valid_id(snapshot) {
            return Err("Invalid snapshot ID.".into());
        }
        let dir = self
            .workflow_dir(workflow)?
            .join("snapshots")
            .join(snapshot);
        private_dir(&dir)?;
        Ok(dir)
    }
    /// Parent of the git worktrees of implementation tasks.
    pub fn worktrees_dir(&self, workflow: &str) -> Result<PathBuf> {
        let dir = self.workflow_dir(workflow)?.join("worktrees");
        private_dir(&dir)?;
        Ok(dir)
    }
    pub fn job_dir(&self, workflow: &str, job: &str) -> Result<PathBuf> {
        if !valid_id(job) {
            return Err("Invalid job ID.".into());
        }
        let dir = self.workflow_dir(workflow)?.join("jobs").join(job);
        private_dir(&dir)?;
        Ok(dir)
    }
    pub fn feedback_path(&self, workflow: &str, id: &str) -> Result<PathBuf> {
        if !valid_id(id) {
            return Err("Invalid feedback ID.".into());
        }
        let dir = self.workflow_dir(workflow)?.join("feedback");
        private_dir(&dir)?;
        Ok(dir.join(format!("{id}.md")))
    }
    pub fn handoff_path(&self, workflow: &str, id: &str) -> Result<PathBuf> {
        if !valid_id(id) {
            return Err("Invalid handoff ID.".into());
        }
        let dir = self.workflow_dir(workflow)?.join("handoffs");
        private_dir(&dir)?;
        Ok(dir.join(format!("{id}.md")))
    }
}

#[cfg(any(test, feature = "test-support"))]
pub struct Temp(pub PathBuf);
#[cfg(any(test, feature = "test-support"))]
impl Temp {
    pub fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "fleetui-{name}-{}",
            crate::contracts::new_id().unwrap()
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}
#[cfg(any(test, feature = "test-support"))]
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.0, std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_project_and_symlinks_cannot_escape() {
        let project = Temp::new("project");
        fs::create_dir(project.0.join("docs")).unwrap();
        fs::write(project.0.join("docs/a.md"), "x").unwrap();
        std::os::unix::fs::symlink("/etc/passwd", project.0.join("link")).unwrap();
        let outside = Temp::new("outside");
        std::os::unix::fs::symlink(outside.0.join("missing.md"), project.0.join("dangling"))
            .unwrap();
        std::os::unix::fs::symlink(outside.0.join("missing"), project.0.join("dangling-dir"))
            .unwrap();
        assert_eq!(resolve(&project.0, "docs/a.md").unwrap().1, "docs/a.md");
        assert_eq!(
            resolve(&project.0, "docs/design/new.md").unwrap().1,
            "docs/design/new.md"
        );
        assert!(resolve(&project.0, "../x.md").is_err());
        assert!(resolve(&project.0, "/etc/passwd").is_err());
        assert!(resolve(&project.0, "link").is_err());
        assert!(resolve(&project.0, "dangling").is_err());
        assert!(resolve(&project.0, "dangling-dir/new.md").is_err());
        assert!(resolve(&project.0, "").is_err());
        assert_eq!(safe_name("Auth: token renewal!"), "auth-token-renewal");
    }

    #[test]
    fn lock_schema_and_corruption_are_explicit_and_preserve_the_file() {
        let state = Temp::new("state");
        let project = Temp::new("project");
        let store = Store::open(&state.0, &project.0).unwrap();
        assert!(
            Store::open(&state.0, &project.0)
                .err()
                .unwrap()
                .contains("another FleetUI")
        );
        assert_eq!(store.load().unwrap(), None);
        let path = store.active_path();
        fs::write(&path, b"{not json").unwrap();
        assert!(store.load().unwrap_err().contains("unreadable"));
        assert_eq!(fs::read(&path).unwrap(), b"{not json");
        fs::write(&path, br#"{"schema_version": 99}"#).unwrap();
        assert!(store.load().unwrap_err().contains("schema 99"));
        assert_eq!(fs::read(&path).unwrap(), br#"{"schema_version": 99}"#);
        let meta = fs::metadata(path.parent().unwrap()).unwrap();
        assert_eq!(meta.mode() & 0o777, 0o700);
        store.put_revision("w-1", 1, b"one").unwrap();
        store.put_revision("w-1", 1, b"one").unwrap();
        assert!(store.put_revision("w-1", 1, b"two").is_err());
        assert_eq!(store.revision("w-1", 1).unwrap(), "one");
        drop(store);
        assert!(Store::open(&state.0, &project.0).is_ok());
    }

    #[test]
    fn failed_write_keeps_the_last_valid_record() {
        let directory = Temp::new("atomic");
        let path = directory.0.join("record.json");
        atomic_write(&path, b"valid", 0o600).unwrap();
        fs::set_permissions(
            &directory.0,
            std::os::unix::fs::PermissionsExt::from_mode(0o500),
        )
        .unwrap();
        // Root may bypass permissions; only assert when the write is refused.
        if atomic_write(&path, b"broken", 0o600).is_err() {
            assert_eq!(fs::read(&path).unwrap(), b"valid");
        }
        fs::set_permissions(
            &directory.0,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
    }
}
