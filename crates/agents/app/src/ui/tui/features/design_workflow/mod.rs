//! Design workflow view: screen state, keys and drawing over the core engine.
//! The app owns the provider processes; the engine emits typed effects and
//! consumes events.
use agents_core::features::design_workflow::{engine, model, roles, stack, store};
mod overlay;
mod render;
mod tasks_ui;
mod team_ui;
#[cfg(test)]
mod tests;
mod text;
mod ui;

pub(crate) use engine::Effect;
pub(crate) use ui::{DesignWorkflow, Outcome};
