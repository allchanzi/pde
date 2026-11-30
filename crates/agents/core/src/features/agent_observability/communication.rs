use super::{Category, Communication, HookEvent};
pub use crate::contracts::sanitize::{payload, text};
static NEXT_OBSERVATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
impl Communication {
    pub fn new(event: &HookEvent, categories: Vec<Category>) -> Self {
        Self {
            observation_id: format!(
                "{}-{}",
                std::process::id(),
                NEXT_OBSERVATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ),
            agent: event.agent.clone(),
            tool: event.tool.clone(),
            call: event.call.clone(),
            target: event.target_agent.clone(),
            skill: event.skill.clone(),
            input: String::new(),
            output: String::new(),
            status: "ongoing",
            started: super::now(),
            finished: None,
            categories,
        }
    }
    pub fn update(&mut self, event: &HookEvent) {
        if !event.target_agent.is_empty() {
            self.target = event.target_agent.clone();
        }
        if !event.skill.is_empty() {
            self.skill = event.skill.clone();
        }
        if !event.input.is_empty() {
            self.input = event.input.clone();
        }
        if !event.output.is_empty() {
            self.output = event.output.clone();
        }
        if matches!(event.event.as_str(), "PostToolUse" | "PostToolUseFailure") {
            self.finished = Some(super::now());
        }
        match event.event.as_str() {
            "PostToolUseFailure" => self.status = "error",
            "PostToolUse" => self.status = "completed",
            _ => {}
        }
    }
}
