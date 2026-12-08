//! Design workflow: brief or existing document → saved draft → independent
//! reviews → decisions → revision → explicit approval. The front end owns the
//! provider processes; this feature emits typed effects and consumes events.
pub mod digest;
pub mod engine;
pub mod model;
pub mod prompts;
pub mod roles;
pub mod stack;
pub mod store;
pub mod tasks;

pub use engine::Effect;
