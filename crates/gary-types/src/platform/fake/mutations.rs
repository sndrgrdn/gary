//! Recorded host mutations observed on [`super::FakePlatform`].

use std::collections::BTreeSet;

use crate::id::{DisplayId, Pid};
use crate::input::{Hotkey, HyperKeySpec};
use crate::permissions::Permission;
use crate::platform::{
    AudioScope, AwakeMode, CameraResolution, DockEdge, Equalizer, MediaCommand, PowerAction,
};

/// Recorded host mutation observed on [`super::FakePlatform`].
#[derive(Debug, Clone, PartialEq)]
pub enum FakeMutation {
    SetBrightness(Option<DisplayId>, f32),
    SetMenuBarHidden(bool),
    SetDockAutoHide(bool),
    SetDockReserve(Option<(DockEdge, f64)>),
    RequestPermission(Permission),
    OpenSettings(Option<Permission>),
    ActivateApp(String),
    RestoreAppFocus(Pid),
    RevealInFinder(String),
    WriteClipboard(String),
    SetAudioVolume(AudioScope, f32),
    SetAudioMuted(AudioScope, bool),
    SetDefaultAudioDevice(AudioScope, String),
    SetEqualizer(Option<Equalizer>),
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
    SetWallpaper(String),
    OpenUrl(String),
    PasteText(String),
    WriteClipboardImage(u32, u32),
    SaveImagePng(String, u32, u32),
    StartCameraCapture(Option<String>, CameraResolution),
    StopCameraCapture,
    SetCameraCenterStage(bool),
    ShowCameraVideoEffects,
}
