//! In-memory capability-checking mock host with queued async completions and timer tracking.

use std::collections::{BTreeMap, BTreeSet};

use gary_types::{
    AirPlayTarget, AudioScope, AwakeMode, CapabilityName, InvariantViolation, MediaCommand,
    WifiNetwork,
};

use crate::effects::HostEffect;
use crate::plugin::{AsyncResult, GaryPlugin, RuntimeError};
use crate::scalars::{Millis, Percent, RequestId};

/// In-memory mock host recording [`HostEffect`]s, enforcing capabilities, and queuing async work.
pub struct MockHost {
    pub allowed_capabilities: BTreeSet<CapabilityName>,
    pub airplay_targets: Vec<AirPlayTarget>,
    pub wifi_networks: Vec<WifiNetwork>,
    pub power_awake: AwakeMode,
    pub last_audio_volume: Option<(Percent, AudioScope)>,
    pub last_audio_muted: Option<(bool, AudioScope)>,
    pub last_brightness: Option<Percent>,
    pub last_media_command: Option<MediaCommand>,
    pub pending_async: BTreeMap<RequestId, HostEffect>,
    pub active_timers: BTreeMap<u64, Millis>,
    pub recorded_effects: Vec<HostEffect>,
    pub logs: Vec<String>,
}

impl Default for MockHost {
    fn default() -> Self {
        Self::new()
    }
}

impl MockHost {
    /// Creates a mock host with no capabilities granted until configured.
    #[must_use]
    pub fn new() -> Self {
        Self::with_capabilities(BTreeSet::new())
    }

    /// Creates a mock host allowing exactly `P::CAPABILITIES`.
    #[must_use]
    pub fn for_plugin<P: GaryPlugin>() -> Self {
        Self::with_capabilities(P::CAPABILITIES.iter().copied().collect())
    }

    /// Creates a mock host allowing exactly `allowed_capabilities`.
    #[must_use]
    pub fn with_capabilities(allowed_capabilities: BTreeSet<CapabilityName>) -> Self {
        Self {
            allowed_capabilities,
            airplay_targets: vec![AirPlayTarget {
                name: "Living Room".to_owned(),
                selected: false,
            }],
            wifi_networks: vec![
                WifiNetwork {
                    ssid: Some("Home".to_owned()),
                    bssid: Some("00:11:22:33:44:55".to_owned()),
                    rssi: -52,
                    noise: -90,
                    channel: Some(36),
                    secure: true,
                    known: true,
                },
                WifiNetwork {
                    ssid: Some("Guest".to_owned()),
                    bssid: None,
                    rssi: -68,
                    noise: -92,
                    channel: Some(6),
                    secure: false,
                    known: false,
                },
            ],
            power_awake: AwakeMode::Off,
            last_audio_volume: None,
            last_audio_muted: None,
            last_brightness: None,
            last_media_command: None,
            pending_async: BTreeMap::new(),
            active_timers: BTreeMap::new(),
            recorded_effects: Vec::new(),
            logs: Vec::new(),
        }
    }

    /// Validates, records, and applies host effects, queuing async effects for later completion.
    pub fn ingest(&mut self, effects: Vec<HostEffect>) -> Result<(), RuntimeError> {
        for effect in effects {
            if let Some(cap) = effect.required_capability()
                && !self.allowed_capabilities.contains(&cap)
            {
                return Err(RuntimeError::UndeclaredCapability(cap));
            }
            self.recorded_effects.push(effect.clone());

            if let Some(id) = effect.async_request_id() {
                self.pending_async.insert(id, effect);
                continue;
            }

            match effect {
                HostEffect::SurfaceSummon(_)
                | HostEffect::SurfaceHide(_)
                | HostEffect::SurfaceToggle(_)
                | HostEffect::AudioSetDefaultDevice { .. }
                | HostEffect::BluetoothSetPower(_)
                | HostEffect::BluetoothDiscover(_)
                | HostEffect::BluetoothRequestAccess
                | HostEffect::NowPlayingSeek(_)
                | HostEffect::WifiSetPower(_)
                | HostEffect::WifiRequestLocation
                | HostEffect::PowerExecute(_)
                | HostEffect::ReloadConfig => {}
                HostEffect::TimerSet { token, delay } => {
                    self.active_timers.insert(token, delay);
                }
                HostEffect::TimerCancel(token) => {
                    self.active_timers.remove(&token);
                }
                HostEffect::AudioSetVolume { volume, scope } => {
                    self.last_audio_volume = Some((volume, scope));
                }
                HostEffect::AudioSetMuted { muted, scope } => {
                    self.last_audio_muted = Some((muted, scope));
                }
                HostEffect::BrightnessSet { level, .. } => {
                    self.last_brightness = Some(level);
                }
                HostEffect::NowPlayingControl(cmd) => {
                    self.last_media_command = Some(cmd);
                }
                HostEffect::PowerSetAwake(mode) => {
                    self.power_awake = mode;
                }
                HostEffect::LogInfo(msg) => self.logs.push(format!("INFO: {msg}")),
                HostEffect::LogWarn(msg) => self.logs.push(format!("WARN: {msg}")),
                HostEffect::LogError(msg) => self.logs.push(format!("ERROR: {msg}")),
                HostEffect::AudioLoadAirplay(_)
                | HostEffect::AudioSelectAirplay { .. }
                | HostEffect::BluetoothConnect { .. }
                | HostEffect::BluetoothDisconnect { .. }
                | HostEffect::BluetoothPair { .. }
                | HostEffect::WifiScan(_)
                | HostEffect::WifiJoin { .. }
                | HostEffect::WifiForget { .. } => {}
            }
        }
        Ok(())
    }

