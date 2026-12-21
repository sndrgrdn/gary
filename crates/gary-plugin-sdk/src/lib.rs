#![cfg_attr(not(target_arch = "wasm32"), forbid(unsafe_code))]

//! Straitjacket Rust SDK for Gary Wasm Component plugins (`wit/gary.wit`, `gary:plugin@0.2.0`).

pub mod domain;
pub mod effects;
pub mod plugin;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
pub mod ui;
#[cfg(all(not(target_arch = "wasm32"), test))]
mod wasm_bridge;

#[cfg(target_arch = "wasm32")]
extern crate self as gary_plugin_sdk;

#[cfg(target_arch = "wasm32")]
#[doc(hidden)]
#[path = "wasm_bridge/mod.rs"]
pub mod __wasm_bridge;

pub use domain::{
    AirplayTarget, Align, AudioSnapshot, AwakeMode, BatteryCell, BatterySnapshot, BluetoothDevice,
    BluetoothNearby, BluetoothPermission, BluetoothPowered, BluetoothRadioState, BluetoothSnapshot,
    BrightnessSnapshot, ClockSnapshot, DeviceKind, DeviceState, DeviceSummary, DisplayLevel,
    FocusMode, FocusSnapshot, Icon, Justify, Level, LocationPermission, MediaKey, MediaKeyEvent,
    Millis, Modifiers, NonNegF64, NowPlayingCommand, NowPlayingSnapshot, NowPlayingTrack, Percent,
    PowerAction, PowerSource, Scope, SurfaceEvent, TimerToken, Tone, TopicUpdate, Topics,
    Transport, Weight, WifiConnection, WifiNetwork, WifiRadioState, WifiSnapshot,
};
pub use effects::{Effect, Effects};
pub use plugin::{
    EffectRunner, GaryPlugin, Input, InvariantViolation, MAX_EFFECT_STEPS, Never, Runtime,
    RuntimeError,
};
pub use ui::{
    ActionId, BarPill, DragPhase, EmptyAction, IconButton, Label, ListRow, NodeId, PanelTrailing,
    ProgressTrack, Segmented, Slider, Stack, Switch, Symbol, Ui, UiEvent, UiNode, UiTree,
};

#[cfg(target_arch = "wasm32")]
#[macro_export]
macro_rules! export_plugin {
    ($plugin_ty:ty) => {
        #[allow(unsafe_code, clippy::disallowed_types)]
        mod __gary_plugin_export {
            use super::*;

            thread_local! {
                static RUNTIME: ::std::cell::RefCell<
                    ::std::option::Option<$crate::Runtime<$plugin_ty>>,
                > = const { ::std::cell::RefCell::new(::std::option::Option::None) };
            }

            fn with_runtime<R>(f: impl FnOnce(&mut $crate::Runtime<$plugin_ty>) -> R) -> R {
                RUNTIME.with(|slot| {
                    let mut borrowed = slot.borrow_mut();
                    let rt = borrowed.get_or_insert_with($crate::Runtime::new);
                    f(rt)
                })
            }

            struct Component;

            impl $crate::__wasm_bridge::exports::gary::plugin::lifecycle::Guest for Component {
                fn render(
                    surface: ::std::string::String,
                ) -> ::std::option::Option<$crate::__wasm_bridge::gary::plugin::ui::Tree> {
                    with_runtime(|rt| {
                        $crate::__wasm_bridge::dispatch_render::<$plugin_ty>(rt, surface)
                    })
                }

                fn on_topic(update: $crate::__wasm_bridge::gary::plugin::events::TopicUpdate) {
                    with_runtime(|rt| {
                        $crate::__wasm_bridge::dispatch_on_topic::<$plugin_ty>(rt, update);
                    });
                }

                fn on_ui_event(ev: $crate::__wasm_bridge::gary::plugin::ui::UiEvent) {
                    with_runtime(|rt| {
                        $crate::__wasm_bridge::dispatch_on_ui_event::<$plugin_ty>(rt, ev);
                    });
                }

                fn on_media_key(ev: $crate::__wasm_bridge::gary::plugin::events::MediaKeyEvent) {
                    with_runtime(|rt| {
                        $crate::__wasm_bridge::dispatch_on_media_key::<$plugin_ty>(rt, ev);
                    });
                }

                fn on_surface(ev: $crate::__wasm_bridge::gary::plugin::events::SurfaceEvent) {
                    with_runtime(|rt| {
                        $crate::__wasm_bridge::dispatch_on_surface::<$plugin_ty>(rt, ev);
                    });
                }

                fn on_timer(token: u64) {
                    with_runtime(|rt| {
                        $crate::__wasm_bridge::dispatch_on_timer::<$plugin_ty>(rt, token);
                    });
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
