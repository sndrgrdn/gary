#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]

//! Straitjacket Rust SDK for Gary Wasm Component plugins (`wit/gary.wit`, `gary:plugin@0.2.0`).

pub mod domain;
pub mod effects;
pub mod plugin;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
pub mod ui;

#[cfg(target_arch = "wasm32")]
extern crate self as gary_plugin_sdk;

#[cfg(target_arch = "wasm32")]
#[doc(hidden)]
#[path = "wasm_bridge.rs"]
pub mod __wasm_bridge;

pub use domain::{
    AirplayTarget, Align, AudioSnapshot, BluetoothDevice, BluetoothNearby, BluetoothSnapshot,
    BrightnessSnapshot, ClockSnapshot, DeviceKind, DeviceState, DeviceSummary, DisplayLevel, Icon,
    Justify, Level, MediaKey, MediaKeyEvent, Millis, Modifiers, Percent, Scope, SurfaceEvent, Tone,
    TopicUpdate, Topics, Transport, Weight,
};
pub use effects::{Effect, Effects};
pub use plugin::{
    EffectRunner, GaryPlugin, Input, InvariantViolation, MAX_EFFECT_STEPS, Never, Runtime,
    RuntimeError,
};
pub use ui::{
    ActionId, BarPill, IconButton, Label, ListRow, NodeId, Slider, Stack, Switch, Symbol, Ui,
    UiEvent, UiNode, UiTree,
};

#[cfg(target_arch = "wasm32")]
#[macro_export]
macro_rules! export_plugin {
    ($plugin_ty:ty) => {
        #[allow(unsafe_code)]
        mod __gary_plugin_export {
            use super::*;

            struct Component;

            impl $crate::__wasm_bridge::exports::gary::plugin::lifecycle::Guest for Component {
                fn render(
                    surface: String,
                ) -> Option<$crate::__wasm_bridge::gary::plugin::ui::Tree> {
                    $crate::__wasm_bridge::dispatch_render::<$plugin_ty>(surface)
                }

                fn on_topic(update: $crate::__wasm_bridge::gary::plugin::events::TopicUpdate) {
                    $crate::__wasm_bridge::dispatch_on_topic::<$plugin_ty>(update);
                }

                fn on_ui_event(ev: $crate::__wasm_bridge::gary::plugin::ui::UiEvent) {
                    $crate::__wasm_bridge::dispatch_on_ui_event::<$plugin_ty>(ev);
                }

                fn on_media_key(ev: $crate::__wasm_bridge::gary::plugin::events::MediaKeyEvent) {
                    $crate::__wasm_bridge::dispatch_on_media_key::<$plugin_ty>(ev);
                }

                fn on_surface(ev: $crate::__wasm_bridge::gary::plugin::events::SurfaceEvent) {
                    $crate::__wasm_bridge::dispatch_on_surface::<$plugin_ty>(ev);
                }

                fn on_timer(token: u64) {
                    $crate::__wasm_bridge::dispatch_on_timer::<$plugin_ty>(token);
                }
            }

            $crate::__wasm_bridge::export!(Component with_types_in $crate::__wasm_bridge);
        }
    };
}

#[cfg(not(target_arch = "wasm32"))]
#[macro_export]
macro_rules! export_plugin {
    ($plugin_ty:ty) => {
        const _: fn() = || {
            fn assert_plugin<T: $crate::GaryPlugin>() {}
            assert_plugin::<$plugin_ty>();
        };
    };
}
