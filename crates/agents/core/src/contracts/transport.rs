//! Existing supervisor JSON protocol; field names and variants remain stable.
use serde::{Deserialize, Serialize};
#[derive(Debug, Serialize, Deserialize)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: std::path::PathBuf,
    pub rows: u16,
    pub cols: u16,
    #[serde(default)]
    pub observation_socket: Option<std::path::PathBuf>,
}
#[derive(Debug, Serialize, Deserialize)]
pub enum Control {
    Start(Launch),
    Input(Vec<u8>),
    Resize(u16, u16),
    Stop,
}
#[derive(Debug, Serialize, Deserialize)]
pub enum Event {
    Started(u32),
    Output(Vec<u8>),
    End {
        code: Option<u32>,
        signal: Option<String>,
        stopped: bool,
        error: Option<String>,
    },
    Error(String),
}

/// Optional hook configuration prepared by observability before process startup.
#[derive(Default)]
pub struct LaunchAdditions {
    pub args: Vec<String>,
    pub socket: Option<std::path::PathBuf>,
}
