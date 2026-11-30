use crate::Result;
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};
pub mod attention;
pub mod config;
pub mod evidence;
pub mod provider;
pub use evidence::*;
pub mod mcp;
pub mod sanitize;
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn new_id() -> Result<String> {
    // Random v4 UUID from /dev/urandom, which exists on Linux and macOS alike.
    let mut b = [0u8; 16];
    std::io::Read::read_exact(&mut fs::File::open("/dev/urandom")?, &mut b)?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    ))
}

/// Write via a private temporary file, fsync and rename, so readers see the
/// old or the new content and the last valid file survives any failure. The
/// rename replaces a symlink at `path` instead of following it.
pub fn atomic_write(path: &std::path::Path, bytes: &[u8], mode: u32) -> Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let parent = path.parent().ok_or("path has no parent")?;
    let name = path
        .file_name()
        .ok_or("path has no file name")?
        .to_string_lossy();
    let temporary = parent.join(format!(".{name}.{}.tmp", new_id()?));
    let result = (|| -> std::io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        fs::File::open(parent)?.sync_all()
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    Ok(())
}

/// Serializes tests that spawn child processes with tests whose inheritable
/// descriptors (for example openpty) must not leak into those children.
#[cfg(any(test, feature = "test-support"))]
pub fn process_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|error| error.into_inner())
}

pub fn clean(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect()
}
#[derive(Debug, PartialEq, Eq)]
pub enum MapAction {
    None,
    /// Open the recorded conversation of a non-main agent.
    Recorded(String),
    /// Go to the live conversation with the main agent (the assistant terminal).
    MainChat,
}

use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Idle,
    Starting,
    Running,
    Stopping,
    Exited,
    Failed,
    Cancelled,
    Interrupted,
}
impl State {
    pub fn active(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Stopping)
    }
    pub fn finish(stopped: bool, error: bool, success: bool) -> Self {
        if error {
            Self::Failed
        } else if stopped {
            Self::Cancelled
        } else if success {
            Self::Exited
        } else {
            Self::Failed
        }
    }
}

pub mod hook_socket;
pub mod screen;
pub mod transport;
pub mod workflow;

#[cfg(test)]
#[test]
fn new_id_is_a_random_v4_uuid() {
    let (a, b) = (new_id().unwrap(), new_id().unwrap());
    assert_ne!(a, b);
    let parts: Vec<&str> = a.split('-').collect();
    assert_eq!(
        parts.iter().map(|p| p.len()).collect::<Vec<_>>(),
        [8, 4, 4, 4, 12]
    );
    assert!(parts[2].starts_with('4') && "89ab".contains(&parts[3][..1]));
}
