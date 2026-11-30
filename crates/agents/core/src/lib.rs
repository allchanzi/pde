//! FleetUI core: domain types and operations with no UI. The TUI, CLI and HTTP
//! API in the `fleetui` and `fleetui-api` crates are thin front ends over it.
pub mod clients;
pub mod contracts;
pub mod features;
pub mod workflow;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
