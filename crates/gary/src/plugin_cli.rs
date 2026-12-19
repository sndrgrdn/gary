//! `gary plugin` CLI subcommands (`list`, `new`, `install`, `remove`, `sync`, `enable`, `disable`)
//! backed by `gary-pkg` and atomic `shell.json` updates.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_caps::api::render_api_doc;
use gary_config::{GaryPaths, PackageIdentity, PackageSource, ShellConfig};
use gary_pkg::{InstalledRegistry, PackageStore, discover_plugins, plan_sync};
use gary_protocol::ProcessExit;

use gary_macos::MacosPlatform;
use gary_shell::{PlatformSymbolProvider, PluginCheckOptions, builtin_plugins, check_plugin_dir};
use gary_types::Platform;
use gary_types::{PluginId, PluginOrigin};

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

fn write_shell_config(paths: &GaryPaths, config: &ShellConfig) -> Result<(), String> {
    let path = paths.shell_config();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
    }
    let _lock = lock_shell_config(&path)?;
    let json = serde_json::to_string_pretty(config)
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

fn parse_package_source(raw: &str) -> Result<PackageSource, String> {
    if let Ok(src) = PackageSource::parse(raw) {
        return Ok(src);
    }
    let p = Path::new(raw);
    if p.exists() {
        let abs = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        return PackageSource::parse(&format!("path:{}", abs.display())).map_err(|e| e.to_string());
    }
    Err(format!(
        "invalid package source \"{raw}\" (expected path:<dir>, git:<url>, npm:<pkg>, or an existing directory)"
    ))
}

pub(crate) fn run_plugin_cli(args: &[String], paths: &GaryPaths) -> ExitCode {
    let sub = args.first().map(String::as_str);
    match sub {
        None | Some("list") => cmd_list(paths),
        Some("new") => cmd_new(args.get(1).map(String::as_str), paths),
        Some("check") => cmd_check(&args[1..], paths),
        Some("api") => cmd_api(args.get(1).map(String::as_str)),
        Some("enable") => cmd_toggle_enabled(args.get(1).map(String::as_str), true, paths),
        Some("disable") => cmd_toggle_enabled(args.get(1).map(String::as_str), false, paths),
        Some("install") => cmd_install(args.get(1).map(String::as_str), paths),
        Some("remove") => cmd_remove(args.get(1).map(String::as_str), paths),
        Some("sync") => cmd_sync(paths),
        Some(other) => {
            eprintln!(
                "unknown plugin subcommand \"{other}\" (use list, new, check, api, enable, disable, install, remove, or sync)"
            );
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
    let user: Vec<String> = match discover_plugins(&paths.user_plugins_dir(), PluginOrigin::User) {
        Ok(discovered) => discovered
            .into_iter()
            .map(|d| d.manifest.id.to_string())
            .collect(),
        Err(e) => {
            eprintln!("failed to discover user plugins: {e}");
            return exit_with(ProcessExit::Error);
        }
    };
    let store = PackageStore::new(paths.packages_dir());
    let registry = match store.load_registry() {
        Ok(registry) => registry,
        Err(e) => {
            eprintln!("failed to load package registry: {e}");
            return exit_with(ProcessExit::Error);
        }
    };
    let installed_packages: Vec<serde_json::Value> = registry
        .packages
        .iter()
        .map(|(id, pkg)| {
            serde_json::json!({
                "id": id.as_str(),
                "source": pkg.source.to_string(),
                "plugins": pkg.plugins.iter().map(ToString::to_string).collect::<Vec<_>>(),
            })
        })
        .collect();
    let enabled: Vec<String> = config.enabled.iter().map(ToString::to_string).collect();
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "builtins": builtins,
            "user": user,
            "packages": installed_packages,
            "enabled": enabled,
        }))
        .unwrap_or_else(|_| "{}".to_owned())
    );
    exit_with(ProcessExit::Ok)
}

