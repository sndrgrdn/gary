//! Tear model-based bug-hunting hosts for Gary.

#![forbid(unsafe_code)]

mod caps_files;
mod caps_spawn;
mod daemon_core;
mod pkg_store;
mod script_storage;
mod script_vm;
mod shell_boot;
mod shell_deep;
mod shell_driver;
mod shell_driver_wasm;
mod shell_surfaces;
mod socket_race;
mod wasm_aot_cache;
mod wasm_slot;

use tear_host::serve_tests;

fn main() {
    if let Err(err) = serve_tests(vec![
        Box::new(shell_surfaces::ShellSurfacesTest),
        Box::new(shell_deep::ShellDeepTest),
        Box::new(socket_race::SocketRaceTest),
        Box::new(pkg_store::PkgStoreTest),
        Box::new(shell_driver::ShellDriverTest),
        Box::new(shell_driver_wasm::ShellDriverWasmTest),
        Box::new(script_vm::ScriptVmTest),
        Box::new(caps_files::CapsFilesTest),
        Box::new(caps_spawn::CapsSpawnTest),
        Box::new(script_storage::ScriptStorageTest),
        Box::new(shell_boot::ShellBootTest),
        Box::new(daemon_core::DaemonCoreTest),
        Box::new(wasm_slot::WasmSlotTest),
        Box::new(wasm_aot_cache::WasmAotCacheTest),
    ]) {
        eprintln!("gary-tear: {err}");
        std::process::exit(1);
    }
}
