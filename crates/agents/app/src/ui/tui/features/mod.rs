pub(crate) mod agent_details;
pub(crate) mod communication_map;
pub(crate) mod design_workflow;
pub(crate) mod session_setup;
pub(crate) mod terminal_workspace;
// Core-only features, named here so the app reaches every feature the same way.
pub(crate) use agents_core::features::{agent_observability, agent_session};
