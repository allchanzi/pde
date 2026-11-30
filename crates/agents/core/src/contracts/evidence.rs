//! Read-only evidence values. No sockets, workers, file handles or navigation.
use super::{mcp, provider::Provider};
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, path::PathBuf};
mod entities;
pub use entities::Entity;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Category {
    Mcp,
    Skills,
    Agents,
    Knowledge,
    Activity,
}
impl Category {
    pub const ALL: [Self; 5] = [
        Self::Mcp,
        Self::Skills,
        Self::Agents,
        Self::Knowledge,
        Self::Activity,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Self::Mcp => "MCP",
            Self::Skills => "Skills",
            Self::Agents => "Agents",
            Self::Knowledge => "Knowledge",
            Self::Activity => "Activity",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Evidence {
    Configured,
    Attempted,
    Observed,
    Failed,
    Unknown,
}
impl Evidence {
    pub fn label(self) -> &'static str {
        match self {
            Self::Configured => "CONFIGURED",
            Self::Attempted => "ATTEMPTED",
            Self::Observed => "OBSERVED",
            Self::Failed => "FAILED",
            Self::Unknown => "UNKNOWN",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Entry {
    pub category: Category,
    pub name: String,
    pub evidence: Evidence,
    pub detail: String,
    pub source: String,
    pub time: u64,
    pub agent: String,
}
#[derive(Default, Clone)]
pub struct Inventory {
    pub entries: Vec<Entry>,
    pub notes: Vec<String>,
    pub mappings: Vec<Mapping>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    pub name: String,
    pub tool: String,
    pub kind: String,
    #[serde(default)]
    pub resource_type: String,
}

/// Bounded hook metadata and communication previews; never emits approval decisions.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookEvent {
    pub session: String,
    pub event: String,
    pub tool: String,
    pub skill: String,
    pub agent: String,
    pub agent_type: String,
    pub call: String,
    #[serde(default)]
    pub parent_agent: String,
    #[serde(default)]
    pub target_agent: String,
    #[serde(default)]
    pub input: String,
    #[serde(default)]
    pub output: String,
    /// Claude `notification_type`; empty for every other event.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notice: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<mcp::Frame>,
}
#[derive(Clone, Serialize)]
pub struct TimelineEvent {
    pub sequence: u64,
    pub time: u64,
    pub provider: String,
    pub event: HookEvent,
}
impl TimelineEvent {
    pub fn summary(&self) -> String {
        if let Some(frame) = &self.event.mcp {
            return format!(
                "{:02}:{:02}:{:02} · {} → {} · {} · {}",
                (self.time / 3600) % 24,
                (self.time / 60) % 60,
                self.time % 60,
                self.event.agent,
                frame.server,
                frame.stage(),
                frame.method
            );
        }
        let action = self
            .event
            .tool
            .strip_prefix("mcp__")
            .map(|tool| tool.replace("__", " / "))
            .unwrap_or_else(|| {
                self.event
                    .tool
                    .strip_prefix("collaboration")
                    .unwrap_or(&self.event.tool)
                    .to_owned()
            });
        let action = if action.is_empty() {
            &self.event.event
        } else {
            &action
        };
        let status = match self.event.event.as_str() {
            "PreToolUse" => "requested",
            "PostToolUse" => "completed",
            "PostToolUseFailure" => "error",
            _ => "event",
        };
        format!(
            "{:02}:{:02}:{:02} · {} · {} · {}",
            (self.time / 3600) % 24,
            (self.time / 60) % 60,
            self.time % 60,
            self.event.agent,
            action,
            status
        )
    }
    pub fn wire(&self) -> Option<&mcp::Frame> {
        self.event.mcp.as_ref()
    }
    pub fn input(&self) -> &str {
        &self.event.input
    }
    pub fn output(&self) -> &str {
        &self.event.output
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRecord {
    pub id: String,
    pub name: String,
    pub parent: String,
    pub assignment: String,
    pub messages: Vec<(String, String)>,
    #[serde(default)]
    pub last_message_time: String,
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct Communication {
    pub observation_id: String,
    pub agent: String,
    pub tool: String,
    pub call: String,
    pub target: String,
    pub skill: String,
    pub input: String,
    pub output: String,
    pub status: &'static str,
    pub started: u64,
    pub finished: Option<u64>,
    pub categories: Vec<Category>,
}
impl Communication {
    pub fn matches(&self, event: &HookEvent) -> bool {
        !event.call.is_empty()
            && self.call == event.call
            && self.agent == event.agent
            && self.tool == event.tool
    }
}
/// Cloned only to overlay design-workflow jobs for display.
#[derive(Clone)]
pub struct Snapshot {
    pub entries: Vec<Entry>,
    pub activity: VecDeque<Entry>,
    pub communications: VecDeque<Communication>,
    pub timeline: VecDeque<TimelineEvent>,
    pub mcp_messages: VecDeque<mcp::Message>,
    pub agent_records: Vec<AgentRecord>,
    pub log_path: Option<PathBuf>,
    pub notes: Vec<String>,
    pub connected: bool,
    pub clipped: usize,
    pub inventory_pending: bool,
    pub mappings: Vec<Mapping>,
    pub provider: Provider,
    pub version: String,
    pub hooks_enabled: bool,
    pub attention: super::attention::Attention,
}
impl Snapshot {
    pub fn rows(&self, category: Category) -> Vec<&Entry> {
        if category == Category::Activity {
            self.activity.iter().rev().collect()
        } else {
            let mut entries = self
                .entries
                .iter()
                .filter(|e| e.category == category)
                .collect::<Vec<_>>();
            entries.sort_by_key(|e| {
                (
                    match e.evidence {
                        Evidence::Failed => 0,
                        Evidence::Observed => 1,
                        Evidence::Attempted => 2,
                        Evidence::Configured => 3,
                        Evidence::Unknown => 4,
                    },
                    std::cmp::Reverse(e.time),
                )
            });
            entries
        }
    }
    pub fn canonical_agent(&self, alias: &str) -> String {
        fn unique<'a>(
            mut records: impl Iterator<Item = &'a AgentRecord>,
        ) -> Option<&'a AgentRecord> {
            let record = records.next()?;
            records.next().is_none().then_some(record)
        }
        let record = self
            .agent_records
            .iter()
            .find(|record| record.id == alias)
            .or_else(|| {
                unique(
                    self.agent_records
                        .iter()
                        .filter(|record| record.name == alias),
                )
            })
            .or_else(|| {
                if alias.is_empty() || alias.contains('/') || alias == "main" {
                    return None;
                }
                unique(self.agent_records.iter().filter(|record| {
                    record.name.contains('/') && record.name.rsplit('/').next() == Some(alias)
                }))
            });
        record
            .map(|record| {
                if record.name == "main" {
                    "main".to_owned()
                } else {
                    record.id.clone()
                }
            })
            .unwrap_or_else(|| alias.to_owned())
    }

    pub fn communication(&self, event: &TimelineEvent) -> Option<&Communication> {
        self.communications
            .iter()
            .rev()
            .find(|call| call.matches(&event.event))
    }
    pub fn coverage(&self) -> String {
        let status = if self.connected {
            "Hook events observed (best effort)"
        } else if !self.hooks_enabled {
            "Inventory only; live hooks not enabled"
        } else {
            self.provider.client().waiting_for_hooks()
        };
        format!(
            "{} · {} · {}{}",
            self.provider.program(),
            self.version,
            status,
            if self.inventory_pending {
                " · inventory loading"
            } else {
                ""
            }
        )
    }
}