fn cmd_new(id_arg: Option<&str>, paths: &GaryPaths) -> ExitCode {
    let Some(raw_id) = id_arg else {
        eprintln!("plugin new requires <namespace.name> (for example: user.hello)");
        return exit_with(ProcessExit::Usage);
    };
    let id = match PluginId::parse(raw_id) {
        Ok(id) => id,
        Err(e) => {
            eprintln!("invalid plugin id \"{raw_id}\": {e}");
            return exit_with(ProcessExit::Usage);
        }
    };
    let dir = paths.user_plugins_dir().join(id.as_str());
    if dir.exists() {
        eprintln!("plugin directory already exists: {}", dir.display());
        return exit_with(ProcessExit::Error);
    }
    if let Err(e) = fs::create_dir_all(&dir) {
        eprintln!("failed to create plugin directory: {e}");
        return exit_with(ProcessExit::Error);
    }
    let manifest = serde_json::json!({
        "schemaVersion": 2,
        "id": id.as_str(),
        "name": id.as_str(),
        "kinds": ["bar-widget"],
        "entryPoints": { "bar-widget": "index.tsx" },
        "subscribes": ["clock"],
    });
    let entry_tsx = r#"import * as state from "@gary/state";

export function render() {
  const now = state.latest("clock")?.text ?? "--:--";
  return (
    <row gap={4} px={6} py={2} align="center">
      <text>{`Hello ${now}`}</text>
    </row>
  );
}
"#;
    if let Err(e) = fs::write(
        dir.join("manifest.json"),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&manifest).unwrap_or_default()
        ),
    ) {
        eprintln!("failed to write manifest.json: {e}");
        return exit_with(ProcessExit::Error);
    }
    if let Err(e) = fs::write(dir.join("index.tsx"), entry_tsx) {
        eprintln!("failed to write index.tsx: {e}");
        return exit_with(ProcessExit::Error);
    }
    println!(
        "{}",
        serde_json::json!({ "created": id.as_str(), "dir": dir.display().to_string() })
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
    let mut config = match read_shell_config(paths) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return exit_with(ProcessExit::Error);
        }
    };
    if enable {
        config.enabled.insert(id.clone());
    } else {
        config.enabled.remove(&id);
    }
    if let Err(e) = write_shell_config(paths, &config) {
        eprintln!("{e}");
        return exit_with(ProcessExit::Error);
    }
    println!(
        "{}",
        serde_json::json!({ "plugin": id.as_str(), "enabled": enable })
    );
    exit_with(ProcessExit::Ok)
}

fn cmd_install(spec_arg: Option<&str>, paths: &GaryPaths) -> ExitCode {
    let Some(raw) = spec_arg else {
        eprintln!("plugin install requires <path|source-spec>");
        return exit_with(ProcessExit::Usage);
    };
    let source = match parse_package_source(raw) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return exit_with(ProcessExit::Usage);
        }
    };
    let mut config = match read_shell_config(paths) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return exit_with(ProcessExit::Error);
        }
    };
    let store = PackageStore::new(paths.packages_dir());
    let mut registry = match store.load_registry() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("failed to load package registry: {e}");
            return exit_with(ProcessExit::Error);
        }
    };
    let prior_registry = registry.clone();
    let installed = match store.install_local_path(&source, &mut registry) {
        Ok(rec) => rec,
        Err(e) => {
            eprintln!("install failed: {e}");
            return exit_with(ProcessExit::Error);
        }
    };

    let identity = source.identity();
    if !config.packages.iter().any(|p| p.identity() == identity) {
        config.packages.push(source.clone());
        if let Err(write_err) = write_shell_config(paths, &config) {
            match rollback_install(&store, &prior_registry, &identity, &mut registry) {
                Ok(()) => eprintln!("{write_err}"),
                Err(rollback_err) => {
                    eprintln!("{write_err}; rollback failed: {rollback_err}");
                }
            }
            return exit_with(ProcessExit::Error);
        }
    }

    println!(
        "{}",
        serde_json::json!({
            "installed": identity.as_str(),
            "source": source.to_string(),
            "plugins": installed.plugins.iter().map(ToString::to_string).collect::<Vec<_>>(),
        })
    );
    exit_with(ProcessExit::Ok)
}

fn rollback_install(
    store: &PackageStore,
    before: &InstalledRegistry,
    identity: &PackageIdentity,
    current: &mut InstalledRegistry,
) -> Result<(), String> {
    if let Some(previous) = before.get(identity) {
        store
            .install_local_path(&previous.source, current)
            .map(|_| ())
            .map_err(|e| e.to_string())
    } else {
        match store.remove_by_identity(identity.as_str(), current) {
            Ok(true) => Ok(()),
            Ok(false) => Err(format!("package {identity} was not present to remove")),
            Err(e) => Err(e.to_string()),
        }
    }
}

fn cmd_remove(spec_arg: Option<&str>, paths: &GaryPaths) -> ExitCode {
    let Some(raw) = spec_arg else {
        eprintln!("plugin remove requires <source-spec|package-identity>");
        return exit_with(ProcessExit::Usage);
    };
    let mut config = match read_shell_config(paths) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return exit_with(ProcessExit::Error);
        }
    };
    let store = PackageStore::new(paths.packages_dir());
    let mut registry = match store.load_registry() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("failed to load package registry: {e}");
            return exit_with(ProcessExit::Error);
        }
    };
    let target_id = if let Ok(src) = parse_package_source(raw) {
        src.identity()
    } else {
        let Some(found) = registry
            .packages
            .values()
            .find(|p| p.source.identity().as_str() == raw)
            .map(|p| p.source.identity())
        else {
            eprintln!("installed package not found: {raw}");
            return exit_with(ProcessExit::Error);
        };
        found
    };

    match store.remove_by_identity(target_id.as_str(), &mut registry) {
        Ok(true) => {}
        Ok(false) => {
            eprintln!("installed package not found: {}", target_id.as_str());
            return exit_with(ProcessExit::Error);
        }
        Err(e) => {
            eprintln!("remove failed: {e}");
            return exit_with(ProcessExit::Error);
        }
    }

    config.packages.retain(|p| p.identity() != target_id);
    if let Err(e) = write_shell_config(paths, &config) {
        eprintln!("{e}");
        return exit_with(ProcessExit::Error);
    }

    println!("{}", serde_json::json!({ "removed": target_id.as_str() }));
    exit_with(ProcessExit::Ok)
}

