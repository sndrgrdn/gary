//! Full-stack supervisor helpers: sibling binary resolution, child args, readiness ping, and
//! explicit companion restart backoff state machine.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gary_config::GaryPaths;
use gary_core::{Supervisor, SupervisorAction};
use gary_macos::kqueue_watch::{ProcWake, ProcWatcher};
use gary_macos::signals::install_shutdown_signals;
use gary_protocol::{MAX_MESSAGE_BYTES, ProcessExit, Request, Response};
use gary_shell::monotonic_since;
use gary_socket::request_line;
use gary_types::{Instant, InvariantViolation, RestartBudget, RestartOutcome};
use garyd_core::ClientId;

use crate::daemon_cli::ping_daemon;
use crate::paths::supervisor_child_args_with_daemon;
use crate::supervise_proc::{stop_children, wait_for_supervisor_event};

const COMPANION_BASE_BACKOFF: Duration = Duration::from_secs(1);
const COMPANION_MAX_BACKOFF: Duration = Duration::from_secs(30);
const APP_PING_TIMEOUT: Duration = Duration::from_millis(250);
const GARYD_READY_TIMEOUT: Duration = Duration::from_secs(5);
const GARYD_POLL_INTERVAL: Duration = Duration::from_millis(50);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// Resolved executable paths for the managed desktop stack (`gary` + `garyd`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackBinaries {
    pub gary: PathBuf,
    pub garyd: Option<PathBuf>,
}

fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111 != 0))
}

