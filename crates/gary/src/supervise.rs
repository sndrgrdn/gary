//! Full-stack supervisor helpers: sibling binary resolution, child args, readiness ping, and
//! explicit companion restart backoff state machine.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gary_config::GaryPaths;
use gary_core::{Supervisor, SupervisorAction};
use gary_macos::signals::install_shutdown_signals;
use gary_protocol::{MAX_MESSAGE_BYTES, ProcessExit, Request, Response};
use gary_shell::monotonic_since;
use gary_socket::request_line;
use gary_types::{Instant, InvariantViolation, RestartBudget, RestartOutcome};
use garyd_core::ClientId;

use crate::daemon_cli::ping_daemon;
use crate::paths::supervisor_child_args_with_daemon;

const COMPANION_BASE_BACKOFF: Duration = Duration::from_secs(1);
const COMPANION_MAX_BACKOFF: Duration = Duration::from_secs(30);
const APP_PING_TIMEOUT: Duration = Duration::from_millis(250);
const GARYD_READY_TIMEOUT: Duration = Duration::from_secs(5);
const GARYD_POLL_INTERVAL: Duration = Duration::from_millis(50);
const SUPERVISOR_POLL_INTERVAL: Duration = Duration::from_millis(50);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// Resolved executable paths for the managed desktop stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackBinaries {
    pub gary: PathBuf,
    pub garyd: Option<PathBuf>,
    pub launcher: Option<PathBuf>,
    pub theme: Option<PathBuf>,
}

fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
}

/// Resolves `name` beside `exe_path`, falling back to directories listed in `path_var`.
#[must_use]
pub fn resolve_binary(name: &str, exe_path: &Path, path_var: Option<&OsStr>) -> Option<PathBuf> {
    if let Some(dir) = exe_path.parent() {
        let sibling = dir.join(name);
        if is_executable_file(&sibling) {
            return Some(sibling);
        }
    }
    if let Some(path_var) = path_var {
        for dir in std::env::split_paths(path_var) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Resolves `garyd`, `gary-launcher`, and `gary-theme` beside `exe_path` or on `path_var`.
#[must_use]
pub fn resolve_stack_binaries(exe_path: &Path, path_var: Option<&OsStr>) -> StackBinaries {
    StackBinaries {
        gary: exe_path.to_path_buf(),
        garyd: resolve_binary("garyd", exe_path, path_var),
        launcher: resolve_binary("gary-launcher", exe_path, path_var),
        theme: resolve_binary("gary-theme", exe_path, path_var),
    }
}

/// Builds the argument vector passed to `garyd` when started by `gary supervise`.
#[must_use]
pub fn garyd_child_args(paths: &GaryPaths, daemon_socket: &Path) -> Vec<OsString> {
    vec![
        OsString::from("--socket"),
        daemon_socket.as_os_str().to_os_string(),
        OsString::from("--config-dir"),
        paths.config_dir.as_os_str().to_os_string(),
    ]
}

/// Builds the argument vector passed to companion overlay binaries (`gary-launcher`, `gary-theme`).
#[must_use]
pub fn companion_child_args(daemon_socket: &Path) -> Vec<OsString> {
    vec![
        OsString::from("--socket"),
        daemon_socket.as_os_str().to_os_string(),
    ]
}

/// Outcome of polling `garyd` for readiness via `BusRequest::Ping`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadinessResult {
    Ready(ClientId),
    TimedOut { socket: PathBuf, last_error: String },
    Aborted(String),
}

/// Polls `socket_path` with `BusRequest::Ping` until `garyd` responds, `timeout` elapses, or
/// `abort` returns a reason string.
pub fn wait_for_garyd_ready(
    socket_path: &Path,
    timeout: Duration,
    poll_interval: Duration,
    mut abort: impl FnMut() -> Option<String>,
) -> ReadinessResult {
    let mut last_error = match ping_daemon(socket_path) {
        Ok(id) => return ReadinessResult::Ready(id),
        Err(err) => err.to_string(),
    };

    #[expect(
        clippy::disallowed_methods,
        reason = "supervisor readiness probe polls real daemon socket with a bounded timeout"
    )]
    let start = std::time::Instant::now();
    let deadline = start.checked_add(timeout);

    loop {
        if let Some(reason) = abort() {
            return ReadinessResult::Aborted(reason);
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "supervisor readiness probe checks remaining bounded deadline"
        )]
        let now = std::time::Instant::now();
        let sleep_for = match deadline {
            Some(dl) if now >= dl => {
                return ReadinessResult::TimedOut {
                    socket: socket_path.to_path_buf(),
                    last_error,
                };
            }
            Some(dl) => poll_interval.min(dl.saturating_duration_since(now)),
            None => poll_interval,
        };
        #[expect(
            clippy::disallowed_methods,
            reason = "supervisor readiness probe waits briefly between ping attempts"
        )]
        std::thread::sleep(sleep_for);

        match ping_daemon(socket_path) {
            Ok(id) => return ReadinessResult::Ready(id),
            Err(err) => last_error = err.to_string(),
        }
    }
}

