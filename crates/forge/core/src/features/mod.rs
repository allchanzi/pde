//! Vertical slices. Each slice talks to gh/glab for its own data and returns
//! rows and details; slices never call each other — the app composes them.
pub mod branches;
pub mod cicd;
pub mod context;
pub mod issues;
pub mod registry;
pub mod repositories;
pub mod requests;
