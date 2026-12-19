//! LaunchAgent login-item management (`gary login on|off|status`).

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use gary_protocol::ProcessExit;

/// LaunchAgent label for Gary's supervised desktop session.
pub const LAUNCH_AGENT_LABEL: &str = "com.sndrgrdn.gary";

/// Filename of the LaunchAgent plist inside `~/Library/LaunchAgents`.
pub const LAUNCH_AGENT_FILENAME: &str = "com.sndrgrdn.gary.plist";

/// Parsed `gary login [on|off|status]` subcommand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginSubcommand {
    /// Write the LaunchAgent plist and bootstrap it with `launchctl`.
    On,
    /// Boot out the LaunchAgent and remove the plist file.
    Off,
    /// Report whether the LaunchAgent plist is installed.
    Status,
}

/// Parses arguments to `gary login [on|off|status]`.
pub fn parse_login_subcommand(args: &[String]) -> Result<LoginSubcommand, String> {
    match args {
        [] => Ok(LoginSubcommand::Status),
        [sub] if sub == "status" => Ok(LoginSubcommand::Status),
        [sub] if sub == "on" => Ok(LoginSubcommand::On),
        [sub] if sub == "off" => Ok(LoginSubcommand::Off),
        [other, ..] => Err(format!(
            "unknown login subcommand \"{other}\" (use `gary login [on|off|status]`)"
        )),
    }
}

/// Resolves the LaunchAgent plist path under `home`.
#[must_use]
pub fn launch_agent_path(home: &Path) -> PathBuf {
    home.join("Library")
        .join("LaunchAgents")
        .join(LAUNCH_AGENT_FILENAME)
}

/// Escapes XML text content for LaunchAgent plist `<string>` values.
#[must_use]
pub fn escape_xml(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

/// Renders the `com.sndrgrdn.gary` LaunchAgent plist XML for `gary_bin` and `log_path`.
#[must_use]
pub fn render_launch_agent_plist(gary_bin: &Path, log_path: &Path) -> String {
    let bin = escape_xml(&gary_bin.to_string_lossy());
    let log = escape_xml(&log_path.to_string_lossy());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
\t<key>Label</key>\n\
\t<string>{LAUNCH_AGENT_LABEL}</string>\n\
\t<key>ProgramArguments</key>\n\
\t<array>\n\
\t\t<string>{bin}</string>\n\
\t\t<string>supervise</string>\n\
\t</array>\n\
\t<key>ProcessType</key>\n\
\t<string>Interactive</string>\n\
\t<key>LimitLoadToSessionType</key>\n\
\t<string>Aqua</string>\n\
\t<key>RunAtLoad</key>\n\
\t<true/>\n\
\t<key>KeepAlive</key>\n\
\t<true/>\n\
\t<key>StandardOutPath</key>\n\
\t<string>{log}</string>\n\
\t<key>StandardErrorPath</key>\n\
\t<string>{log}</string>\n\
</dict>\n\
</plist>\n"
    )
}

/// Atomically writes `contents` to `plist_path`, creating parent directories when missing.
pub fn write_launch_agent_plist(plist_path: &Path, contents: &str) -> Result<(), String> {
    let parent = plist_path.parent().ok_or_else(|| {
        format!(
            "plist path has no parent directory: {}",
            plist_path.display()
        )
    })?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;

    let tmp_name = format!(".{LAUNCH_AGENT_FILENAME}.tmp.{}", std::process::id());
    let tmp_path = parent.join(tmp_name);

    let write_res = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp_path)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        drop(fs::remove_file(&tmp_path));
        return Err(format!("failed to write {}: {err}", tmp_path.display()));
    }

    if let Err(err) = fs::rename(&tmp_path, plist_path) {
        drop(fs::remove_file(&tmp_path));
        return Err(format!(
            "failed to install plist at {}: {err}",
            plist_path.display()
        ));
    }

    Ok(())
}

/// Removes `plist_path` if present, treating an already-absent file as success.
pub fn remove_launch_agent_plist(plist_path: &Path) -> Result<bool, String> {
    match fs::remove_file(plist_path) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(format!(
            "failed to remove plist {}: {err}",
            plist_path.display()
        )),
    }
}

/// Returns whether the LaunchAgent plist file is currently installed at `plist_path`.
#[must_use]
pub fn is_launch_agent_installed(plist_path: &Path) -> bool {
    plist_path.is_file()
}

fn resolve_home_dir() -> Result<PathBuf, String> {
    #[expect(
        clippy::disallowed_methods,
        reason = "CLI login command resolves HOME once at the OS process boundary"
    )]
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set".to_owned())
}

