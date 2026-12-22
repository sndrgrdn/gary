#![forbid(unsafe_code)]

//! Shared process-boundary path resolution, login item, supervisor, and `garyd` CLI helpers.

pub mod daemon_cli;
pub mod login;
pub mod paths;
pub mod supervise;
mod supervise_proc;
