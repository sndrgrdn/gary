//! Recorded host mutations observed on [`super::FakePlatform`].

use crate::id::{DisplayId, Pid};
use crate::input::HyperKeySpec;
use crate::permissions::Permission;
use crate::platform::{
    AudioScope, AwakeMode, DockEdge, Equalizer, MediaCommand, NotificationPost, PowerAction,
    ScreenArea, ScreenCaptureOptions, ScreenRecordOptions, TrayPressOptions,
};

/// Recorded host mutation observed on [`FakePlatform`].
#[derive(Debug, Clone, PartialEq)]
pub enum FakeMutation {
    WriteClipboard(String),
    SetBrightness(Option<DisplayId>, f32),
    SetMenuBarHidden(bool),
    SetDockAutoHide(bool),
    SetDockReserve(Option<(DockEdge, f64)>),
    RequestPermission(Permission),
    OpenSettings(Option<Permission>),
    LaunchApp(String),
    ActivateApp(String),
    QuitApp(String),
    RestoreAppFocus(Pid),
    SetAudioVolume(AudioScope, f32),
    SetAudioMuted(AudioScope, bool),
    SetDefaultAudioDevice(AudioScope, String),
    SetBluetoothPower(bool),
    MediaCommand(MediaCommand),
    PowerAction(PowerAction),
    StayAwake(AwakeMode),
    Paste,
    PostNotification(NotificationPost),
    SetWallpaper(String, Option<DisplayId>),
    SeekMedia(f64),
    PickColor,
    TrayPress(String, TrayPressOptions),
    SetHyperKey(Option<HyperKeySpec>),
    SetAppVolume(i32, f32),
    SetEqualizer(Option<Equalizer>),
    SelectAirPlay(String),
    WifiSetPower(bool),
    WifiJoin(String, Option<String>),
    WifiForget(String),
    BluetoothConnect(String),
    BluetoothDisconnect(String),
    BluetoothPair(String),
    BluetoothDiscover(String, bool),
    ScreenCapture(ScreenArea, ScreenCaptureOptions),
    ScreenRecord(String, ScreenArea, String, ScreenRecordOptions),
    ScreenStopRecording(String),
    StopPluginResources(String),
    WriteClipboardImage(String),
    WriteClipboardFiles(Vec<String>),
}