/// Explicit lifecycle state of a supervised companion process (`garyd`, `gary-launcher`, `gary-theme`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompanionState {
    Stopped,
    Running,
    BackingOff { retry_at: Instant },
    GaveUp,
}

/// Action returned by [`CompanionSupervisor`] on each transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompanionAction {
    Spawn,
    WaitUntil(Instant),
    NoOp,
}

/// Bounded-backoff restart controller for one companion process in `gary supervise`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanionSupervisor {
    state: CompanionState,
    budget: RestartBudget,
}

impl Default for CompanionSupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl CompanionSupervisor {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: CompanionState::Stopped,
            budget: RestartBudget::default_budget(),
        }
    }

    /// Computes bounded exponential backoff (`1s, 2s, 4s, 8s, ...`, capped at `30s`).
    #[must_use]
    pub fn backoff_delay(failures_in_window: usize) -> Duration {
        let exp = failures_in_window.saturating_sub(1).min(16) as u32;
        let factor = 1u32.checked_shl(exp).unwrap_or(u32::MAX);
        COMPANION_BASE_BACKOFF
            .saturating_mul(factor)
            .min(COMPANION_MAX_BACKOFF)
    }

    #[must_use]
    pub const fn state(&self) -> CompanionState {
        self.state
    }

    /// Marks the companion ready to spawn initially from `Stopped`.
    #[must_use]
    pub fn start(&mut self) -> CompanionAction {
        match self.state {
            CompanionState::Stopped => {
                self.state = CompanionState::Running;
                CompanionAction::Spawn
            }
            CompanionState::Running | CompanionState::GaveUp => CompanionAction::NoOp,
            CompanionState::BackingOff { retry_at } => CompanionAction::WaitUntil(retry_at),
        }
    }

    /// Marks the companion as externally managed (stopped without scheduling a restart).
    pub fn mark_external(&mut self) {
        self.state = CompanionState::Stopped;
    }

    /// Records a child exit at `now`, scheduling a bounded backoff restart or giving up when the
    /// sliding-window budget is exhausted.
    #[must_use]
    pub fn on_exit(&mut self, now: Instant) -> CompanionAction {
        match self.state {
            CompanionState::Stopped | CompanionState::GaveUp => CompanionAction::NoOp,
            CompanionState::BackingOff { retry_at } => CompanionAction::WaitUntil(retry_at),
            CompanionState::Running => match self.budget.record(now) {
                RestartOutcome::Allow { failures_in_window } => {
                    let retry_at = now.saturating_add(Self::backoff_delay(failures_in_window));
                    self.state = CompanionState::BackingOff { retry_at };
                    CompanionAction::WaitUntil(retry_at)
                }
                RestartOutcome::Exhausted { .. } => {
                    self.state = CompanionState::GaveUp;
                    CompanionAction::NoOp
                }
            },
        }
    }

    /// Advances the controller at `now`, emitting `Spawn` when backoff expires.
    #[must_use]
    pub fn poll(&mut self, now: Instant) -> CompanionAction {
        match self.state {
            CompanionState::BackingOff { retry_at } if now >= retry_at => {
                self.state = CompanionState::Running;
                CompanionAction::Spawn
            }
            CompanionState::BackingOff { retry_at } => CompanionAction::WaitUntil(retry_at),
            CompanionState::Stopped | CompanionState::Running | CompanionState::GaveUp => {
                CompanionAction::NoOp
            }
        }
    }

    /// Checks restart-budget invariants.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        self.budget.check_invariants()
    }
}

enum AppSlot {
    Idle,
    Running(Child),
    WaitingToRespawn { at: Option<std::time::Instant> },
}

enum ManagedState {
    Stopped,
    External,
    Running(Child),
    BackingOff { retry_at: Instant },
    GaveUp,
}

struct ManagedCompanion {
    name: &'static str,
    bin: PathBuf,
    args: Vec<OsString>,
    state: ManagedState,
    budget: RestartBudget,
    is_daemon: bool,
}

