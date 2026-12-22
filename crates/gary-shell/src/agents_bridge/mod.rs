//! Background quota-polling bridge for the compiled-in `gary.agents` plugin.

mod collectors;
mod parse;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gary_types::{AgentProblemKind, AgentProviderId, AgentProviderSnapshot, AgentsSnapshot};

use crate::driver::{WakeSlot, fire_wake};

const POLL_INTERVAL: Duration = Duration::from_secs(5 * 60);
const STALE_AFTER_SECS: i64 = 60;

enum BridgeCmd {
    Refresh {
        force: bool,
    },
    SetEnabled {
        provider: AgentProviderId,
        enabled: bool,
    },
    Stop,
}

pub(crate) struct AgentsBridge {
    latest: Arc<Mutex<Option<AgentsSnapshot>>>,
    cmd_tx: Option<mpsc::Sender<BridgeCmd>>,
}

impl AgentsBridge {
    pub(crate) fn start(state_path: PathBuf, wake: WakeSlot) -> Self {
        let latest = Arc::new(Mutex::new(None));
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let l = Arc::clone(&latest);
        drop(
            thread::Builder::new()
                .name("gary-agents-bridge".to_owned())
                .spawn(move || run_loop(state_path, l, cmd_rx, wake)),
        );
        Self {
            latest,
            cmd_tx: Some(cmd_tx),
        }
    }

    pub(crate) fn drain(&self) -> Option<AgentsSnapshot> {
        let mut guard = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
        guard.take()
    }

    pub(crate) fn request_refresh(&self, force: bool) {
        if let Some(tx) = &self.cmd_tx {
            drop(tx.send(BridgeCmd::Refresh { force }));
        }
    }

    pub(crate) fn set_enabled(&self, provider: AgentProviderId, enabled: bool) {
        if let Some(tx) = &self.cmd_tx {
            drop(tx.send(BridgeCmd::SetEnabled { provider, enabled }));
        }
    }
}

impl Drop for AgentsBridge {
    fn drop(&mut self) {
        if let Some(tx) = self.cmd_tx.take() {
            drop(tx.send(BridgeCmd::Stop));
        }
    }
}

fn now_unix_secs() -> i64 {
    #[expect(
        clippy::disallowed_methods,
        reason = "AgentsBridge background worker timestamps real quota fetches"
    )]
    let dur = SystemTime::now().duration_since(UNIX_EPOCH);
    dur.map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

fn default_snapshot() -> AgentsSnapshot {
    AgentsSnapshot {
        checked_at_unix: 0,
        providers: AgentProviderId::ALL
            .into_iter()
            .map(|id| AgentProviderSnapshot {
                id,
                enabled: true,
                plan: None,
                windows: Vec::new(),
                fetched_at_unix: None,
                problem: None,
            })
            .collect(),
    }
}

fn load_snapshot(path: &Path) -> AgentsSnapshot {
    let Ok(bytes) = fs::read(path) else {
        return default_snapshot();
    };
    let Ok(mut snap) = serde_json::from_slice::<AgentsSnapshot>(&bytes) else {
        return default_snapshot();
    };
    let mut normalized = default_snapshot();
    normalized.checked_at_unix = snap.checked_at_unix;
    for target in &mut normalized.providers {
        if let Some(pos) = snap.providers.iter().position(|p| p.id == target.id) {
            *target = snap.providers.swap_remove(pos);
        }
    }
    normalized
}

fn publish(latest: &Arc<Mutex<Option<AgentsSnapshot>>>, wake: &WakeSlot, snap: &AgentsSnapshot) {
    let prev = {
        let mut guard = latest.lock().unwrap_or_else(PoisonError::into_inner);
        guard.replace(snap.clone())
    };
    drop(prev);
    fire_wake(wake);
}

fn save_snapshot(path: &Path, snap: &AgentsSnapshot) {
    drop(gary_config::atomic::write_json_atomic(path, snap));
}

fn is_backing_off(p: &AgentProviderSnapshot, now_unix: i64) -> bool {
    matches!(
        &p.problem,
        Some(prob)
            if prob.kind == AgentProblemKind::RateLimited
                && prob.retry_at_unix.is_some_and(|until| until > now_unix)
    )
}

fn collect_targets(snap: &mut AgentsSnapshot, targets: &[AgentProviderId], now_unix: i64) {
    if targets.is_empty() {
        return;
    }
    let results: Vec<(
        AgentProviderId,
        Result<parse::CollectedUsage, gary_types::AgentProblem>,
    )> = thread::scope(|scope| {
        let handles: Vec<_> = targets
            .iter()
            .map(|&id| scope.spawn(move || (id, collectors::collect_provider(id, now_unix))))
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    snap.checked_at_unix = now_unix;
    for (id, res) in results {
        if let Some(slot) = snap.providers.iter_mut().find(|p| p.id == id) {
            match res {
                Ok(usage) => {
                    slot.plan = usage.plan;
                    slot.windows = usage.windows;
                    slot.fetched_at_unix = Some(now_unix);
                    slot.problem = None;
                }
                Err(prob) => {
                    slot.problem = Some(prob);
                }
            }
        }
    }
}

fn run_loop(
    state_path: PathBuf,
    latest: Arc<Mutex<Option<AgentsSnapshot>>>,
    cmd_rx: mpsc::Receiver<BridgeCmd>,
    wake: WakeSlot,
) {
    let mut snap = load_snapshot(&state_path);
    publish(&latest, &wake, &snap);

    let do_refresh = |snap: &mut AgentsSnapshot, force: bool| {
        let now = now_unix_secs();
        if !force && now.saturating_sub(snap.checked_at_unix) < STALE_AFTER_SECS {
            return;
        }
        let targets: Vec<AgentProviderId> = snap
            .providers
            .iter()
            .filter(|p| p.enabled && !is_backing_off(p, now))
            .map(|p| p.id)
            .collect();
        if targets.is_empty() {
            return;
        }
        collect_targets(snap, &targets, now);
        save_snapshot(&state_path, snap);
        publish(&latest, &wake, snap);
    };

    do_refresh(&mut snap, false);

    loop {
        match cmd_rx.recv_timeout(POLL_INTERVAL) {
            Ok(BridgeCmd::Refresh { force }) => {
                do_refresh(&mut snap, force);
            }
            Ok(BridgeCmd::SetEnabled { provider, enabled }) => {
                let mut changed = false;
                if let Some(slot) = snap.providers.iter_mut().find(|p| p.id == provider)
                    && slot.enabled != enabled
                {
                    slot.enabled = enabled;
                    changed = true;
                }
                if changed {
                    save_snapshot(&state_path, &snap);
                    publish(&latest, &wake, &snap);
                    let now = now_unix_secs();
                    if enabled
                        && snap
                            .providers
                            .iter()
                            .find(|p| p.id == provider)
                            .is_some_and(|p| !is_backing_off(p, now))
                    {
                        collect_targets(&mut snap, &[provider], now);
                        save_snapshot(&state_path, &snap);
                        publish(&latest, &wake, &snap);
                    }
                }
            }
            Ok(BridgeCmd::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                do_refresh(&mut snap, true);
            }
        }
    }
}
