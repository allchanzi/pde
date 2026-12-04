//! Factory core: domain types and operations with no UI. The TUI and CLI
//! in the `factory` binary are thin front ends over it.
pub mod clients;
pub mod contracts;
pub mod features;
pub mod workflow;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
