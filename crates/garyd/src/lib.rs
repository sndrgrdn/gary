#![forbid(unsafe_code)]

//! Headless Gary base daemon runtime (`garyd`).

mod effects;
mod palette_file;
mod server;

pub use server::{
    DaemonEffectsSink, DaemonHandle, PlatformEffectsSink, start_daemon, start_daemon_with_keys_path,
};
