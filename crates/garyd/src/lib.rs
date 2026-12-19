#![forbid(unsafe_code)]

//! Headless Gary base daemon runtime (`garyd`).

mod server;

pub use server::{DaemonEffectsSink, DaemonHandle, PlatformEffectsSink, start_daemon};
