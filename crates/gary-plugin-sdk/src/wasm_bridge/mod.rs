//! Wasm Component WIT bindings and pure host-boundary helpers.

pub(crate) mod helpers;

#[cfg(target_arch = "wasm32")]
mod convert;
#[cfg(target_arch = "wasm32")]
mod ui;

#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code)]
#[allow(clippy::unwrap_used)]
#[allow(clippy::expect_used)]
#[allow(clippy::panic)]
mod bindings {
    pub use wit_bindgen;

    wit_bindgen::generate!({
        path: "../../wit",
        world: "plugin",
        pub_export_macro: true,
        default_bindings_module: "gary_plugin_sdk::__wasm_bridge",
        runtime_path: "gary_plugin_sdk::__wasm_bridge::wit_bindgen::rt",
        bitflags_path: "gary_plugin_sdk::__wasm_bridge::wit_bindgen::rt::bitflags",
    });
}

#[cfg(target_arch = "wasm32")]
pub use bindings::*;

#[cfg(target_arch = "wasm32")]
mod dispatch {
    use crate::domain::TimerToken;
    use crate::effects::Effect;
    use crate::plugin::{EffectRunner, GaryPlugin, Input, Runtime};

    use super::convert::{
        awake_mode_to_wit, media_key_from_wit, now_playing_command_to_wit, power_action_to_wit,
        scope_to_wit, surface_from_wit, topic_from_wit,
    };
    use super::gary;
    use super::helpers::unit_effect;
    use super::ui::{tree_to_wit, ui_event_from_wit};

    struct WasmEffectRunner;

    impl EffectRunner for WasmEffectRunner {
        fn run<E>(&mut self, effect: Effect) -> Option<Input<E>> {
            match effect {
                Effect::SurfaceSummon(surface) => {
                    gary::plugin::surface::summon(&surface);
                    None
                }
                Effect::SurfaceHide(surface) => {
                    gary::plugin::surface::hide(&surface);
                    None
                }
                Effect::SurfaceToggle(surface) => {
                    gary::plugin::surface::toggle(&surface);
                    None
                }
                Effect::TimerAfter(delay) => {
                    let raw = gary::plugin::timer::after(delay.value());
                    match TimerToken::new(raw) {
                        Some(token) => Some(Input::TimerScheduled(token)),
                        None => {
                            gary::plugin::log::error("host returned invalid timer token 0");
                            None
                        }
                    }
                }
                Effect::TimerCancel(token) => {
                    gary::plugin::timer::cancel(token.get());
                    None
                }
                Effect::AudioSetVolume { volume, scope } => unit_effect(
                    gary::plugin::audio::set_volume(volume.value(), scope_to_wit(scope)),
                ),
                Effect::AudioSetMuted { muted, scope } => {
                    unit_effect(gary::plugin::audio::set_muted(muted, scope_to_wit(scope)))
                }
                Effect::AudioSetDefaultDevice { id, scope } => unit_effect(
                    gary::plugin::audio::set_default_device(&id, scope_to_wit(scope)),
                ),
                Effect::AudioLoadAirplay => unit_effect(gary::plugin::audio::load_airplay()),
                Effect::AudioSelectAirplay(name) => {
                    unit_effect(gary::plugin::audio::select_airplay(&name))
                }
                Effect::BrightnessSet { level, display } => unit_effect(
                    gary::plugin::brightness::set(level.value(), display.as_deref()),
                ),
                Effect::BluetoothSetPower(enabled) => {
                    unit_effect(gary::plugin::bluetooth::set_power(enabled))
                }
                Effect::BluetoothDiscover(enabled) => {
                    unit_effect(gary::plugin::bluetooth::discover(enabled))
                }
                Effect::BluetoothConnect(address) => {
                    unit_effect(gary::plugin::bluetooth::connect(&address))
                }
                Effect::BluetoothDisconnect(address) => {
                    unit_effect(gary::plugin::bluetooth::disconnect(&address))
                }
                Effect::BluetoothPair(address) => {
                    unit_effect(gary::plugin::bluetooth::pair(&address))
                }
                Effect::BluetoothRequestAccess => {
                    unit_effect(gary::plugin::bluetooth::request_access())
                }
                Effect::NowPlayingControl(cmd) => unit_effect(gary::plugin::now_playing::control(
                    now_playing_command_to_wit(cmd),
                )),
                Effect::NowPlayingSeek(seconds) => {
                    unit_effect(gary::plugin::now_playing::seek(seconds.value()))
                }
                Effect::WifiSetPower(enabled) => {
                    unit_effect(gary::plugin::wifi::set_power(enabled))
                }
                Effect::WifiScan => unit_effect(gary::plugin::wifi::scan()),
                Effect::WifiJoin { ssid, password } => {
                    unit_effect(gary::plugin::wifi::join(&ssid, password.as_deref()))
                }
                Effect::WifiForget(ssid) => unit_effect(gary::plugin::wifi::forget(&ssid)),
                Effect::WifiRequestLocation => unit_effect(gary::plugin::wifi::request_location()),
                Effect::PowerSetAwake(mode) => {
                    unit_effect(gary::plugin::power::set_awake(awake_mode_to_wit(mode)))
                }
                Effect::PowerExecute(action) => {
                    unit_effect(gary::plugin::power::execute(power_action_to_wit(action)))
                }
                Effect::LogInfo(msg) => {
                    gary::plugin::log::info(&msg);
                    None
                }
                Effect::LogWarn(msg) => {
                    gary::plugin::log::warn(&msg);
                    None
                }
                Effect::LogError(msg) => {
                    gary::plugin::log::error(&msg);
                    None
                }
            }
        }
    }