impl ManagedCompanion {
    fn new(name: &'static str, bin: PathBuf, args: Vec<OsString>, is_daemon: bool) -> Self {
        Self {
            name,
            bin,
            args,
            state: ManagedState::Stopped,
            budget: RestartBudget::default_budget(),
            is_daemon,
        }
    }

    fn record_failure(&mut self, now: Instant) {
        self.state = match self.budget.record(now) {
            RestartOutcome::Allow { failures_in_window } => ManagedState::BackingOff {
                retry_at: now
                    .saturating_add(CompanionSupervisor::backoff_delay(failures_in_window)),
            },
            RestartOutcome::Exhausted { .. } => ManagedState::GaveUp,
        };
    }

    fn is_running(&self) -> bool {
        matches!(self.state, ManagedState::Running(_))
    }

    fn needs_daemon_ping(&self, now: Instant) -> bool {
        if self.is_daemon {
            return false;
        }
        match self.state {
            ManagedState::Stopped => true,
            ManagedState::BackingOff { retry_at } => now >= retry_at,
            ManagedState::External | ManagedState::Running(_) | ManagedState::GaveUp => false,
        }
    }

    fn try_wait_early_exit(&mut self, now: Instant) -> Option<String> {
        match std::mem::replace(&mut self.state, ManagedState::Stopped) {
            ManagedState::Running(mut child) => match child.try_wait() {
                Ok(Some(status)) => {
                    self.record_failure(now);
                    Some(format!("{} exited early ({status})", self.name))
                }
                Ok(None) | Err(_) => {
                    self.state = ManagedState::Running(child);
                    None
                }
            },
            other => {
                self.state = other;
                None
            }
        }
    }

    fn take_child(&mut self) -> Option<Child> {
        match std::mem::replace(&mut self.state, ManagedState::Stopped) {
            ManagedState::Running(child) => Some(child),
            other => {
                self.state = other;
                None
            }
        }
    }

    fn spawn(&mut self, daemon_socket: &Path, now: Instant) {
        if self.is_daemon && ping_daemon(daemon_socket).is_ok() {
            self.state = ManagedState::External;
            return;
        }
        match Command::new(&self.bin).args(&self.args).spawn() {
            Ok(child) => self.state = ManagedState::Running(child),
            Err(err) => {
                eprintln!(
                    "gary supervise: failed to spawn {} ({}): {err}",
                    self.name,
                    self.bin.display()
                );
                self.record_failure(now);
            }
        }
    }

    fn poll(&mut self, daemon_socket: &Path, now: Instant, daemon_ready: bool) {
        match std::mem::replace(&mut self.state, ManagedState::Stopped) {
            ManagedState::Running(mut child) => match child.try_wait() {
                Ok(Some(status)) => {
                    eprintln!("gary supervise: {} exited ({status})", self.name);
                    self.record_failure(now);
                }
                Ok(None) => self.state = ManagedState::Running(child),
                Err(err) => {
                    eprintln!("gary supervise: failed to poll {}: {err}", self.name);
                    self.state = ManagedState::Running(child);
                }
            },
            ManagedState::Stopped => {
                if self.is_daemon || daemon_ready {
                    self.spawn(daemon_socket, now);
                }
            }
            ManagedState::BackingOff { retry_at } => {
                if now >= retry_at && (self.is_daemon || daemon_ready) {
                    self.spawn(daemon_socket, now);
                } else {
                    self.state = ManagedState::BackingOff { retry_at };
                }
            }
            ManagedState::External => self.state = ManagedState::External,
            ManagedState::GaveUp => self.state = ManagedState::GaveUp,
        }
    }
}

fn is_gary_app_running(socket_path: &Path) -> bool {
    let Ok(wire) = Request::Ping.encode_line() else {
        return false;
    };
    let Ok(raw) = request_line(socket_path, &wire, MAX_MESSAGE_BYTES, APP_PING_TIMEOUT) else {
        return false;
    };
    matches!(Response::decode_line(&raw), Ok(Response::Ok { .. }))
}

