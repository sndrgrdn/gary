//! `gary plugin` CLI subcommands (`list`, `enable`, `disable`) over
//! [`gary_shell::builtin_plugins`] and atomic `shell.json` updates.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_config::{GaryPaths, ShellConfig};
use gary_protocol::ProcessExit;
use gary_shell::builtin_plugins;
use gary_types::PluginId;

static NEXT_SHELL_TMP: AtomicU64 = AtomicU64::new(1);

fn exit_with(code: ProcessExit) -> ExitCode {
    ExitCode::from((code.code() & 0xff) as u8)
}

fn sibling_path(path: &Path, suffix: &str) -> PathBuf {
    let mut raw = path.as_os_str().to_os_string();
    raw.push(suffix);
    PathBuf::from(raw)
}

struct ShellConfigLock {
    file: File,
}

impl Drop for ShellConfigLock {
    fn drop(&mut self) {
        drop(self.file.unlock());
    }
}

fn lock_shell_config(path: &Path) -> Result<ShellConfigLock, String> {
    let lock_path = sibling_path(path, ".lock");
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("failed to open shell.json lock: {e}"))?;
    file.lock()
        .map_err(|e| format!("failed to lock shell.json: {e}"))?;
    Ok(ShellConfigLock { file })
}

fn read_shell_config(paths: &GaryPaths) -> Result<ShellConfig, String> {
    match fs::read_to_string(paths.shell_config()) {
        Ok(raw) => ShellConfig::parse_json(&raw).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ShellConfig::default()),
        Err(e) => Err(format!("failed to read shell.json: {e}")),
    }
}

fn update_shell_config(
    paths: &GaryPaths,
    mutate: impl FnOnce(&mut ShellConfig),
) -> Result<(), String> {
    let path = paths.shell_config();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
    }
    let _lock = lock_shell_config(&path)?;
    let mut config = read_shell_config(paths)?;
    mutate(&mut config);
    let json = serde_json::to_string_pretty(&config)
        .map_err(|e| format!("failed to serialize shell.json: {e}"))?;
    let seq = NEXT_SHELL_TMP.fetch_add(1, Ordering::Relaxed);
    let tmp = sibling_path(&path, &format!(".tmp.{}-{seq}", std::process::id()));
    let write_result = (|| -> std::io::Result<()> {
        let mut file = File::create(&tmp)?;
        file.write_all(format!("{json}\n").as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_result {
        drop(fs::remove_file(&tmp));
        return Err(format!("write failed: {e}"));
    }
    if let Err(e) = fs::rename(&tmp, &path) {
        drop(fs::remove_file(&tmp));
        return Err(format!("rename failed: {e}"));
    }
    Ok(())
}

pub(crate) fn run_plugin_cli(args: &[String], paths: &GaryPaths) -> ExitCode {
    match args.first().map(String::as_str) {
        None | Some("list") => cmd_list(paths),
        Some("enable") => cmd_toggle_enabled(args.get(1).map(String::as_str), true, paths),
        Some("disable") => cmd_toggle_enabled(args.get(1).map(String::as_str), false, paths),
        Some(other) => {
            eprintln!("unknown plugin subcommand \"{other}\" (use list, enable, or disable)");
            exit_with(ProcessExit::Usage)
        }
    }
}

fn cmd_list(paths: &GaryPaths) -> ExitCode {
    let config = match read_shell_config(paths) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return exit_with(ProcessExit::Error);
        }
    };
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

fn cmd_toggle_enabled(id_arg: Option<&str>, enable: bool, paths: &GaryPaths) -> ExitCode {
    let Some(raw_id) = id_arg else {
        eprintln!(
            "plugin {} requires <plugin-id>",
            if enable { "enable" } else { "disable" }
        );
        return exit_with(ProcessExit::Usage);
    };
    let id = match PluginId::parse(raw_id) {
        Ok(id) => id,
        Err(e) => {
            eprintln!("invalid plugin id \"{raw_id}\": {e}");
            return exit_with(ProcessExit::Usage);
        }
    };
    if let Err(e) = update_shell_config(paths, |config| {
        if enable {
            config.enabled.insert(id.clone());
        } else {
            config.enabled.remove(&id);
        }
    }) {
        eprintln!("{e}");
        return exit_with(ProcessExit::Error);
    }
    println!(
        "{}",
        serde_json::json!({ "plugin": id.as_str(), "enabled": enable })
    );
    exit_with(ProcessExit::Ok)
}
