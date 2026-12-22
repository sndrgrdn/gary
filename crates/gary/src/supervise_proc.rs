//! Child-process shutdown (`SIGTERM` -> grace -> `SIGKILL`) and `kqueue` exit waiting helpers.

use std::process::{Child, Command, Stdio};
use std::time::Duration;

use gary_macos::kqueue_watch::{ProcWaitEvent, ProcWatcher};

const FALLBACK_POLL_WAIT: Duration = Duration::from_millis(50);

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

pub(crate) fn stop_children(children: &mut [(&'static str, Child)], grace: Duration) {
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

pub(crate) fn wait_for_supervisor_event(
    watcher: Option<&ProcWatcher>,
    watched_app_pid: &mut Option<u32>,
    watched_daemon_pid: &mut Option<u32>,
    app_pid: Option<u32>,
    daemon_pid: Option<u32>,
    next_deadline: Option<std::time::Instant>,
) {
    let mut watch_failed = false;
    if let Some(w) = watcher {
        let sync_watch = |slot: &mut Option<u32>, pid: Option<u32>, failed: &mut bool| match pid {
            Some(p) if *slot != Some(p) => {
                if w.watch_pid(p) {
                    *slot = Some(p);
                } else {
                    *failed = true;
                }
            }
            None => *slot = None,
            Some(_) => {}
        };
        sync_watch(watched_app_pid, app_pid, &mut watch_failed);
        sync_watch(watched_daemon_pid, daemon_pid, &mut watch_failed);
    }

    let mut wait_for = next_deadline.map(|dl| {
        #[expect(
            clippy::disallowed_methods,
            reason = "supervisor computes remaining bounded backoff delay for kevent"
        )]
        dl.saturating_duration_since(std::time::Instant::now())
    });
    if watch_failed {
        wait_for = Some(wait_for.map_or(FALLBACK_POLL_WAIT, |d| d.min(FALLBACK_POLL_WAIT)));
    }
    if let Some(w) = watcher {
        match w.wait(wait_for) {
            ProcWaitEvent::Exited(pid) => {
                if *watched_app_pid == Some(pid) {
                    *watched_app_pid = None;
                }
                if *watched_daemon_pid == Some(pid) {
                    *watched_daemon_pid = None;
                }
            }
            ProcWaitEvent::Failed => {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "fallback sleep if kqueue wait fails"
                )]
                std::thread::sleep(wait_for.unwrap_or(FALLBACK_POLL_WAIT));
            }
            ProcWaitEvent::Woken | ProcWaitEvent::Timeout => {}
        }
    } else {
        #[expect(
            clippy::disallowed_methods,
            reason = "fallback sleep only when kqueue is unavailable"
        )]
        std::thread::sleep(wait_for.unwrap_or(FALLBACK_POLL_WAIT));
    }
}
