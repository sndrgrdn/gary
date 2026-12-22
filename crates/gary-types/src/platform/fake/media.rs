//! Audio, Bluetooth, Wi-Fi, and media control fake state.

use crate::invariant::{InvariantViolation, ensure};
use crate::platform::{
    AirPlayTarget, AudioDeviceState, AudioDeviceSummary, AudioScope, AudioSnapshot,
    BluetoothDevice, BluetoothSnapshot, Equalizer, WifiNetwork, WifiSnapshot,
};

use super::{FakeMutation, clamp_unit, is_canonical_unit};

#[derive(Clone, Copy)]
pub(super) struct AudioChannel {
    volume: f32,
    muted: bool,
}

impl Default for AudioChannel {
    fn default() -> Self {
        Self {
            volume: 0.5,
            muted: false,
        }
    }
}

pub(super) struct AudioState {
    output: AudioChannel,
    input: AudioChannel,
    devices: Vec<AudioDeviceSummary>,
    output_id: Option<String>,
    input_id: Option<String>,
    airplay_targets: Result<Vec<AirPlayTarget>, String>,
    equalizer: Option<Equalizer>,
    equalizer_error: Option<String>,
}

impl Default for AudioState {
    fn default() -> Self {
        Self {
            output: AudioChannel::default(),
            input: AudioChannel::default(),
            devices: vec![
                AudioDeviceSummary {
                    id: "builtin-out".to_owned(),
                    name: "MacBook Pro Speakers".to_owned(),
                    transport: "builtIn".to_owned(),
                    output: true,
                    input: false,
                },
                AudioDeviceSummary {
                    id: "builtin-in".to_owned(),
                    name: "MacBook Pro Microphone".to_owned(),
                    transport: "builtIn".to_owned(),
                    output: false,
                    input: true,
                },
            ],
            output_id: Some("builtin-out".to_owned()),
            input_id: Some("builtin-in".to_owned()),
            airplay_targets: airplay_targets(),
            equalizer: None,
            equalizer_error: None,
        }
    }
}

impl AudioState {
    fn channel_mut(&mut self, scope: AudioScope) -> &mut AudioChannel {
        match scope {
            AudioScope::Output => &mut self.output,
            AudioScope::Input => &mut self.input,
        }
    }

    pub(super) fn snapshot(&self) -> AudioSnapshot {
        let output = self.active_state(self.output_id.as_deref(), true, self.output);
        let input = self.active_state(self.input_id.as_deref(), false, self.input);
        AudioSnapshot {
            devices: self.devices.clone(),
            output,
            input,
            microphone: Vec::new(),
            equalizer: self.equalizer.clone(),
            eq_summary: None,
        }
    }

    fn active_state(
        &self,
        id: Option<&str>,
        is_output: bool,
        channel: AudioChannel,
    ) -> Option<AudioDeviceState> {
        let target_id = id?;
        self.devices
            .iter()
            .find(|d| (if is_output { d.output } else { d.input }) && d.id == target_id)
            .map(|d| AudioDeviceState {
                id: d.id.clone(),
                name: d.name.clone(),
                transport: d.transport.clone(),
                volume: Some(channel.volume),
                muted: Some(channel.muted),
            })
    }

    pub(super) fn set_devices(
        &mut self,
        devices: Vec<AudioDeviceSummary>,
        output_id: Option<String>,
        input_id: Option<String>,
    ) {
        self.devices = devices;
        self.output_id = output_id;
        self.input_id = input_id;
    }

    pub(super) fn set_volume(&mut self, scope: AudioScope, volume: f32) -> FakeMutation {
        let clamped = clamp_unit(volume);
        self.channel_mut(scope).volume = clamped;
        FakeMutation::SetAudioVolume(scope, clamped)
    }

    pub(super) fn set_muted(&mut self, scope: AudioScope, muted: bool) -> FakeMutation {
        self.channel_mut(scope).muted = muted;
        FakeMutation::SetAudioMuted(scope, muted)
    }

    pub(super) fn set_default_device(
        &mut self,
        scope: AudioScope,
        device_id: &str,
    ) -> FakeMutation {
        let exists = self.devices.iter().any(|d| {
            d.id == device_id
                && match scope {
                    AudioScope::Output => d.output,
                    AudioScope::Input => d.input,
                }
        });
        if exists {
            match scope {
                AudioScope::Output => self.output_id = Some(device_id.to_owned()),
                AudioScope::Input => self.input_id = Some(device_id.to_owned()),
            }
        }
        FakeMutation::SetDefaultAudioDevice(scope, device_id.to_owned())
    }

