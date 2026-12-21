//! Tear model-based bug-hunting hosts for Gary.

#![forbid(unsafe_code)]

mod daemon_core;
mod shell_boot;
mod shell_deep;
mod shell_driver;
mod shell_surfaces;
mod socket_race;

use tear_host::serve_tests;

fn main() {
    if let Err(err) = serve_tests(vec![
        Box::new(shell_surfaces::ShellSurfacesTest),
        Box::new(shell_deep::ShellDeepTest),
        Box::new(shell_boot::ShellBootTest),
        Box::new(socket_race::SocketRaceTest),
        Box::new(daemon_core::DaemonCoreTest),
        Box::new(shell_driver::ShellDriverTest),
    ]) {
        eprintln!("gary-tear: {err}");
        std::process::exit(1);
    }
}
