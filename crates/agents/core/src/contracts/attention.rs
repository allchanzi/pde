//! Attention state derived only from explicit hook events; no screen reading.
//!
//! `Blocked` is strict: it is set only by events that mean the provider is
//! waiting for the user (permission request, permission/elicitation
//! notification). Anything else that proves progress clears it. Unknown or
//! missing events never make an agent look blocked, so automation can never
//! treat a guessed state as permission to type.
use super::HookEvent;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum AgentState {
    /// No lifecycle event received yet (hooks disabled, old CLI, or lost datagrams).
    #[default]
    Unknown,
    /// Finished and already viewed, or waiting for the next prompt.
    Idle,
    /// Turn finished and the user has not looked at it yet.
    Done,
    Working,
    /// Waiting for an approval, question, or other user decision.
    Blocked,
}
impl AgentState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "State unknown",
            Self::Idle => "Idle",
            Self::Done => "Done",
            Self::Working => "Working",
            Self::Blocked => "Needs you",
        }
    }
    pub fn badge(self) -> &'static str {
        match self {
            Self::Unknown => "?",
            Self::Idle => "○",
            Self::Done => "✓",
            Self::Working => "●",
            Self::Blocked => "!",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentAttention {
    pub state: AgentState,
    pub reason: String,
    pub since: u64,
}

/// Per-agent states keyed by the raw hook agent id (`main` for the session).
#[derive(Clone, Debug, Default)]
pub struct Attention {
    pub agents: BTreeMap<String, AgentAttention>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rollup {
    pub state: AgentState,
    pub agent: String,
    pub reason: String,
}

const WAITING_NOTICES: [&str; 4] = [
    "permission_prompt",
    "elicitation_dialog",
    "elicitation_url_dialog",
    "agent_needs_input",
];

impl Attention {
    pub fn get(&self, agent: &str) -> AgentState {
        self.agents.get(agent).map(|a| a.state).unwrap_or_default()
    }
    fn set(&mut self, agent: &str, state: AgentState, reason: String, time: u64) {
        let entry = self.agents.entry(agent.to_owned()).or_default();
        if entry.state != state {
            entry.since = time;
        }
        entry.state = state;
        entry.reason = reason;
    }
    /// Applies one validated hook event.
    pub fn apply(&mut self, event: &HookEvent, time: u64) {
        let agent = event.agent.as_str();
        let main = agent == "main";
        let current = self.get(agent);
        let tool = |prefix: &str| {
            if event.tool.is_empty() {
                prefix.to_owned()
            } else {
                format!("{prefix}: {}", event.tool)
            }
        };
        match event.event.as_str() {
            "SessionStart" if main => {
                self.set(agent, AgentState::Idle, "Session started".into(), time)
            }
            "SessionEnd" if main => {
                for other in self.agents.values_mut() {
                    other.state = AgentState::Unknown;
                }
                self.set(agent, AgentState::Unknown, "Session ended".into(), time);
            }
            "SubagentStart" => {
                self.set(agent, AgentState::Working, "Subagent started".into(), time)
            }
            "SubagentStop" => self.set(agent, AgentState::Idle, "Subagent finished".into(), time),
            "UserPromptSubmit" => {
                // A new prompt means every earlier question was answered.
                for other in self.agents.values_mut() {
                    if other.state == AgentState::Blocked {
                        other.state = AgentState::Working;
                    }
                }
                self.set(agent, AgentState::Working, "Prompt submitted".into(), time)
            }
            "PermissionRequest" => self.set(agent, AgentState::Blocked, tool("Approval"), time),
            "Notification" if WAITING_NOTICES.contains(&event.notice.as_str()) => {
                let reason = match event.notice.as_str() {
                    "permission_prompt" => "Waiting for approval",
                    "agent_needs_input" => "Waiting for input",
                    _ => "Question for you",
                };
                self.set(agent, AgentState::Blocked, reason.into(), time)
            }
            "Notification" => {}
            "Stop" | "StopFailure" | "Interrupt" => {
                let (state, reason) = match event.event.as_str() {
                    "Stop" if main => (AgentState::Done, "Turn finished"),
                    "StopFailure" if main => (AgentState::Done, "Turn stopped with an error"),
                    "Interrupt" => (AgentState::Idle, "Interrupted"),
                    _ => (AgentState::Idle, "Finished"),
                };
                if main {
                    // The main turn is over; nothing below it can still be waiting.
                    for (id, other) in &mut self.agents {
                        if id != "main" && other.state >= AgentState::Working {
                            other.state = AgentState::Idle;
                        }
                    }
                }
                self.set(agent, state, reason.into(), time)
            }
            "PreToolUse" | "PostToolUse" | "PostToolUseFailure" | "PermissionDenied"
            | "PreCompact" | "PostCompact" => {
                self.set(agent, AgentState::Working, tool("Running"), time)
            }
            _ => {
                if current == AgentState::Unknown && main {
                    self.set(agent, AgentState::Idle, "Events received".into(), time)
                }
            }
        }
    }
    /// The state that matters most: anything blocked, then working, then an
    /// unseen main turn. Finished subagents never ask for attention.
    pub fn rollup(&self) -> Rollup {
        let mut best = Rollup {
            state: self.get("main"),
            agent: "main".into(),
            reason: self
                .agents
                .get("main")
                .map(|a| a.reason.clone())
                .unwrap_or_default(),
        };
        for (id, agent) in &self.agents {
            let state = if id != "main" && agent.state == AgentState::Done {
                AgentState::Idle
            } else {
                agent.state
            };
            if state > best.state {
                best = Rollup {
                    state,
                    agent: id.clone(),
                    reason: agent.reason.clone(),
                };
            }
        }
        best
    }
    /// The user looked at the agent terminal: an unseen result becomes idle.
    pub fn mark_seen(&mut self) -> bool {
        let mut changed = false;
        for agent in self.agents.values_mut() {
            if agent.state == AgentState::Done {
                agent.state = AgentState::Idle;
                changed = true;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(name: &str, agent: &str, notice: &str) -> HookEvent {
        HookEvent {
            session: "s".into(),
            event: name.into(),
            tool: "Bash".into(),
            skill: String::new(),
            agent: agent.into(),
            agent_type: String::new(),
            call: String::new(),
            parent_agent: String::new(),
            target_agent: String::new(),
            input: String::new(),
            output: String::new(),
            notice: notice.into(),
            mcp: None,
        }
    }
    fn run(events: &[(&str, &str, &str)]) -> Attention {
        let mut attention = Attention::default();
        for (time, (name, agent, notice)) in events.iter().enumerate() {
            attention.apply(&event(name, agent, notice), time as u64);
        }
        attention
    }

    #[test]
    fn turn_lifecycle_reaches_done_until_seen() {
        let mut a = run(&[
            ("SessionStart", "main", ""),
            ("UserPromptSubmit", "main", ""),
            ("PreToolUse", "main", ""),
        ]);
        assert_eq!(a.rollup().state, AgentState::Working);
        a.apply(&event("Stop", "main", ""), 9);
        assert_eq!(a.rollup().state, AgentState::Done);
        assert!(a.mark_seen());
        assert_eq!(a.rollup().state, AgentState::Idle);
        assert!(!a.mark_seen());
    }

    #[test]
    fn blocked_only_from_explicit_waiting_events_and_cleared_by_progress() {
        let a = run(&[
            ("UserPromptSubmit", "main", ""),
            ("Notification", "main", "idle_prompt"),
        ]);
        assert_eq!(a.rollup().state, AgentState::Working);
        let mut a = run(&[
            ("PreToolUse", "main", ""),
            ("PermissionRequest", "main", ""),
        ]);
        let rollup = a.rollup();
        assert_eq!(rollup.state, AgentState::Blocked);
        assert_eq!(rollup.reason, "Approval: Bash");
        a.apply(&event("PostToolUse", "main", ""), 5);
        assert_eq!(a.rollup().state, AgentState::Working);
        let a = run(&[("Notification", "main", "elicitation_dialog")]);
        assert_eq!(a.rollup().state, AgentState::Blocked);
    }

    #[test]
    fn subagent_block_rolls_up_and_main_stop_clears_children() {
        let mut a = run(&[
            ("UserPromptSubmit", "main", ""),
            ("SubagentStart", "child", ""),
            ("PermissionRequest", "child", ""),
        ]);
        assert_eq!(a.rollup().agent, "child");
        assert_eq!(a.rollup().state, AgentState::Blocked);
        a.apply(&event("SubagentStop", "child", ""), 4);
        assert_eq!(a.rollup().state, AgentState::Working);
        a.apply(&event("SubagentStart", "other", ""), 5);
        a.apply(&event("Stop", "main", ""), 6);
        assert_eq!(a.get("other"), AgentState::Idle);
        assert_eq!(a.rollup().state, AgentState::Done);
        assert_eq!(a.rollup().agent, "main");
    }

    #[test]
    fn no_events_or_session_end_is_unknown() {
        assert_eq!(Attention::default().rollup().state, AgentState::Unknown);
        let a = run(&[("UserPromptSubmit", "main", ""), ("SessionEnd", "main", "")]);
        assert_eq!(a.rollup().state, AgentState::Unknown);
    }
}
