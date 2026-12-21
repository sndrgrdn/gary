//! Capability-gated WIT host trait implementations and deterministic WASI stubs for [`SlotState`].

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use gary_types::{CapabilityName, Platform, Topic};
use wasmtime::component::ResourceTable;
use wasmtime::{StoreLimits, StoreLimitsBuilder};
use wasmtime_wasi::{
    Deterministic, HostMonotonicClock, HostWallClock, WasiCtx, WasiCtxBuilder, WasiCtxView,
    WasiView,
};

use super::gary::plugin::{
    audio, battery, bluetooth, brightness, clock, events, focus, log, now_playing, power, surface,
    timer, ui, wifi,
};
use super::{HostCommand, MAX_COMMANDS_PER_CALL, MAX_LOG_BYTES, MAX_LOGS};
use crate::convert::{
    audio_scope_from_wit, awake_mode_from_wit, now_playing_command_from_wit, power_action_from_wit,
};

const STORE_MAX_MEMORY_BYTES: usize = 64 * 1024 * 1024;
const STORE_MAX_TABLE_ELEMENTS: usize = 10_000;
const STORE_MAX_INSTANCES: usize = 16;

struct DeterministicWallClock;

impl HostWallClock for DeterministicWallClock {
    fn resolution(&self) -> Duration {
        Duration::from_millis(1)
    }

    fn now(&self) -> Duration {
        Duration::ZERO
    }
}

struct DeterministicMonotonicClock;

impl HostMonotonicClock for DeterministicMonotonicClock {
    fn resolution(&self) -> u64 {
        1_000_000
    }

