//! `gary plugin list` over compiled-in [`gary_shell::builtin_plugins`] and [`ShellConfig::builtin`].

use std::process::ExitCode;

use gary_config::{GaryPaths, ShellConfig};
use gary_protocol::ProcessExit;
use gary_shell::builtin_plugins;

fn exit_with(code: ProcessExit) -> ExitCode {
    ExitCode::from((code.code() & 0xff) as u8)
}

pub(crate) fn run_plugin_cli(args: &[String], _paths: &GaryPaths) -> ExitCode {
    match args.first().map(String::as_str) {
        None | Some("list") => cmd_list(),
        Some(other) => {
            eprintln!("unknown plugin subcommand \"{other}\" (only `list` is supported)");
            exit_with(ProcessExit::Usage)
        }
    }
}

fn cmd_list() -> ExitCode {
    let config = ShellConfig::builtin();
    let builtins: Vec<String> = builtin_plugins()
        .into_iter()
        .map(|b| b.manifest.id.to_string())
        .collect();
    let enabled: Vec<String> = config.enabled.iter().map(ToString::to_string).collect();
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "builtins": builtins,
            "enabled": enabled,
        }))
        .unwrap_or_else(|_| "{}".to_owned())
    );
    exit_with(ProcessExit::Ok)
}
