//! Audio, Bluetooth, Wi-Fi, media control, and Vision fake state.

use crate::invariant::{InvariantViolation, ensure};
use crate::platform::{
    AirPlayTarget, AudioDeviceState, AudioDeviceSummary, AudioScope, AudioSnapshot, BarcodeResult,
    BluetoothDevice, BluetoothSnapshot, WifiNetwork, WifiSnapshot,
};

use super::{FakeMutation, clamp_unit};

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

#[derive(Default)]
pub(super) struct AudioState {
    output: AudioChannel,
    input: AudioChannel,
}

impl AudioState {
    fn channel_mut(&mut self, scope: AudioScope) -> &mut AudioChannel {
        match scope {
            AudioScope::Output => &mut self.output,
            AudioScope::Input => &mut self.input,
        }
    }

    pub(super) fn snapshot(&self) -> AudioSnapshot {
        audio_snapshot_for(self.output, self.input)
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

    pub(super) fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(
            self.output.volume.is_finite()
                && (0.0..=1.0).contains(&self.output.volume)
                && self.output.volume.to_bits() != (-0.0_f32).to_bits(),
            "FakePlatform",
            || {
                format!(
                    "output audio volume {} out of range 0..=1",
                    self.output.volume
                )
            },
        )?;
        ensure(
            self.input.volume.is_finite()
                && (0.0..=1.0).contains(&self.input.volume)
                && self.input.volume.to_bits() != (-0.0_f32).to_bits(),
            "FakePlatform",
            || {
                format!(
                    "input audio volume {} out of range 0..=1",
                    self.input.volume
                )
            },
        )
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

pub(super) fn audio_snapshot_for(output: AudioChannel, input: AudioChannel) -> AudioSnapshot {
    AudioSnapshot {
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
        output: Some(AudioDeviceState {
            id: "builtin-out".to_owned(),
            name: "MacBook Pro Speakers".to_owned(),
            transport: "builtIn".to_owned(),
            volume: Some(output.volume),
            muted: Some(output.muted),
        }),
        input: Some(AudioDeviceState {
            id: "builtin-in".to_owned(),
            name: "MacBook Pro Microphone".to_owned(),
            transport: "builtIn".to_owned(),
            volume: Some(input.volume),
            muted: Some(input.muted),
        }),
        microphone: Vec::new(),
        apps: Vec::new(),
        equalizer: None,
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

pub(super) fn vision_read_text(image_path: &str) -> Result<String, String> {
    if image_path.is_empty() {
        return Err("empty image path".to_owned());
    }
    Ok("fake-ocr-text".to_owned())
}

pub(super) fn vision_read_codes(image_path: &str) -> Result<Vec<BarcodeResult>, String> {
    if image_path.is_empty() {
        return Err("empty image path".to_owned());
    }
    Ok(vec![BarcodeResult {
        symbology: "QR".to_owned(),
        payload: Some("https://gary.local".to_owned()),
    }])
}