    /// Returns queued async request IDs in deterministic ascending order.
    #[must_use]
    pub fn pending_async_ids(&self) -> Vec<RequestId> {
        self.pending_async.keys().copied().collect()
    }

    /// Builds the fixture `Ok(AsyncResult)` for queued request `id` without mutating host state.
    #[must_use]
    pub fn peek_async_ok(&self, id: RequestId) -> Option<AsyncResult> {
        let effect = self.pending_async.get(&id)?;
        let result = match effect {
            HostEffect::AudioLoadAirplay(_) => {
                AsyncResult::AirplayTargets(self.airplay_targets.clone())
            }
            HostEffect::WifiScan(_) => AsyncResult::WifiScan(self.wifi_networks.clone()),
            HostEffect::AudioSelectAirplay { .. }
            | HostEffect::BluetoothConnect { .. }
            | HostEffect::BluetoothDisconnect { .. }
            | HostEffect::BluetoothPair { .. }
            | HostEffect::WifiJoin { .. }
            | HostEffect::WifiForget { .. }
            | HostEffect::PowerExecute(_)
            | HostEffect::SurfaceSummon(_)
            | HostEffect::SurfaceHide(_)
            | HostEffect::SurfaceToggle(_)
            | HostEffect::TimerSet { .. }
            | HostEffect::TimerCancel(_)
            | HostEffect::AudioSetVolume { .. }
            | HostEffect::AudioSetMuted { .. }
            | HostEffect::AudioSetDefaultDevice { .. }
            | HostEffect::BrightnessSet { .. }
            | HostEffect::BluetoothSetPower(_)
            | HostEffect::BluetoothDiscover(_)
            | HostEffect::BluetoothRequestAccess
            | HostEffect::NowPlayingControl(_)
            | HostEffect::NowPlayingSeek(_)
            | HostEffect::WifiSetPower(_)
            | HostEffect::WifiRequestLocation
            | HostEffect::PowerSetAwake(_)
            | HostEffect::LogInfo(_)
            | HostEffect::LogWarn(_)
            | HostEffect::LogError(_)
            | HostEffect::ReloadConfig => AsyncResult::Unit,
        };
        Some(result)
    }

    /// Removes queued async effect `id` and applies any completion side effects.
    pub fn commit_async_ok(&mut self, id: RequestId) {
        if let Some(HostEffect::AudioSelectAirplay { name, .. }) = self.pending_async.remove(&id) {
            for target in &mut self.airplay_targets {
                target.selected = target.name == name;
            }
        }
    }

    /// Removes queued async effect `id` and produces its fixture `Ok(AsyncResult)`.
    #[must_use]
    pub fn take_async_ok(&mut self, id: RequestId) -> Option<Result<AsyncResult, String>> {
        let result = self.peek_async_ok(id)?;
        self.commit_async_ok(id);
        Some(Ok(result))
    }

    /// Removes queued async effect `id` and produces `Err(message)`.
    #[must_use]
    pub fn take_async_err(
        &mut self,
        id: RequestId,
        message: impl Into<String>,
    ) -> Option<Result<AsyncResult, String>> {
        self.pending_async
            .remove(&id)
            .is_some()
            .then(|| Err(message.into()))
    }

    /// Verifies mock host invariants across active timers and pending async requests.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        if self.active_timers.contains_key(&0) {
            return Err(InvariantViolation::new(
                "MockHost",
                "timer token 0 is invalid",
            ));
        }
        for (&id, effect) in &self.pending_async {
            if effect.async_request_id() != Some(id) {
                return Err(InvariantViolation::new(
                    "MockHost",
                    format!("pending async key {id} does not match effect request id"),
                ));
            }
        }
        Ok(())
    }
}
