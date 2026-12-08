//! sentui without a UI: Sentry auth and config, the HTTP client, and the operations
//! the TUI, CLI and API share. Synchronous; callers pick their own threads.

pub mod config;
pub mod context;
pub mod event;
pub mod issues;
pub mod logs;
pub mod sentry;
pub mod time;
pub mod trace;