    fn now(&self) -> u64 {
        0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LogLevel {
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

pub(super) struct LogEntry {
    pub(super) level: LogLevel,
    pub(super) message: String,
}

pub(super) struct SlotState {
    wasi: WasiCtx,
    table: ResourceTable,
    pub(super) limits: StoreLimits,
    pub(super) platform: Arc<dyn Platform>,
    pub(super) allowed_uses: BTreeSet<CapabilityName>,
    pub(super) subscribed_topics: BTreeSet<Topic>,
    pub(super) now_playing_artwork: Option<String>,
    pub(super) holder: String,
    pub(super) commands: Vec<HostCommand>,
    pub(super) next_timer_token: u64,
    pub(super) logs: Vec<LogEntry>,
}

impl SlotState {
    pub(super) fn new(
        holder: String,
        platform: Arc<dyn Platform>,
        allowed_uses: BTreeSet<CapabilityName>,
        subscribed_topics: BTreeSet<Topic>,
    ) -> Self {
        let mut wasi_builder = WasiCtxBuilder::new();
        wasi_builder
            .wall_clock(DeterministicWallClock)
            .monotonic_clock(DeterministicMonotonicClock)
            .secure_random(Deterministic::new(vec![0u8; 32]))
            .insecure_random(Deterministic::new(vec![0u8; 32]))
            .insecure_random_seed(0);
        let limits = StoreLimitsBuilder::new()
            .memory_size(STORE_MAX_MEMORY_BYTES)
            .table_elements(STORE_MAX_TABLE_ELEMENTS)
            .instances(STORE_MAX_INSTANCES)
            .build();
        Self {
            wasi: wasi_builder.build(),
            table: ResourceTable::new(),
            limits,
            platform,
            allowed_uses,
            subscribed_topics,
            now_playing_artwork: None,
            holder,
            commands: Vec::new(),
            next_timer_token: 1,
            logs: Vec::new(),
        }
    }

    fn require_cap(&self, cap: CapabilityName) -> Result<(), String> {
        if self.allowed_uses.contains(&cap) {
            Ok(())
        } else {
            Err(format!(
                "capability \"{}\" is not declared in manifest.uses",
                cap.as_str()
            ))
        }
    }

    fn push_command_bounded(&mut self, cmd: HostCommand) -> bool {
        if self.commands.len() >= MAX_COMMANDS_PER_CALL {
            return false;
        }
        self.commands.push(cmd);
        true
    }

    fn push_checked_command(&mut self, cmd: HostCommand) -> Result<(), String> {
        if self.push_command_bounded(cmd) {
            Ok(())
        } else {
            Err("host command queue limit exceeded".to_owned())
        }
    }

    fn queue_cap_command(&mut self, cap: CapabilityName, cmd: HostCommand) -> Result<(), String> {
        self.require_cap(cap)?;
        self.push_checked_command(cmd)
    }

    fn push_refresh(&mut self, cap: CapabilityName) {
        let cmd = HostCommand::RefreshTopic(cap);
        if !self.commands.contains(&cmd) {
            let _ = self.push_command_bounded(cmd);
        }
    }

    fn finish_bool_op(
        &mut self,
        cap: CapabilityName,
        ok: bool,
        err: impl FnOnce() -> String,
    ) -> Result<(), String> {
        if ok {
            self.push_refresh(cap);
            Ok(())
        } else {
            Err(err())
        }
    }

    fn finish_result_op<T>(
        &mut self,
        cap: CapabilityName,
        res: Result<T, String>,
    ) -> Result<(), String> {
        res?;
        self.push_refresh(cap);
        Ok(())
    }

    fn push_log(&mut self, level: LogLevel, mut message: String) {
        if self.logs.len() >= MAX_LOGS {
            return;
        }
        if message.len() > MAX_LOG_BYTES {
            message.truncate(message.floor_char_boundary(MAX_LOG_BYTES));
        }
        self.logs.push(LogEntry { level, message });
    }
}

impl WasiView for SlotState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl ui::Host for SlotState {}
impl events::Host for SlotState {}
impl clock::Host for SlotState {}
impl battery::Host for SlotState {}
impl focus::Host for SlotState {}

impl audio::Host for SlotState {
    fn set_volume(&mut self, volume: f32, scope: audio::Scope) -> Result<(), String> {
        self.require_cap(CapabilityName::Audio)?;
        let ok = self
            .platform
            .set_audio_volume(audio_scope_from_wit(scope), crate::clamp_unit(volume));
        self.finish_bool_op(CapabilityName::Audio, ok, || {
            "audio.set-volume failed".to_owned()
        })
    }

    fn set_muted(&mut self, muted: bool, scope: audio::Scope) -> Result<(), String> {
        self.require_cap(CapabilityName::Audio)?;
        let ok = self
            .platform
            .set_audio_muted(audio_scope_from_wit(scope), muted);
        self.finish_bool_op(CapabilityName::Audio, ok, || {
            "audio.set-muted failed".to_owned()
        })
    }

    fn set_default_device(&mut self, id: String, scope: audio::Scope) -> Result<(), String> {
        self.require_cap(CapabilityName::Audio)?;
        let ok = self
            .platform
            .set_default_audio_device(audio_scope_from_wit(scope), &id);
        self.finish_bool_op(CapabilityName::Audio, ok, || {
            format!("audio.set-default-device failed for \"{id}\"")
        })
    }

    fn load_airplay(&mut self) -> Result<(), String> {
        self.queue_cap_command(CapabilityName::Audio, HostCommand::LoadAirplay)
    }

    fn select_airplay(&mut self, name: String) -> Result<(), String> {
        self.queue_cap_command(CapabilityName::Audio, HostCommand::SelectAirplay(name))
    }
}

impl brightness::Host for SlotState {
    fn set(&mut self, level: f32, display: Option<String>) -> Result<(), String> {
        self.require_cap(CapabilityName::Brightness)?;
        let display_id = display
            .map(gary_types::DisplayId::parse)
            .transpose()
            .map_err(|e| format!("invalid display id: {e}"))?;
        let ok = self
            .platform
            .set_brightness(display_id.as_ref(), crate::clamp_unit(level));
        self.finish_bool_op(CapabilityName::Brightness, ok, || {
            "brightness.set failed".to_owned()
        })
    }
}

impl bluetooth::Host for SlotState {
    fn set_power(&mut self, enabled: bool) -> Result<(), String> {
        self.require_cap(CapabilityName::Bluetooth)?;
        let ok = self.platform.set_bluetooth_power(enabled);
        self.finish_bool_op(CapabilityName::Bluetooth, ok, || {
            "bluetooth.set-power failed".to_owned()
        })
    }

    fn discover(&mut self, enabled: bool) -> Result<(), String> {
        self.require_cap(CapabilityName::Bluetooth)?;
        self.platform.bluetooth_discover(&self.holder, enabled)
    }

    fn connect(&mut self, address: String) -> Result<(), String> {
        self.queue_cap_command(
            CapabilityName::Bluetooth,
            HostCommand::BluetoothConnect(address),
        )
    }

    fn disconnect(&mut self, address: String) -> Result<(), String> {
        self.queue_cap_command(
            CapabilityName::Bluetooth,
            HostCommand::BluetoothDisconnect(address),
        )
    }

    fn pair(&mut self, address: String) -> Result<(), String> {
        self.queue_cap_command(
            CapabilityName::Bluetooth,
            HostCommand::BluetoothPair(address),
        )
    }

    fn request_access(&mut self) -> Result<(), String> {
        self.require_cap(CapabilityName::Bluetooth)?;
        let res = self.platform.bluetooth_request_access();
        self.finish_result_op(CapabilityName::Bluetooth, res)
    }
}

impl now_playing::Host for SlotState {
    fn control(&mut self, cmd: now_playing::Command) -> Result<(), String> {
        self.require_cap(CapabilityName::NowPlaying)?;
        let ok = self
            .platform
            .send_media_command(now_playing_command_from_wit(cmd));
        self.finish_bool_op(CapabilityName::NowPlaying, ok, || {
            "now-playing.control failed".to_owned()
        })
    }

    fn seek(&mut self, seconds: f64) -> Result<(), String> {
        self.require_cap(CapabilityName::NowPlaying)?;
        if !seconds.is_finite() || seconds < 0.0 {
            return Err("seek position must be a finite non-negative number".to_owned());
        }
        let ok = self.platform.seek_media(seconds);
        self.finish_bool_op(CapabilityName::NowPlaying, ok, || {
            "now-playing.seek failed".to_owned()
        })
    }
}

impl wifi::Host for SlotState {
    fn set_power(&mut self, enabled: bool) -> Result<(), String> {
        self.require_cap(CapabilityName::WiFi)?;
        let res = self.platform.wifi_set_power(enabled);
        self.finish_result_op(CapabilityName::WiFi, res)
    }

    fn scan(&mut self) -> Result<(), String> {
        self.queue_cap_command(CapabilityName::WiFi, HostCommand::WifiScan)
    }

    fn join(&mut self, ssid: String, password: Option<String>) -> Result<(), String> {
        self.queue_cap_command(
            CapabilityName::WiFi,
            HostCommand::WifiJoin { ssid, password },
        )
    }

    fn forget(&mut self, ssid: String) -> Result<(), String> {
        self.queue_cap_command(CapabilityName::WiFi, HostCommand::WifiForget(ssid))
    }

    fn request_location(&mut self) -> Result<(), String> {
        self.require_cap(CapabilityName::WiFi)?;
        let res = self.platform.wifi_request_location();
        self.finish_result_op(CapabilityName::WiFi, res)
    }
}

impl power::Host for SlotState {
    fn set_awake(&mut self, mode: power::AwakeMode) -> Result<(), String> {
        self.require_cap(CapabilityName::Power)?;
        if self.commands.len() >= MAX_COMMANDS_PER_CALL {
            return Err("host command queue limit exceeded".to_owned());
        }
        let gary_mode = awake_mode_from_wit(mode);
        self.platform.set_stay_awake(gary_mode)?;
        self.push_checked_command(HostCommand::PowerAwakeChanged(gary_mode))
    }

    fn execute(&mut self, action: power::Action) -> Result<(), String> {
        self.queue_cap_command(
            CapabilityName::Power,
            HostCommand::PowerExecute(power_action_from_wit(action)),
        )
    }
}

impl surface::Host for SlotState {
    fn summon(&mut self, surface: String) {
        let _ = self.push_command_bounded(HostCommand::SurfaceSummon(surface));
    }

    fn hide(&mut self, surface: String) {
        let _ = self.push_command_bounded(HostCommand::SurfaceHide(surface));
    }

    fn toggle(&mut self, surface: String) {
        let _ = self.push_command_bounded(HostCommand::SurfaceToggle(surface));
    }
}

impl timer::Host for SlotState {
    fn after(&mut self, delay_ms: u64) -> u64 {
        let token = self.next_timer_token;
        if let Some(next) = self.next_timer_token.checked_add(1) {
            self.next_timer_token = next;
            let _ = self.push_command_bounded(HostCommand::TimerAfter { token, delay_ms });
        }
        token
    }

    fn cancel(&mut self, token: u64) {
        let _ = self.push_command_bounded(HostCommand::TimerCancel(token));
    }
}

impl log::Host for SlotState {
    fn info(&mut self, message: String) {
        self.push_log(LogLevel::Info, message);
    }

    fn warn(&mut self, message: String) {
        self.push_log(LogLevel::Warn, message);
    }

    fn error(&mut self, message: String) {
        self.push_log(LogLevel::Error, message);
    }
}

#[cfg(test)]
mod tests {
    use gary_types::platform::fake::FakePlatform;
    use gary_types::{AwakeMode, CapabilityName, PowerAction};

    use super::*;

    fn state_with_caps(caps: impl IntoIterator<Item = CapabilityName>) -> SlotState {
        SlotState::new(
            "test.plugin".to_owned(),
            Arc::new(FakePlatform::new()),
            caps.into_iter().collect(),
            BTreeSet::new(),
        )
    }

    #[test]
    fn capability_gating_denies_undeclared_and_queues_async_commands_when_granted() {
        let mut denied = state_with_caps([]);
        assert!(audio::Host::load_airplay(&mut denied).is_err());
        assert!(audio::Host::select_airplay(&mut denied, "TV".to_owned()).is_err());
        assert!(bluetooth::Host::connect(&mut denied, "aa:bb".to_owned()).is_err());
        assert!(bluetooth::Host::disconnect(&mut denied, "aa:bb".to_owned()).is_err());
        assert!(bluetooth::Host::pair(&mut denied, "aa:bb".to_owned()).is_err());
        assert!(bluetooth::Host::request_access(&mut denied).is_err());
        assert!(wifi::Host::scan(&mut denied).is_err());
        assert!(wifi::Host::join(&mut denied, "Home".to_owned(), None).is_err());
        assert!(wifi::Host::forget(&mut denied, "Home".to_owned()).is_err());
        assert!(wifi::Host::request_location(&mut denied).is_err());
        assert!(power::Host::set_awake(&mut denied, power::AwakeMode::System).is_err());
        assert!(power::Host::execute(&mut denied, power::Action::Lock).is_err());
        assert!(denied.commands.is_empty());

        let mut granted = state_with_caps([
            CapabilityName::Audio,
            CapabilityName::Bluetooth,
            CapabilityName::WiFi,
            CapabilityName::Power,
        ]);
        assert!(audio::Host::load_airplay(&mut granted).is_ok());
        assert!(audio::Host::select_airplay(&mut granted, "Living Room".to_owned()).is_ok());
        assert!(bluetooth::Host::connect(&mut granted, "aa:bb".to_owned()).is_ok());
        assert!(bluetooth::Host::disconnect(&mut granted, "aa:bb".to_owned()).is_ok());
        assert!(bluetooth::Host::pair(&mut granted, "cc:dd".to_owned()).is_ok());
        assert!(wifi::Host::scan(&mut granted).is_ok());
        assert!(wifi::Host::join(&mut granted, "Net".to_owned(), Some("pw".to_owned())).is_ok());
        assert!(wifi::Host::forget(&mut granted, "Net".to_owned()).is_ok());
        assert!(power::Host::set_awake(&mut granted, power::AwakeMode::Display).is_ok());
        assert!(power::Host::execute(&mut granted, power::Action::Sleep).is_ok());
        assert_eq!(
            granted.commands,
            vec![
                HostCommand::LoadAirplay,
                HostCommand::SelectAirplay("Living Room".to_owned()),
                HostCommand::BluetoothConnect("aa:bb".to_owned()),
                HostCommand::BluetoothDisconnect("aa:bb".to_owned()),
                HostCommand::BluetoothPair("cc:dd".to_owned()),
                HostCommand::WifiScan,
                HostCommand::WifiJoin {
                    ssid: "Net".to_owned(),
                    password: Some("pw".to_owned()),
                },
                HostCommand::WifiForget("Net".to_owned()),
                HostCommand::PowerAwakeChanged(AwakeMode::Display),
                HostCommand::PowerExecute(PowerAction::Sleep),
            ]
        );
    }

    #[test]
    fn command_and_log_caps_bound_guest_output_safely() {
        let mut state = state_with_caps([CapabilityName::WiFi]);
        for i in 0..(MAX_COMMANDS_PER_CALL + 20) {
            surface::Host::summon(&mut state, format!("s-{i}"));
        }
        assert_eq!(state.commands.len(), MAX_COMMANDS_PER_CALL);
        assert!(wifi::Host::scan(&mut state).is_err());

        let long_utf8 = "€".repeat(MAX_LOG_BYTES);
        for _ in 0..(MAX_LOGS + 20) {
            log::Host::info(&mut state, long_utf8.clone());
        }
        assert_eq!(state.logs.len(), MAX_LOGS);
        assert!(state.logs[0].message.len() <= MAX_LOG_BYTES);
        assert!(
            state.logs[0]
                .message
                .is_char_boundary(state.logs[0].message.len())
        );
    }
}