    fn dispatch_logged<P: GaryPlugin>(rt: &mut Runtime<P>, input: Input<P::Event>) {
        let mut runner = WasmEffectRunner;
        if let Err(err) = rt.dispatch(input, &mut runner) {
            gary::plugin::log::error(&err.to_string());
        }
    }

    pub fn dispatch_render<P: GaryPlugin>(
        rt: &mut Runtime<P>,
        surface: String,
    ) -> Option<gary::plugin::ui::Tree> {
        match rt.render(&surface) {
            Ok(Some(tree)) => Some(tree_to_wit(tree)),
            Ok(None) => None,
            Err(err) => {
                gary::plugin::log::error(&err.to_string());
                None
            }
        }
    }

    pub fn dispatch_on_topic<P: GaryPlugin>(
        rt: &mut Runtime<P>,
        update: gary::plugin::events::TopicUpdate,
    ) {
        dispatch_logged(rt, Input::Topic(topic_from_wit(update)));
    }

    pub fn dispatch_on_ui_event<P: GaryPlugin>(rt: &mut Runtime<P>, ev: gary::plugin::ui::UiEvent) {
        let mut runner = WasmEffectRunner;
        if let Err(err) = rt.dispatch_ui_event(ui_event_from_wit(ev), &mut runner) {
            gary::plugin::log::error(&err.to_string());
        }
    }

    pub fn dispatch_on_media_key<P: GaryPlugin>(
        rt: &mut Runtime<P>,
        ev: gary::plugin::events::MediaKeyEvent,
    ) {
        dispatch_logged(rt, Input::MediaKey(media_key_from_wit(ev)));
    }

    pub fn dispatch_on_surface<P: GaryPlugin>(
        rt: &mut Runtime<P>,
        ev: gary::plugin::events::SurfaceEvent,
    ) {
        dispatch_logged(rt, Input::Surface(surface_from_wit(ev)));
    }

    pub fn dispatch_on_timer<P: GaryPlugin>(rt: &mut Runtime<P>, raw_token: u64) {
        match TimerToken::new(raw_token) {
            Some(token) => dispatch_logged(rt, Input::TimerFired(token)),
            None => gary::plugin::log::error("host fired invalid timer token 0"),
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use dispatch::{
    dispatch_on_media_key, dispatch_on_surface, dispatch_on_timer, dispatch_on_topic,
    dispatch_on_ui_event, dispatch_render,
};
