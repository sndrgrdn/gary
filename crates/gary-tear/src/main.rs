//! Tear model-based bug-hunting hosts for Gary.

#![forbid(unsafe_code)]

mod daemon_core;
mod gary_agents;
mod gary_audio;
mod gary_bluetooth;
mod gary_camera;
mod gary_clock;
mod gary_equalizer;
mod gary_indicators;
mod gary_launcher;
mod gary_menu;
mod gary_monitor;
mod gary_network;
mod gary_now_playing;
mod gary_osd;
mod gary_power;
mod gary_theme;
mod gary_weather;
mod gary_wm;
mod plugin_harness;
mod shell_boot;
mod shell_deep;
mod shell_driver;
mod shell_surfaces;
mod socket_race;
mod ui_check;

use tear_host::serve_tests;

fn main() {
    if let Err(err) = serve_tests(vec![
        Box::new(shell_surfaces::ShellSurfacesTest),
        Box::new(shell_deep::ShellDeepTest),
        Box::new(shell_boot::ShellBootTest),
        Box::new(socket_race::SocketRaceTest),
        Box::new(daemon_core::DaemonCoreTest),
        Box::new(shell_driver::ShellDriverTest),
        Box::new(gary_agents::GaryAgentsTest),
        Box::new(gary_audio::GaryAudioTest),
        Box::new(gary_bluetooth::GaryBluetoothTest),
        Box::new(gary_camera::GaryCameraTest),
        Box::new(gary_clock::GaryClockTest),
        Box::new(gary_equalizer::GaryEqualizerTest),
        Box::new(gary_indicators::GaryIndicatorsTest),
        Box::new(gary_launcher::GaryLauncherTest),
        Box::new(gary_menu::GaryMenuTest),
        Box::new(gary_monitor::GaryMonitorTest),
        Box::new(gary_network::GaryNetworkTest),
        Box::new(gary_now_playing::GaryNowPlayingTest),
        Box::new(gary_osd::GaryOsdTest),
        Box::new(gary_power::GaryPowerTest),
        Box::new(gary_theme::GaryThemeTest),
        Box::new(gary_weather::GaryWeatherTest),
        Box::new(gary_wm::GaryWmTest),
    ]) {
        eprintln!("gary-tear: {err}");
        std::process::exit(1);
    }
}
