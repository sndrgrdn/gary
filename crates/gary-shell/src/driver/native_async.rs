//! Bounded non-blocking async host-effect runner for native `GaryPlugin` instances.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use gary_plugin_sdk::{AsyncResult, RequestId};
use gary_types::{CapabilityName, Platform, PluginId};

use crate::driver::state::{WakeSlot, fire_wake};

pub(crate) struct NativeAsyncCompletion {
    pub plugin: PluginId,
    pub id: RequestId,
    pub refresh: Option<CapabilityName>,
    pub result: Result<AsyncResult, String>,
}

pub(crate) struct NativeAsyncRunner {
    background: bool,
    tx: Sender<NativeAsyncCompletion>,
    rx: Receiver<NativeAsyncCompletion>,
    pending: Arc<AtomicUsize>,
    wake: WakeSlot,
}

impl NativeAsyncRunner {
    pub(crate) fn new(wake: WakeSlot) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            background: false,
            tx,
            rx,
            pending: Arc::new(AtomicUsize::new(0)),
            wake,
        }
    }

    pub(crate) fn set_background(&mut self, enabled: bool) {
        self.background = enabled;
    }

    pub(crate) fn has_pending(&self) -> bool {
        self.pending.load(Ordering::Acquire) > 0
    }

    pub(crate) fn drain(&self) -> Vec<NativeAsyncCompletion> {
        let mut out = Vec::new();
        while let Ok(item) = self.rx.try_recv() {
            out.push(item);
        }
        if !out.is_empty() {
            self.pending.fetch_sub(out.len(), Ordering::AcqRel);
        }
        out
    }

    fn run(
        &self,
        plugin: PluginId,
        id: RequestId,
        label: &'static str,
        refresh: Option<CapabilityName>,
        work: impl FnOnce() -> Result<AsyncResult, String> + Send + 'static,
    ) {
        let tx = self.tx.clone();
        let pending = Arc::clone(&self.pending);
        let wake = self.wake.clone();
        if !self.background {
            let result = work();
            pending.fetch_add(1, Ordering::AcqRel);
            drop(tx.send(NativeAsyncCompletion {
                plugin,
                id,
                refresh,
                result,
            }));
            fire_wake(&wake);
            return;
        }
        let plugin_for_err = plugin.clone();
        let tx_for_err = self.tx.clone();
        let pending_for_err = Arc::clone(&self.pending);
        let wake_for_err = self.wake.clone();
        if let Err(err) = std::thread::Builder::new()
            .name(format!("gary-{label}"))
            .spawn(move || {
                let result = work();
                pending.fetch_add(1, Ordering::AcqRel);
                drop(tx.send(NativeAsyncCompletion {
                    plugin,
                    id,
                    refresh,
                    result,
                }));
                fire_wake(&wake);
            })
        {
            pending_for_err.fetch_add(1, Ordering::AcqRel);
            drop(tx_for_err.send(NativeAsyncCompletion {
                plugin: plugin_for_err,
                id,
                refresh,
                result: Err(format!("{label} thread failed: {err}")),
            }));
            fire_wake(&wake_for_err);
        }
    }

    pub(crate) fn run_wifi_scan(
        &self,
        plugin: PluginId,
        id: RequestId,
        platform: std::sync::Arc<dyn Platform>,
    ) {
        self.run(
            plugin,
            id,
            "wifi-scan",
            Some(CapabilityName::WiFi),
            move || platform.wifi_scan().map(AsyncResult::WifiScan),
        );
    }

    pub(crate) fn run_load_airplay(
        &self,
        plugin: PluginId,
        id: RequestId,
        platform: std::sync::Arc<dyn Platform>,
    ) {
        self.run(
            plugin,
            id,
            "airplay-load",
            Some(CapabilityName::Audio),
            move || platform.airplay_targets().map(AsyncResult::AirplayTargets),
        );
    }

    pub(crate) fn run_action(
        &self,
        plugin: PluginId,
        id: RequestId,
        label: &'static str,
        refresh: Option<CapabilityName>,
        task: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) {
        self.run(plugin, id, label, refresh, move || {
            task().map(|()| AsyncResult::Unit)
        });
    }

    pub(crate) fn run_detached(&self, label: &'static str, work: impl FnOnce() + Send + 'static) {
        if !self.background {
            work();
            return;
        }
        drop(
            std::thread::Builder::new()
                .name(format!("gary-{label}"))
                .spawn(work),
        );
    }
}
