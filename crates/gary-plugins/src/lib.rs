#![forbid(unsafe_code)]

//! Compiled-in native Gary shell plugins registered directly with `gary-shell`.
//!
//! Register a new plugin by adding its module and pushing `register::<MyPlugin>()`
//! in [`builtin_plugins`].

pub mod agents;
pub mod audio;
pub mod bluetooth;
pub mod clock;
pub mod indicators;
pub mod menu;
pub mod monitor;
pub mod network;
pub mod now_playing;
pub mod osd;
pub mod power;
pub mod request_seq;
pub mod weather;
pub mod wm;

use gary_config::{ManifestError, PluginManifest};
use gary_plugin_sdk::{DynPluginSlot, GaryPlugin, Runtime, RuntimeError, manifest_for};

/// Descriptor pairing a built-in plugin's validated manifest with its slot constructor.
pub struct BuiltinPlugin {
    pub manifest: PluginManifest,
    pub instantiate: fn() -> Result<Box<dyn DynPluginSlot>, RuntimeError>,
}

impl BuiltinPlugin {
    /// Builds a validated descriptor for a compiled-in [`GaryPlugin`].
    pub fn of<P: GaryPlugin>() -> Result<Self, ManifestError> {
        Ok(Self {
            manifest: manifest_for::<P>()?,
            instantiate: || Ok(Box::new(Runtime::<P>::new_slot()?)),
        })
    }
}

fn register<P: GaryPlugin>() -> BuiltinPlugin {
    #[expect(
        clippy::expect_used,
        reason = "compiled-in plugin manifests are statically valid"
    )]
    BuiltinPlugin::of::<P>().expect("valid built-in plugin manifest")
}

/// Returns all compiled-in Gary plugins in deterministic registration order.
#[must_use]
pub fn builtin_plugins() -> Vec<BuiltinPlugin> {
    vec![
        register::<agents::AgentsPlugin>(),
        register::<audio::AudioPlugin>(),
        register::<bluetooth::BluetoothPlugin>(),
        register::<clock::ClockPlugin>(),
        register::<indicators::IndicatorsPlugin>(),
        register::<menu::MenuPlugin>(),
        register::<monitor::MonitorPlugin>(),
        register::<network::NetworkPlugin>(),
        register::<now_playing::NowPlayingPlugin>(),
        register::<osd::OsdPlugin>(),
        register::<power::PowerPlugin>(),
        register::<weather::WeatherPlugin>(),
        register::<wm::WmPlugin>(),
    ]
}