fn cmd_sync(paths: &GaryPaths) -> ExitCode {
    let config = match read_shell_config(paths) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return exit_with(ProcessExit::Error);
        }
    };
    let store = PackageStore::new(paths.packages_dir());
    let mut registry = match store.load_registry() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("failed to load package registry: {e}");
            return exit_with(ProcessExit::Error);
        }
    };
    let plan = plan_sync(&config.packages, &registry);
    let mut installed = 0usize;
    let mut removed = 0usize;
    for id in &plan.to_remove {
        match store.remove_by_identity(id, &mut registry) {
            Ok(true) => removed += 1,
            Ok(false) => {
                eprintln!("sync remove {id} failed: package not installed");
                return exit_with(ProcessExit::Error);
            }
            Err(e) => {
                eprintln!("sync remove {id} failed: {e}");
                return exit_with(ProcessExit::Error);
            }
        }
    }
    for src in plan.to_install.iter().chain(plan.to_update.iter()) {
        if let Err(e) = store.install_local_path(src, &mut registry) {
            eprintln!("sync install {src} failed: {e}");
            return exit_with(ProcessExit::Error);
        }
        installed += 1;
    }
    println!(
        "{}",
        serde_json::json!({
            "installed": installed,
            "removed": removed,
            "upToDate": plan.is_empty(),
        })
    );
    exit_with(ProcessExit::Ok)
}

fn parse_size_arg(raw: &str) -> Result<(f32, f32), String> {
    let (w_str, h_str) = raw
        .split_once('x')
        .or_else(|| raw.split_once('X'))
        .ok_or_else(|| format!("invalid --size \"{raw}\" (expected WxH, e.g. 520x420)"))?;
    let w = w_str
        .parse::<f32>()
        .map_err(|_| format!("invalid width in --size \"{raw}\""))?;
    let h = h_str
        .parse::<f32>()
        .map_err(|_| format!("invalid height in --size \"{raw}\""))?;
    if !w.is_finite() || !h.is_finite() || w < 1.0 || h < 1.0 {
        return Err(format!("--size dimensions must be >= 1: \"{raw}\""));
    }
    Ok((w, h))
}

fn cmd_check(args: &[String], paths: &GaryPaths) -> ExitCode {
    let mut target: Option<&str> = None;
    let mut opts = PluginCheckOptions::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--no-typecheck" => opts.typecheck = false,
            "--tree" => opts.tree = true,
            "--png" => {
                i += 1;
                let Some(path) = args.get(i) else {
                    eprintln!("--png requires an output file or directory path");
                    return exit_with(ProcessExit::Usage);
                };
                opts.png = Some(std::path::PathBuf::from(path));
            }
            "--size" => {
                i += 1;
                let Some(raw) = args.get(i) else {
                    eprintln!("--size requires <WxH> (for example 520x420)");
                    return exit_with(ProcessExit::Usage);
                };
                match parse_size_arg(raw) {
                    Ok(sz) => opts.size = Some(sz),
                    Err(msg) => {
                        eprintln!("{msg}");
                        return exit_with(ProcessExit::Usage);
                    }
                }
            }
            other if !other.starts_with('-') && target.is_none() => target = Some(other),
            other => {
                eprintln!("unexpected argument \"{other}\" for plugin check");
                return exit_with(ProcessExit::Usage);
            }
        }
        i += 1;
    }
    let Some(raw) = target else {
        eprintln!(
            "plugin check requires <plugin-dir|plugin-id> [--no-typecheck] [--tree] [--png <path>] [--size <WxH>]"
        );
        return exit_with(ProcessExit::Usage);
    };
    let candidate = Path::new(raw);
    let dir = if candidate.is_dir() {
        candidate.to_path_buf()
    } else {
        let user_dir = paths.user_plugins_dir().join(raw);
        if user_dir.is_dir() {
            user_dir
        } else {
            candidate.to_path_buf()
        }
    };
    if opts.png.is_some() {
        let platform: Arc<dyn Platform> = Arc::new(MacosPlatform::new());
        opts.symbols = Some(Arc::new(PlatformSymbolProvider::new(platform, 2)));
    }
    let report = check_plugin_dir(&dir, &opts);
    println!(
        "{}",
        serde_json::to_string_pretty(&report.to_json()).unwrap_or_else(|_| "{}".to_owned())
    );
    if report.ok {
        exit_with(ProcessExit::Ok)
    } else {
        exit_with(ProcessExit::Error)
    }
}

fn cmd_api(topic: Option<&str>) -> ExitCode {
    match render_api_doc(topic) {
        Ok(text) => {
            print!("{text}");
            exit_with(ProcessExit::Ok)
        }
        Err(msg) => {
            eprintln!("{msg}");
            exit_with(ProcessExit::Usage)
        }
    }
}