fn current_uid() -> Result<String, String> {
    let out = Command::new("/usr/bin/id")
        .arg("-u")
        .output()
        .map_err(|e| format!("failed to run /usr/bin/id -u: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "id -u failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let uid = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if uid.is_empty() || !uid.chars().all(|c| c.is_ascii_digit()) {
        return Err(format!("unexpected uid output from id -u: \"{uid}\""));
    }
    Ok(uid)
}

fn launchctl_domain(uid: &str) -> String {
    format!("gui/{uid}")
}

fn launchctl_target(uid: &str) -> String {
    format!("gui/{uid}/{LAUNCH_AGENT_LABEL}")
}

fn is_service_loaded(uid: &str) -> bool {
    Command::new("/bin/launchctl")
        .args(["print", &launchctl_target(uid)])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn format_launchctl_error(op: &str, out: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr);
    let detail = stderr.trim();
    if detail.is_empty() {
        format!("launchctl {op} exited with {}", out.status)
    } else {
        format!("launchctl {op} failed: {detail}")
    }
}

/// Planned action for `gary login on` based on existing plist contents and launchd state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginOnPlan {
    /// Plist already matches and service is loaded; nothing to do.
    NoOp,
    /// Plist already matches on disk, but service is not loaded; bootstrap it.
    BootstrapExisting,
    /// Plist is missing or differs and service is not loaded; write then bootstrap.
    WriteAndBootstrap,
    /// Plist differs and service is currently loaded; write, boot out, then bootstrap.
    WriteReloadAndBootstrap,
}

/// Decides what `gary login on` must do without running `launchctl` or touching the filesystem.
#[must_use]
pub fn plan_login_on(
    existing_plist: Option<&str>,
    rendered_plist: &str,
    loaded: bool,
) -> LoginOnPlan {
    let unchanged = existing_plist == Some(rendered_plist);
    match (unchanged, loaded) {
        (true, true) => LoginOnPlan::NoOp,
        (true, false) => LoginOnPlan::BootstrapExisting,
        (false, false) => LoginOnPlan::WriteAndBootstrap,
        (false, true) => LoginOnPlan::WriteReloadAndBootstrap,
    }
}

fn bootstrap_agent(uid: &str, plist_path: &Path) -> Result<(), String> {
    let out = Command::new("/bin/launchctl")
        .arg("bootstrap")
        .arg(launchctl_domain(uid))
        .arg(plist_path)
        .output()
        .map_err(|e| format!("failed to run launchctl bootstrap: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    Err(format_launchctl_error("bootstrap", &out))
}

fn bootout_agent(uid: &str) -> Result<(), String> {
    if !is_service_loaded(uid) {
        return Ok(());
    }
    let out = Command::new("/bin/launchctl")
        .args(["bootout", &launchctl_target(uid)])
        .output()
        .map_err(|e| format!("failed to run launchctl bootout: {e}"))?;
    if out.status.success() || !is_service_loaded(uid) {
        return Ok(());
    }
    Err(format_launchctl_error("bootout", &out))
}

/// Executes `gary login [on|off|status]`.
#[must_use]
pub fn run_login(args: &[String], log_path: &Path) -> ProcessExit {
    let subcmd = match parse_login_subcommand(args) {
        Ok(s) => s,
        Err(msg) => {
            eprintln!("{msg}");
            return ProcessExit::Usage;
        }
    };

    let home = match resolve_home_dir() {
        Ok(h) => h,
        Err(msg) => {
            eprintln!("{msg}");
            return ProcessExit::Error;
        }
    };
    let plist_path = launch_agent_path(&home);

    match subcmd {
        LoginSubcommand::On => {
            let exe = match std::env::current_exe() {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("could not locate gary executable: {e}");
                    return ProcessExit::Error;
                }
            };
            let uid = match current_uid() {
                Ok(u) => u,
                Err(msg) => {
                    eprintln!("{msg}");
                    return ProcessExit::Error;
                }
            };
            let plist = render_launch_agent_plist(&exe, log_path);
            let existing = fs::read_to_string(&plist_path).ok();
            let existed = is_launch_agent_installed(&plist_path);
            let loaded = is_service_loaded(&uid);
            let plan = plan_login_on(existing.as_deref(), &plist, loaded);

            match plan {
                LoginOnPlan::NoOp => {}
                LoginOnPlan::BootstrapExisting => {
                    if let Err(msg) = bootstrap_agent(&uid, &plist_path) {
                        eprintln!("{msg}");
                        return ProcessExit::Error;
                    }
                }
                LoginOnPlan::WriteAndBootstrap | LoginOnPlan::WriteReloadAndBootstrap => {
                    if plan == LoginOnPlan::WriteReloadAndBootstrap
                        && let Err(msg) = bootout_agent(&uid)
                    {
                        eprintln!("{msg}");
                        return ProcessExit::Error;
                    }
                    if let Err(msg) = write_launch_agent_plist(&plist_path, &plist) {
                        eprintln!("{msg}");
                        return ProcessExit::Error;
                    }
                    if let Err(msg) = bootstrap_agent(&uid, &plist_path) {
                        if !existed {
                            drop(remove_launch_agent_plist(&plist_path));
                        }
                        eprintln!("{msg}");
                        return ProcessExit::Error;
                    }
                }
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "enabled": true,
                    "label": LAUNCH_AGENT_LABEL,
                    "plist": plist_path.display().to_string(),
                    "executable": exe.display().to_string(),
                    "log": log_path.display().to_string(),
                }))
                .unwrap_or_else(|_| "{}".to_owned())
            );
            ProcessExit::Ok
        }
        LoginSubcommand::Off => {
            let uid = match current_uid() {
                Ok(u) => u,
                Err(msg) => {
                    eprintln!("{msg}");
                    return ProcessExit::Error;
                }
            };
            if let Err(msg) = bootout_agent(&uid) {
                eprintln!("{msg}");
                return ProcessExit::Error;
            }
            if let Err(msg) = remove_launch_agent_plist(&plist_path) {
                eprintln!("{msg}");
                return ProcessExit::Error;
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "enabled": false,
                    "label": LAUNCH_AGENT_LABEL,
                    "plist": plist_path.display().to_string(),
                }))
                .unwrap_or_else(|_| "{}".to_owned())
            );
            ProcessExit::Ok
        }
        LoginSubcommand::Status => {
            let installed = is_launch_agent_installed(&plist_path);
            let loaded = current_uid()
                .ok()
                .is_some_and(|uid| is_service_loaded(&uid));
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "enabled": installed,
                    "loaded": loaded,
                    "label": LAUNCH_AGENT_LABEL,
                    "plist": plist_path.display().to_string(),
                }))
                .unwrap_or_else(|_| "{}".to_owned())
            );
            if installed {
                ProcessExit::Ok
            } else {
                ProcessExit::Error
            }
        }
    }
}
