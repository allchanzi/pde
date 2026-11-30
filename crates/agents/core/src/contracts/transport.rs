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
/// Version of this protocol; a client and a supervisor that differ do not talk.
pub const PROTOCOL: u32 = 1;
#[derive(Debug, Serialize, Deserialize)]
pub enum Control {
    /// First message on a socket connection.
    Hello {
        protocol: u32,
    },
    Start(Launch),
    Input(Vec<u8>),
    Resize(u16, u16),
    Stop,
}
#[derive(Debug, Serialize, Deserialize)]
pub enum Event {
    /// Answer to `Hello`; `pid` is the agent's once it runs.
    Welcome {
        protocol: u32,
        version: String,
        pid: Option<u32>,
    },
    /// Sent to a client that attaches to a running session: bytes that redraw the current screen.
    Snapshot {
        rows: u16,
        cols: u16,
        screen: Vec<u8>,
    },
    Started(u32),
    Output(Vec<u8>),
    /// The PTY size changed: the client that acted last decides it.
    Size(u16, u16),
    /// How many clients are attached, after one attaches or leaves.
    Clients(usize),
    /// A datagram from the provider's hooks, unchecked; attaching clients get the recent ones first.
    Observed(Vec<u8>),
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