fn send_sigterm(pid: u32) {
    drop(
        Command::new("/bin/kill")
            .args(["-TERM", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    );
}

fn stop_children(children: &mut [(&'static str, Child)], grace: Duration) {
    if children.is_empty() {
        return;
    }
    for (_, child) in children.iter_mut() {
        if matches!(child.try_wait(), Ok(None)) {
            send_sigterm(child.id());
        }
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "supervisor shutdown waits a bounded grace period for SIGTERM exit"
    )]
    let deadline = std::time::Instant::now().checked_add(grace);
    loop {
        let mut any_running = false;
        for (_, child) in children.iter_mut() {
            if matches!(child.try_wait(), Ok(None)) {
                any_running = true;
            }
        }
        if !any_running {
            return;
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "supervisor shutdown checks grace deadline"
        )]
        if deadline.is_some_and(|dl| std::time::Instant::now() >= dl) {
            break;
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "supervisor shutdown polls exiting children briefly"
        )]
        std::thread::sleep(Duration::from_millis(25));
    }
    for (name, child) in children.iter_mut() {
        if matches!(child.try_wait(), Ok(None)) {
            eprintln!("gary supervise: escalating {name} to SIGKILL");
            drop(child.kill());
        }
        drop(child.wait());
    }
}

fn spawn_shutdown_watcher() -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    match install_shutdown_signals() {
        Ok(sig) => {
            let thread_flag = Arc::clone(&flag);
            let _handle = std::thread::Builder::new()
                .name("gary-supervise-signals".to_owned())
                .spawn(move || {
                    if sig.wait().is_ok() {
                        thread_flag.store(true, Ordering::SeqCst);
                    }
                });
        }
        Err(err) => {
            eprintln!("gary supervise: shutdown signal handler unavailable: {err}");
        }
    }
    flag
}

struct AppLaunch<'a> {
    exe: &'a Path,
    paths: &'a GaryPaths,
    daemon_socket: &'a Path,
    origin: std::time::Instant,
}

fn apply_supervisor_action(
    action: SupervisorAction,
    launch: &AppLaunch<'_>,
    app_slot: &mut AppSlot,
    started_app: &mut bool,
    sup: &mut Supervisor,
) -> Option<ProcessExit> {
    let mut pending = action;
    loop {
        match pending {
            SupervisorAction::SpawnChild => {
                match Command::new(launch.exe)
                    .args(supervisor_child_args_with_daemon(
                        launch.paths,
                        launch.daemon_socket,
                    ))
                    .spawn()
                {
                    Ok(child) => {
                        *started_app = true;
                        *app_slot = AppSlot::Running(child);
                        return None;
                    }
                    Err(err) => {
                        eprintln!("gary supervise: failed to spawn gary app: {err}");
                        pending = sup.on_child_exit(1, monotonic_since(launch.origin));
                    }
                }
            }
            SupervisorAction::WaitAndSpawn(delay) => {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "supervisor runner computes real monotonic respawn deadline"
                )]
                let at = std::time::Instant::now().checked_add(delay);
                *app_slot = AppSlot::WaitingToRespawn { at };
                return None;
            }
            SupervisorAction::RestoreDesktopAndExit(code) | SupervisorAction::Exit(code) => {
                return Some(code);
            }
            SupervisorAction::NoOp => return Some(ProcessExit::Ok),
        }
    }
}

