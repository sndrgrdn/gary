//! Recorded host mutations observed on [`super::FakePlatform`].

use std::collections::BTreeSet;

use crate::id::DisplayId;
use crate::input::{Hotkey, HyperKeySpec};
use crate::permissions::Permission;
use crate::platform::{AudioScope, AwakeMode, MediaCommand, PowerAction};

/// Recorded host mutation observed on [`super::FakePlatform`].
#[derive(Debug, Clone, PartialEq)]
pub enum FakeMutation {
    SetBrightness(Option<DisplayId>, f32),
    SetMenuBarHidden(bool),
    SetDockAutoHide(bool),
    RequestPermission(Permission),
    OpenSettings(Option<Permission>),
    ActivateApp(String),
    SetAudioVolume(AudioScope, f32),
    SetAudioMuted(AudioScope, bool),
    SetDefaultAudioDevice(AudioScope, String),
    SetBluetoothPower(bool),
    MediaCommand(MediaCommand),
    PowerAction(PowerAction),
    StayAwake(AwakeMode),
    SeekMedia(f64),
    SetHyperKey(Option<HyperKeySpec>),
    SetGlobalHotkeys(BTreeSet<Hotkey>),
    SelectAirPlay(String),
    WifiSetPower(bool),
    WifiJoin(String, Option<String>),
    WifiForget(String),
    WifiRequestLocation,
    BluetoothConnect(String),
    BluetoothDisconnect(String),
    BluetoothPair(String),
    BluetoothDiscover(String, bool),
    StopPluginResources(String),
    OpenUrl(String),
}