/// Resolves `name` beside `exe_path` (or its canonical target), falling back to directories
/// listed in `path_var`.
#[must_use]
pub fn resolve_binary(name: &str, exe_path: &Path, path_var: Option<&OsStr>) -> Option<PathBuf> {
    if let Some(dir) = exe_path.parent() {
        let sibling = dir.join(name);
        if is_executable_file(&sibling) {
            return Some(sibling);
        }
    }
    if let Ok(canon) = fs::canonicalize(exe_path)
        && let Some(dir) = canon.parent()
    {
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

/// Resolves `garyd` beside `exe_path` or on `path_var`.
#[must_use]
pub fn resolve_stack_binaries(exe_path: &Path, path_var: Option<&OsStr>) -> StackBinaries {
    StackBinaries {
        gary: exe_path.to_path_buf(),
        garyd: resolve_binary("garyd", exe_path, path_var),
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

/// Explicit lifecycle state of a supervised daemon process (`garyd`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompanionState {
    Stopped,
    External,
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

/// Bounded-backoff restart controller for a supervised helper process in `gary supervise`.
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

    /// Marks the process ready to spawn initially from `Stopped`.
    #[must_use]
    pub fn start(&mut self) -> CompanionAction {
        match self.state {
            CompanionState::Stopped => {
                self.state = CompanionState::Running;
                CompanionAction::Spawn
            }
            CompanionState::External | CompanionState::Running | CompanionState::GaveUp => {
                CompanionAction::NoOp
            }
            CompanionState::BackingOff { retry_at } => CompanionAction::WaitUntil(retry_at),
        }
    }

    /// Marks the process as externally managed so the supervisor never spawns or restarts it.
    pub fn mark_external(&mut self) {
        self.state = CompanionState::External;
    }

    /// Records a child exit or spawn failure at `now`, scheduling a bounded backoff restart or
    /// giving up when the sliding-window budget is exhausted.
    #[must_use]
    pub fn on_exit(&mut self, now: Instant) -> CompanionAction {
        match self.state {
            CompanionState::Stopped | CompanionState::External | CompanionState::GaveUp => {
                CompanionAction::NoOp
            }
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
            CompanionState::Stopped
            | CompanionState::External
            | CompanionState::Running
            | CompanionState::GaveUp => CompanionAction::NoOp,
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

struct ManagedDaemon {
    name: &'static str,
    bin: PathBuf,
    args: Vec<OsString>,
    supervisor: CompanionSupervisor,
    child: Option<Child>,
}

impl ManagedDaemon {
    fn new(name: &'static str, bin: PathBuf, args: Vec<OsString>) -> Self {
        Self {
            name,
            bin,
            args,
            supervisor: CompanionSupervisor::new(),
            child: None,
        }
    }

    fn is_running(&self) -> bool {
        matches!(self.supervisor.state(), CompanionState::Running) && self.child.is_some()
    }

    fn record_failure(&mut self, now: Instant) {
        if self.supervisor.on_exit(now) == CompanionAction::NoOp
            && self.supervisor.state() == CompanionState::GaveUp
        {
            eprintln!("gary supervise: giving up on {}", self.name);
        }
    }

    fn try_wait_early_exit(&mut self, now: Instant) -> Option<String> {
        let child = self.child.as_mut()?;
        match child.try_wait() {
            Ok(Some(status)) => {
                self.child = None;
                self.record_failure(now);
                Some(format!("{} exited early ({status})", self.name))
            }
            Ok(None) | Err(_) => None,
        }
    }

    fn take_child(self) -> Option<Child> {
        self.child
    }

    fn spawn(&mut self, daemon_socket: &Path, now: Instant) {
        if ping_daemon(daemon_socket).is_ok() {
            self.child = None;
            self.supervisor.mark_external();
            return;
        }
        match Command::new(&self.bin).args(&self.args).spawn() {
            Ok(child) => self.child = Some(child),
            Err(err) => {
                eprintln!(
                    "gary supervise: failed to spawn {} ({}): {err}",
                    self.name,
                    self.bin.display()
                );
                self.child = None;
                self.record_failure(now);
            }
        }
    }

    fn start(&mut self, daemon_socket: &Path, now: Instant) {
        if self.supervisor.start() == CompanionAction::Spawn {
            self.spawn(daemon_socket, now);
        }
    }

    fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    fn next_deadline(&self, origin: std::time::Instant) -> Option<std::time::Instant> {
        match self.supervisor.state() {
            CompanionState::BackingOff { retry_at } => {
                origin.checked_add(Duration::from_nanos(retry_at.as_nanos()))
            }
            CompanionState::Stopped
            | CompanionState::External
            | CompanionState::Running
            | CompanionState::GaveUp => None,
        }
    }

    fn poll(&mut self, daemon_socket: &Path, now: Instant) {
        match self.supervisor.state() {
            CompanionState::Running => {
                let Some(child) = self.child.as_mut() else {
                    self.record_failure(now);
                    return;
                };
                match child.try_wait() {
                    Ok(Some(status)) => {
                        eprintln!("gary supervise: {} exited ({status})", self.name);
                        self.child = None;
                        self.record_failure(now);
                    }
                    Ok(None) => {}
                    Err(err) => {
                        eprintln!("gary supervise: failed to poll {}: {err}", self.name);
                    }
                }
            }
            CompanionState::Stopped => self.start(daemon_socket, now),
            CompanionState::BackingOff { .. } => {
                if self.supervisor.poll(now) == CompanionAction::Spawn {
                    self.spawn(daemon_socket, now);
                }
            }
            CompanionState::External | CompanionState::GaveUp => {}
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

fn spawn_shutdown_watcher(wake: Option<ProcWake>) -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    match install_shutdown_signals() {
        Ok(sig) => {
            let thread_flag = Arc::clone(&flag);
            let _handle = std::thread::Builder::new()
                .name("gary-supervise-signals".to_owned())
                .spawn(move || {
                    if sig.wait().is_ok() {
                        thread_flag.store(true, Ordering::SeqCst);
                        if let Some(w) = wake {
                            w.wake();
                        }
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

/// Supervises `garyd` (reusing an already-running daemon if present) and `gary app` using
/// explicit `binaries` and an injected shutdown flag.
///
/// Probes `paths.socket_path` first and returns [`ProcessExit::AlreadyRunning`] without spawning
/// children or calling `restore_after` when another `gary` instance already responds.
#[must_use]
pub fn run_supervisor_with_binaries(
    paths: &GaryPaths,
    daemon_socket: &Path,
    binaries: StackBinaries,
    shutdown_requested: Arc<AtomicBool>,
    restore_after: impl FnOnce(),
) -> ProcessExit {
    run_supervisor_with_watcher(
        paths,
        daemon_socket,
        binaries,
        shutdown_requested,
        None,
        restore_after,
    )
}

fn run_supervisor_with_watcher(
    paths: &GaryPaths,
    daemon_socket: &Path,
    binaries: StackBinaries,
    shutdown_requested: Arc<AtomicBool>,
    proc_watcher: Option<ProcWatcher>,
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
    let watcher = proc_watcher.or_else(ProcWatcher::new);
    let mut watched_app_pid: Option<u32> = None;
    let mut watched_daemon_pid: Option<u32> = None;

    let mut daemon: Option<ManagedDaemon> = None;
    if ping_daemon(daemon_socket).is_ok() {
        eprintln!(
            "gary supervise: reusing existing garyd at {}",
            daemon_socket.display()
        );
    } else if let Some(garyd_bin) = binaries.garyd {
        let mut managed =
            ManagedDaemon::new("garyd", garyd_bin, garyd_child_args(paths, daemon_socket));
        managed.start(daemon_socket, monotonic_since(origin));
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
                        watched_app_pid = None;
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
                d.poll(daemon_socket, now);
            }

            let app_pid = match &app_slot {
                AppSlot::Running(c) => Some(c.id()),
                AppSlot::Idle | AppSlot::WaitingToRespawn { .. } => None,
            };
            let app_deadline = match app_slot {
                AppSlot::WaitingToRespawn { at } => at,
                AppSlot::Idle | AppSlot::Running(_) => None,
            };
            let daemon_deadline = daemon.as_ref().and_then(|d| d.next_deadline(origin));
            let next_deadline = match (app_deadline, daemon_deadline) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            wait_for_supervisor_event(
                watcher.as_ref(),
                &mut watched_app_pid,
                &mut watched_daemon_pid,
                app_pid,
                daemon.as_ref().and_then(ManagedDaemon::pid),
                next_deadline,
            );
        }
    };

    if let AppSlot::Running(child) = app_slot {
        let mut first_wave = [("gary app", child)];
        stop_children(&mut first_wave, SHUTDOWN_GRACE);
    }

    if let Some(d) = daemon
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

/// Supervises `garyd` (reusing an already-running daemon if present) and `gary app` under the
/// M11 crash supervisor.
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
    let watcher = ProcWatcher::new();
    let wake = watcher.as_ref().map(ProcWatcher::wake_handle);
    let shutdown_requested = spawn_shutdown_watcher(wake);
    run_supervisor_with_watcher(
        paths,
        daemon_socket,
        binaries,
        shutdown_requested,
        watcher,
        restore_after,
    )
}