    pub(super) fn airplay_targets(&self) -> Result<Vec<AirPlayTarget>, String> {
        self.airplay_targets.clone()
    }

    pub(super) fn set_airplay_targets(&mut self, targets: Result<Vec<AirPlayTarget>, String>) {
        self.airplay_targets = targets;
    }

    pub(super) fn set_equalizer_error(&mut self, err: Option<String>) {
        self.equalizer_error = err;
    }

    pub(super) fn set_equalizer(
        &mut self,
        eq: Option<Equalizer>,
    ) -> (Result<(), String>, FakeMutation) {
        let mutation = FakeMutation::SetEqualizer(eq.clone());
        if let Some(ref err) = self.equalizer_error {
            return (Err(err.clone()), mutation);
        }
        if let Some(ref spec) = eq
            && let Err(err) = spec.validate()
        {
            return (Err(err), mutation);
        }
        self.equalizer = eq.filter(Equalizer::is_active);
        (Ok(()), mutation)
    }

    pub(super) fn current_equalizer(&self) -> Option<Equalizer> {
        self.equalizer.clone()
    }

    pub(super) fn select_airplay(&mut self, name: &str) -> FakeMutation {
        if let Ok(targets) = &mut self.airplay_targets {
            for target in targets {
                target.selected = target.name == name;
            }
        }
        FakeMutation::SelectAirPlay(name.to_owned())
    }

    pub(super) fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            is_canonical_unit(self.output.volume),
            "FakePlatform",
            || {
                format!(
                    "output audio volume {} out of range 0..=1",
                    self.output.volume
                )
            },
        )?;
        ensure(is_canonical_unit(self.input.volume), "FakePlatform", || {
            format!(
                "input audio volume {} out of range 0..=1",
                self.input.volume
            )
        })
    }
}

pub(super) struct ConnectivityState {
    bluetooth_power: bool,
}

impl Default for ConnectivityState {
    fn default() -> Self {
        Self {
            bluetooth_power: true,
        }
    }
}

impl ConnectivityState {
    pub(super) fn bluetooth_snapshot(&self) -> BluetoothSnapshot {
        bluetooth_snapshot_for(Some(self.bluetooth_power))
    }

    pub(super) fn set_bluetooth_power(&mut self, enabled: bool) -> FakeMutation {
        self.bluetooth_power = enabled;
        FakeMutation::SetBluetoothPower(enabled)
    }
}

pub(super) fn bluetooth_snapshot_for(power: Option<bool>) -> BluetoothSnapshot {
    BluetoothSnapshot {
        available: true,
        permission: "allowed".to_owned(),
        power,
        devices: vec![BluetoothDevice {
            address: "aa-bb-cc-dd-ee-ff".to_owned(),
            name: Some("AirPods Pro".to_owned()),
            connected: true,
            battery: Some(85),
        }],
        nearby: Vec::new(),
        missing: Vec::new(),
    }
}

pub(super) fn airplay_targets() -> Result<Vec<AirPlayTarget>, String> {
    Ok(vec![AirPlayTarget {
        name: "Living Room".to_owned(),
        selected: false,
    }])
}

pub(super) fn wifi_snapshot() -> WifiSnapshot {
    WifiSnapshot {
        powered: true,
        power: Some(true),
        available: true,
        location: "authorized".to_owned(),
        interface: Some("en0".to_owned()),
        connected: true,
        ssid: Some("GaryLab".to_owned()),
        bssid: Some("00:11:22:33:44:55".to_owned()),
        rssi: Some(-42),
        noise: Some(-90),
        channel: Some(36),
        transmit_rate: Some(866.0),
        networks: None,
    }
}

pub(super) fn wifi_scan() -> Result<Vec<WifiNetwork>, String> {
    Ok(vec![WifiNetwork {
        ssid: Some("GaryLab".to_owned()),
        bssid: Some("00:11:22:33:44:55".to_owned()),
        rssi: -42,
        noise: -90,
        channel: Some(36),
        secure: true,
        known: true,
    }])
}