/// Supervises `garyd` (reusing an already-running daemon if present), `gary app`,
/// `gary-launcher`, and `gary-theme` using explicit `binaries` and an injected shutdown flag.
///
/// Probes `paths.socket_path` first and returns [`ProcessExit::AlreadyRunning`] without spawning
/// children or calling `restore_after` when another `gary` instance already responds. Companion
/// overlays are spawned/respawned only when `garyd` responds to `BusRequest::Ping`.
#[must_use]
pub fn run_supervisor_with_binaries(
    paths: &GaryPaths,
    daemon_socket: &Path,
    binaries: StackBinaries,
    shutdown_requested: Arc<AtomicBool>,
    restore_after: impl FnOnce(),
) -> ProcessExit {
    if is_gary_app_running(&paths.socket_path) {
        return ProcessExit::AlreadyRunning;
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "supervisor process samples real monotonic clock for restart budget"
    )]
    let origin = std::time::Instant::now();

    let mut daemon: Option<ManagedCompanion> = None;
    if ping_daemon(daemon_socket).is_ok() {
        eprintln!(
            "gary supervise: reusing existing garyd at {}",
            daemon_socket.display()
        );
    } else if let Some(garyd_bin) = binaries.garyd {
        let mut managed = ManagedCompanion::new(
            "garyd",
            garyd_bin,
            garyd_child_args(paths, daemon_socket),
            true,
        );
        managed.spawn(daemon_socket, monotonic_since(origin));
        if managed.is_running() {
            let readiness = wait_for_garyd_ready(
                daemon_socket,
                GARYD_READY_TIMEOUT,
                GARYD_POLL_INTERVAL,
                || {
                    if shutdown_requested.load(Ordering::SeqCst) {
                        return Some("shutdown requested".to_owned());
                    }
                    managed.try_wait_early_exit(monotonic_since(origin))
                },
            );
            match readiness {
                ReadinessResult::Ready(_) => {}
                ReadinessResult::TimedOut { socket, last_error } => {
                    eprintln!(
                        "gary supervise: timed out waiting for garyd at {}: {last_error}",
                        socket.display()
                    );
                }
                ReadinessResult::Aborted(reason) => {
                    eprintln!("gary supervise: garyd startup aborted: {reason}");
                }
            }
        }
        daemon = Some(managed);
    }

    let mut companions: Vec<ManagedCompanion> = Vec::new();
    for (name, maybe_bin) in [
        ("gary-launcher", binaries.launcher),
        ("gary-theme", binaries.theme),
    ] {
        if let Some(bin) = maybe_bin {
            companions.push(ManagedCompanion::new(
                name,
                bin,
                companion_child_args(daemon_socket),
                false,
            ));
        }
    }

    let launch = AppLaunch {
        exe: &binaries.gary,
        paths,
        daemon_socket,
        origin,
    };
    let mut sup = Supervisor::new();
    let mut app_slot = AppSlot::Idle;
    let mut started_app = false;
    let exit_code = if shutdown_requested.load(Ordering::SeqCst) {
        ProcessExit::Ok
    } else if let Some(code) = apply_supervisor_action(
        sup.start(),
        &launch,
        &mut app_slot,
        &mut started_app,
        &mut sup,
    ) {
        code
    } else {
        loop {
            if shutdown_requested.load(Ordering::SeqCst) {
                break ProcessExit::Ok;
            }
            let now = monotonic_since(origin);

            let app_event = match &mut app_slot {
                AppSlot::Idle => None,
                AppSlot::Running(child) => match child.try_wait() {
                    Ok(Some(status)) => {
                        let code = status.code().unwrap_or(1);
                        app_slot = AppSlot::Idle;
                        Some(sup.on_child_exit(code, now))
                    }
                    Ok(None) => None,
                    Err(err) => {
                        eprintln!("gary supervise: failed to poll gary app: {err}");
                        None
                    }
                },
                AppSlot::WaitingToRespawn { at } => {
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "supervisor runner checks real monotonic respawn deadline"
                    )]
                    if at.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                        sup.on_pause_elapsed()
                    } else {
                        None
                    }
                }
            };
            if let Some(action) = app_event
                && let Some(code) = apply_supervisor_action(
                    action,
                    &launch,
                    &mut app_slot,
                    &mut started_app,
                    &mut sup,
                )
            {
                break code;
            }

            if let Some(d) = daemon.as_mut() {
                d.poll(daemon_socket, now, false);
            }
            let any_needs_ping = companions.iter().any(|c| c.needs_daemon_ping(now));
            let daemon_ready = any_needs_ping && ping_daemon(daemon_socket).is_ok();
            for comp in &mut companions {
                comp.poll(daemon_socket, now, daemon_ready);
            }

            #[expect(
                clippy::disallowed_methods,
                reason = "supervisor process sleeps briefly between child status polls"
            )]
            std::thread::sleep(SUPERVISOR_POLL_INTERVAL);
        }
    };

    let mut first_wave: Vec<(&'static str, Child)> = Vec::new();
    if let AppSlot::Running(child) = app_slot {
        first_wave.push(("gary app", child));
    }
    for comp in &mut companions {
        if let Some(child) = comp.take_child() {
            first_wave.push((comp.name, child));
        }
    }
    stop_children(&mut first_wave, SHUTDOWN_GRACE);

    if let Some(d) = daemon.as_mut()
        && let Some(child) = d.take_child()
    {
        let mut second_wave = [("garyd", child)];
        stop_children(&mut second_wave, SHUTDOWN_GRACE);
    }

    if started_app && exit_code != ProcessExit::AlreadyRunning {
        restore_after();
    }
    exit_code
}

/// Supervises `garyd` (reusing an already-running daemon if present), `gary app`,
/// `gary-launcher`, and `gary-theme` under the M11 crash supervisor.
#[must_use]
pub fn run_supervisor(
    paths: &GaryPaths,
    daemon_socket: &Path,
    restore_after: impl FnOnce(),
) -> ProcessExit {
    let Ok(exe) = std::env::current_exe() else {
        eprintln!("could not locate gary executable");
        return ProcessExit::Error;
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "binary lookup reads PATH once at supervisor startup"
    )]
    let path_var = std::env::var_os("PATH");
    let binaries = resolve_stack_binaries(&exe, path_var.as_deref());
    let shutdown_requested = spawn_shutdown_watcher();
    run_supervisor_with_binaries(
        paths,
        daemon_socket,
        binaries,
        shutdown_requested,
        restore_after,
    )
}
