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

use std::cell::RefCell;

pub use bindings::*;

use crate::domain::{
    AirplayTarget, Align, AudioSnapshot, BluetoothDevice, BluetoothNearby, BluetoothSnapshot,
    BrightnessSnapshot, ClockSnapshot, DeviceKind, DeviceState, DeviceSummary, DisplayLevel, Icon,
    Justify, Level, MediaKey, MediaKeyEvent, Modifiers, Percent, Scope, SurfaceEvent, Tone,
    TopicUpdate, Transport, Weight,
};
use crate::effects::Effect;
use crate::plugin::{EffectRunner, GaryPlugin, Input, Runtime};
use crate::ui::{UiEvent, UiNode, UiTree};

trait ErasedGuest {
    fn render(&mut self, surface: String) -> Option<gary::plugin::ui::Tree>;
    fn on_topic(&mut self, update: gary::plugin::events::TopicUpdate);
    fn on_ui_event(&mut self, ev: gary::plugin::ui::UiEvent);
    fn on_media_key(&mut self, ev: gary::plugin::events::MediaKeyEvent);
    fn on_surface(&mut self, ev: gary::plugin::events::SurfaceEvent);
    fn on_timer(&mut self, token: u64);
}

struct WasmEffectRunner;

impl EffectRunner for WasmEffectRunner {
    fn run<E>(&mut self, effect: Effect) -> Option<Input<E>> {
        match effect {
            Effect::ScreenSummon(surface) => {
                gary::plugin::screen::summon(&surface);
                None
            }
            Effect::ScreenHide(surface) => {
                gary::plugin::screen::hide(&surface);
                None
            }
            Effect::ScreenToggle(surface) => {
                gary::plugin::screen::toggle(&surface);
                None
            }
            Effect::TimerAfter(delay) => {
                let token = gary::plugin::timer::after(delay.value());
                Some(Input::TimerScheduled(token))
            }
            Effect::TimerCancel(token) => {
                gary::plugin::timer::cancel(token);
                None
            }
            Effect::AudioSetVolume { volume, scope } => {
                match gary::plugin::audio::set_volume(volume.value(), scope_to_wit(scope)) {
                    Ok(()) => None,
                    Err(msg) => Some(Input::EffectFailed(msg)),
                }
            }
            Effect::AudioSetMuted { muted, scope } => {
                match gary::plugin::audio::set_muted(muted, scope_to_wit(scope)) {
                    Ok(()) => None,
                    Err(msg) => Some(Input::EffectFailed(msg)),
                }
            }
            Effect::AudioSetDefaultDevice { id, scope } => {
                match gary::plugin::audio::set_default_device(&id, scope_to_wit(scope)) {
                    Ok(()) => None,
                    Err(msg) => Some(Input::EffectFailed(msg)),
                }
            }
            Effect::AudioLoadAirplay => match gary::plugin::audio::airplay() {
                Ok(list) => Some(Input::AirplayLoaded(
                    list.into_iter().map(airplay_from_wit).collect(),
                )),
                Err(msg) => Some(Input::EffectFailed(msg)),
            },
            Effect::AudioSelectAirplay(name) => match gary::plugin::audio::select_airplay(&name) {
                Ok(()) => None,
                Err(msg) => Some(Input::EffectFailed(msg)),
            },
            Effect::BrightnessSet { level, display } => {
                match gary::plugin::brightness::set(level.value(), display.as_deref()) {
                    Ok(()) => None,
                    Err(msg) => Some(Input::EffectFailed(msg)),
                }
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

impl<P: GaryPlugin> ErasedGuest for Runtime<P> {
    fn render(&mut self, surface: String) -> Option<gary::plugin::ui::Tree> {
        match Runtime::render(self, &surface) {
            Ok(Some(tree)) => Some(tree_to_wit(tree)),
            Ok(None) => None,
            Err(err) => {
                gary::plugin::log::error(&err.to_string());
                None
            }
        }
    }

    fn on_topic(&mut self, update: gary::plugin::events::TopicUpdate) {
        let mut runner = WasmEffectRunner;
        if let Err(err) = self.dispatch(Input::Topic(topic_from_wit(update)), &mut runner) {
            gary::plugin::log::error(&err.to_string());
        }
    }

    fn on_ui_event(&mut self, ev: gary::plugin::ui::UiEvent) {
        let mut runner = WasmEffectRunner;
        if let Err(err) = self.dispatch_ui_event(ui_event_from_wit(ev), &mut runner) {
            gary::plugin::log::error(&err.to_string());
        }
    }

    fn on_media_key(&mut self, ev: gary::plugin::events::MediaKeyEvent) {
        if self.topics().audio.is_none() {
            self.topics_mut().audio = Some(audio_from_wit(gary::plugin::audio::latest()));
        }
        if self.topics().brightness.is_none() {
            self.topics_mut().brightness =
                Some(brightness_from_wit(gary::plugin::brightness::latest()));
        }
        let mut runner = WasmEffectRunner;
        if let Err(err) = self.dispatch(Input::MediaKey(media_key_from_wit(ev)), &mut runner) {
            gary::plugin::log::error(&err.to_string());
        }
    }

    fn on_surface(&mut self, ev: gary::plugin::events::SurfaceEvent) {
        let mut runner = WasmEffectRunner;
        if let Err(err) = self.dispatch(Input::Surface(surface_from_wit(ev)), &mut runner) {
            gary::plugin::log::error(&err.to_string());
        }
    }

    fn on_timer(&mut self, token: u64) {
        let mut runner = WasmEffectRunner;
        if let Err(err) = self.dispatch(Input::TimerFired(token), &mut runner) {
            gary::plugin::log::error(&err.to_string());
        }
    }
}

thread_local! {
    static GUEST: RefCell<Option<Box<dyn ErasedGuest>>> = const { RefCell::new(None) };
}

fn with_guest<P: GaryPlugin, R>(f: impl FnOnce(&mut dyn ErasedGuest) -> R) -> R {
    GUEST.with(|slot| {
        let mut borrowed = slot.borrow_mut();
        let guest = borrowed.get_or_insert_with(|| Box::new(Runtime::<P>::new()));
        f(guest.as_mut())
    })
}

pub fn dispatch_render<P: GaryPlugin>(surface: String) -> Option<gary::plugin::ui::Tree> {
    with_guest::<P, _>(|g| g.render(surface))
}

pub fn dispatch_on_topic<P: GaryPlugin>(update: gary::plugin::events::TopicUpdate) {
    with_guest::<P, _>(|g| g.on_topic(update));
}

pub fn dispatch_on_ui_event<P: GaryPlugin>(ev: gary::plugin::ui::UiEvent) {
    with_guest::<P, _>(|g| g.on_ui_event(ev));
}

pub fn dispatch_on_media_key<P: GaryPlugin>(ev: gary::plugin::events::MediaKeyEvent) {
    with_guest::<P, _>(|g| g.on_media_key(ev));
}

pub fn dispatch_on_surface<P: GaryPlugin>(ev: gary::plugin::events::SurfaceEvent) {
    with_guest::<P, _>(|g| g.on_surface(ev));
}

pub fn dispatch_on_timer<P: GaryPlugin>(token: u64) {
    with_guest::<P, _>(|g| g.on_timer(token));
}

const fn scope_to_wit(scope: Scope) -> gary::plugin::audio::Scope {
    match scope {
        Scope::Output => gary::plugin::audio::Scope::Output,
        Scope::Input => gary::plugin::audio::Scope::Input,
    }
}

const fn transport_from_wit(t: gary::plugin::audio::Transport) -> Transport {
    match t {
        gary::plugin::audio::Transport::BuiltIn => Transport::BuiltIn,
        gary::plugin::audio::Transport::Bluetooth => Transport::Bluetooth,
        gary::plugin::audio::Transport::Airplay => Transport::Airplay,
        gary::plugin::audio::Transport::Hdmi => Transport::Hdmi,
        gary::plugin::audio::Transport::DisplayPort => Transport::DisplayPort,
        gary::plugin::audio::Transport::Continuity => Transport::Continuity,
        gary::plugin::audio::Transport::Usb => Transport::Usb,
        gary::plugin::audio::Transport::Aggregate => Transport::Aggregate,
        gary::plugin::audio::Transport::VirtualDevice => Transport::VirtualDevice,
        gary::plugin::audio::Transport::Other => Transport::Other,
    }
}

const fn device_kind_from_wit(k: gary::plugin::audio::DeviceKind) -> DeviceKind {
    match k {
        gary::plugin::audio::DeviceKind::Speaker => DeviceKind::Speaker,
        gary::plugin::audio::DeviceKind::Headphones => DeviceKind::Headphones,
        gary::plugin::audio::DeviceKind::Microphone => DeviceKind::Microphone,
        gary::plugin::audio::DeviceKind::Display => DeviceKind::Display,
        gary::plugin::audio::DeviceKind::Other => DeviceKind::Other,
    }
}

fn level_from_wit(l: gary::plugin::audio::Level) -> Level {
    match l {
        gary::plugin::audio::Level::Unavailable => Level::Unavailable,
        gary::plugin::audio::Level::Muted(v) => Level::Muted(Percent::clamped(v)),
        gary::plugin::audio::Level::Active(v) => Level::Active(Percent::clamped(v)),
    }
}

fn airplay_from_wit(a: gary::plugin::audio::AirplayTarget) -> AirplayTarget {
    AirplayTarget {
        name: a.name,
        selected: a.selected,
    }
}

fn audio_from_wit(s: gary::plugin::audio::Snapshot) -> AudioSnapshot {
    AudioSnapshot {
        devices: s
            .devices
            .into_iter()
            .map(|d| DeviceSummary {
                id: d.id,
                name: d.name,
                transport: transport_from_wit(d.transport),
                kind: device_kind_from_wit(d.kind),
                output: d.output,
                input: d.input,
            })
            .collect(),
        output: s.output.map(|d| DeviceState {
            id: d.id,
            name: d.name,
            transport: transport_from_wit(d.transport),
            kind: device_kind_from_wit(d.kind),
            level: level_from_wit(d.level),
        }),
        input: s.input.map(|d| DeviceState {
            id: d.id,
            name: d.name,
            transport: transport_from_wit(d.transport),
            kind: device_kind_from_wit(d.kind),
            level: level_from_wit(d.level),
        }),
    }
}

fn brightness_from_wit(s: gary::plugin::brightness::Snapshot) -> BrightnessSnapshot {
    BrightnessSnapshot {
        displays: s
            .displays
            .into_iter()
            .map(|d| DisplayLevel {
                id: d.id,
                builtin: d.builtin,
                brightness: d.brightness.map(Percent::clamped),
                control: d.control,
            })
            .collect(),
    }
}

fn clock_from_wit(s: gary::plugin::clock::Snapshot) -> ClockSnapshot {
    ClockSnapshot {
        unix: s.unix,
        hour: s.hour,
        minute: s.minute,
        second: s.second,
        text: s.text,
        formatted: s.formatted,
    }
}

fn bluetooth_from_wit(s: gary::plugin::bluetooth::Snapshot) -> BluetoothSnapshot {
    BluetoothSnapshot {
        available: s.available,
        permission: s.permission,
        power: s.power,
        devices: s
            .devices
            .into_iter()
            .map(|d| BluetoothDevice {
                address: d.address,
                name: d.name,
                connected: d.connected,
                battery: d.battery,
            })
            .collect(),
        nearby: s
            .nearby
            .into_iter()
            .map(|n| BluetoothNearby {
                address: n.address,
                name: n.name,
            })
            .collect(),
    }
}

fn topic_from_wit(u: gary::plugin::events::TopicUpdate) -> TopicUpdate {
    match u {
        gary::plugin::events::TopicUpdate::Clock(s) => TopicUpdate::Clock(clock_from_wit(s)),
        gary::plugin::events::TopicUpdate::Audio(s) => TopicUpdate::Audio(audio_from_wit(s)),
        gary::plugin::events::TopicUpdate::Brightness(s) => {
            TopicUpdate::Brightness(brightness_from_wit(s))
        }
        gary::plugin::events::TopicUpdate::Bluetooth(s) => {
            TopicUpdate::Bluetooth(bluetooth_from_wit(s))
        }
    }
}

fn ui_event_from_wit(ev: gary::plugin::ui::UiEvent) -> UiEvent {
    match ev {
        gary::plugin::ui::UiEvent::Press(id) => UiEvent::Press(id),
        gary::plugin::ui::UiEvent::MiddlePress(id) => UiEvent::MiddlePress(id),
        gary::plugin::ui::UiEvent::Scroll(s) => UiEvent::Scroll {
            action: s.action,
            dy: s.dy,
        },
        gary::plugin::ui::UiEvent::Toggle(t) => UiEvent::Toggle {
            action: t.action,
            checked: t.checked,
        },
        gary::plugin::ui::UiEvent::Change(c) => UiEvent::Change {
            action: c.action,
            value: Percent::clamped(c.value),
        },
    }
}

fn media_key_from_wit(ev: gary::plugin::events::MediaKeyEvent) -> MediaKeyEvent {
    let key = match ev.key {
        gary::plugin::events::MediaKey::VolumeUp => MediaKey::VolumeUp,
        gary::plugin::events::MediaKey::VolumeDown => MediaKey::VolumeDown,
        gary::plugin::events::MediaKey::Mute => MediaKey::Mute,
        gary::plugin::events::MediaKey::BrightnessUp => MediaKey::BrightnessUp,
        gary::plugin::events::MediaKey::BrightnessDown => MediaKey::BrightnessDown,
    };
    let mods = ev.modifiers;
    MediaKeyEvent {
        key,
        down: ev.down,
        modifiers: Modifiers {
            shift: mods.contains(gary::plugin::events::Modifiers::SHIFT),
            control: mods.contains(gary::plugin::events::Modifiers::CONTROL),
            option: mods.contains(gary::plugin::events::Modifiers::OPTION),
            command: mods.contains(gary::plugin::events::Modifiers::COMMAND),
        },
    }
}

fn surface_from_wit(ev: gary::plugin::events::SurfaceEvent) -> SurfaceEvent {
    match ev {
        gary::plugin::events::SurfaceEvent::Opened(name) => SurfaceEvent::Opened(name),
        gary::plugin::events::SurfaceEvent::Closed(name) => SurfaceEvent::Closed(name),
    }
}

const fn tone_to_wit(t: Tone) -> gary::plugin::ui::Tone {
    match t {
        Tone::Fg => gary::plugin::ui::Tone::Fg,
        Tone::FgSecondary => gary::plugin::ui::Tone::FgSecondary,
        Tone::FgMuted => gary::plugin::ui::Tone::FgMuted,
        Tone::FgFaint => gary::plugin::ui::Tone::FgFaint,
        Tone::Accent => gary::plugin::ui::Tone::Accent,
        Tone::Good => gary::plugin::ui::Tone::Good,
        Tone::Warn => gary::plugin::ui::Tone::Warn,
        Tone::Bad => gary::plugin::ui::Tone::Bad,
    }
}

const fn weight_to_wit(w: Weight) -> gary::plugin::ui::Weight {
    match w {
        Weight::Regular => gary::plugin::ui::Weight::Regular,
        Weight::Medium => gary::plugin::ui::Weight::Medium,
        Weight::Semibold => gary::plugin::ui::Weight::Semibold,
    }
}

const fn align_to_wit(a: Align) -> gary::plugin::ui::Align {
    match a {
        Align::Start => gary::plugin::ui::Align::Start,
        Align::Center => gary::plugin::ui::Align::Center,
        Align::End => gary::plugin::ui::Align::End,
    }
}

const fn justify_to_wit(j: Justify) -> gary::plugin::ui::Justify {
    match j {
        Justify::Start => gary::plugin::ui::Justify::Start,
        Justify::Center => gary::plugin::ui::Justify::Center,
        Justify::End => gary::plugin::ui::Justify::End,
        Justify::Between => gary::plugin::ui::Justify::Between,
    }
}

const fn icon_to_wit(i: Icon) -> gary::plugin::ui::Icon {
    match i {
        Icon::SpeakerSlash => gary::plugin::ui::Icon::SpeakerSlash,
        Icon::SpeakerWave1 => gary::plugin::ui::Icon::SpeakerWave1,
        Icon::SpeakerWave2 => gary::plugin::ui::Icon::SpeakerWave2,
        Icon::SpeakerWave3 => gary::plugin::ui::Icon::SpeakerWave3,
        Icon::Headphones => gary::plugin::ui::Icon::Headphones,
        Icon::AirplayAudio => gary::plugin::ui::Icon::AirplayAudio,
        Icon::BluetoothWave => gary::plugin::ui::Icon::BluetoothWave,
        Icon::Display => gary::plugin::ui::Icon::Display,
        Icon::Iphone => gary::plugin::ui::Icon::Iphone,
        Icon::Mic => gary::plugin::ui::Icon::Mic,
        Icon::HifiSpeaker => gary::plugin::ui::Icon::HifiSpeaker,
        Icon::Checkmark => gary::plugin::ui::Icon::Checkmark,
        Icon::SunMax => gary::plugin::ui::Icon::SunMax,
        Icon::SunMin => gary::plugin::ui::Icon::SunMin,
        Icon::Clock => gary::plugin::ui::Icon::Clock,
        Icon::Wifi => gary::plugin::ui::Icon::Wifi,
        Icon::BatteryFull => gary::plugin::ui::Icon::BatteryFull,
        Icon::Warning => gary::plugin::ui::Icon::Warning,
        Icon::Settings => gary::plugin::ui::Icon::Settings,
    }
}

fn node_to_wit(node: UiNode) -> gary::plugin::ui::Node {
    match node {
        UiNode::BarPill(p) => gary::plugin::ui::Node::BarPill(gary::plugin::ui::BarPillProps {
            label: p.label,
            active: p.active,
            gap: p.gap,
            px: p.px,
            on_press: p.on_press,
            on_middle_press: p.on_middle_press,
            on_scroll: p.on_scroll,
            children: p.children,
        }),
        UiNode::Popover(p) => gary::plugin::ui::Node::Popover(gary::plugin::ui::PopoverProps {
            width: p.width,
            animate: p.animate,
            children: p.children,
        }),
        UiNode::OsdPill(p) => gary::plugin::ui::Node::OsdPill(gary::plugin::ui::OsdPillProps {
            width: p.width,
            children: p.children,
        }),
        UiNode::PanelHeader(p) => {
            gary::plugin::ui::Node::PanelHeader(gary::plugin::ui::PanelHeaderProps {
                title: p.title,
                subtitle: p.subtitle,
                trailing: p.trailing,
            })
        }
        UiNode::SectionLabel(s) => gary::plugin::ui::Node::SectionLabel(s),
        UiNode::Hairline => gary::plugin::ui::Node::Hairline,
        UiNode::ListRow(p) => gary::plugin::ui::Node::ListRow(gary::plugin::ui::ListRowProps {
            label: p.label,
            icon: p.icon.map(icon_to_wit),
            icon_tone: p.icon_tone.map(tone_to_wit),
            meta: p.meta,
            trailing: p.trailing,
            selected: p.selected,
            disabled: p.disabled,
            on_press: p.on_press,
        }),
        UiNode::Slider(p) => gary::plugin::ui::Node::Slider(gary::plugin::ui::SliderProps {
            value: p.value.value(),
            label: p.label,
            disabled: p.disabled,
            tone: p.tone.map(tone_to_wit),
            on_change: p.on_change,
        }),
        UiNode::ToggleSwitch(p) => {
            gary::plugin::ui::Node::ToggleSwitch(gary::plugin::ui::SwitchProps {
                checked: p.checked,
                label: p.label,
                disabled: p.disabled,
                on_toggle: p.on_toggle,
            })
        }
        UiNode::IconButton(p) => {
            gary::plugin::ui::Node::IconButton(gary::plugin::ui::IconButtonProps {
                icon: icon_to_wit(p.icon),
                label: p.label,
                active: p.active,
                tone: p.tone.map(tone_to_wit),
                on_press: p.on_press,
            })
        }
        UiNode::ProgressTrack(p) => {
            gary::plugin::ui::Node::ProgressTrack(gary::plugin::ui::ProgressTrackProps {
                value: p.value.value(),
                width: p.width,
                muted: p.muted,
                tone: p.tone.map(tone_to_wit),
            })
        }
        UiNode::EmptyState(p) => {
            gary::plugin::ui::Node::EmptyState(gary::plugin::ui::EmptyStateProps {
                icon: icon_to_wit(p.icon),
                message: p.message,
                action_label: p.action_label,
                on_action: p.on_action,
            })
        }
        UiNode::Symbol(p) => gary::plugin::ui::Node::Symbol(gary::plugin::ui::SymbolProps {
            icon: icon_to_wit(p.icon),
            size: p.size,
            tone: p.tone.map(tone_to_wit),
        }),
        UiNode::Label(p) => gary::plugin::ui::Node::Label(gary::plugin::ui::LabelProps {
            text: p.text,
            size: p.size,
            weight: p.weight.map(weight_to_wit),
            tone: p.tone.map(tone_to_wit),
            tabular: p.tabular,
            align: p.align.map(align_to_wit),
            width: p.width,
            truncate: p.truncate,
        }),
        UiNode::Row(p) => gary::plugin::ui::Node::Row(gary::plugin::ui::StackProps {
            gap: p.gap,
            align: p.align.map(align_to_wit),
            justify: p.justify.map(justify_to_wit),
            children: p.children,
        }),
        UiNode::Col(p) => gary::plugin::ui::Node::Col(gary::plugin::ui::StackProps {
            gap: p.gap,
            align: p.align.map(align_to_wit),
            justify: p.justify.map(justify_to_wit),
            children: p.children,
        }),
        UiNode::Spacer => gary::plugin::ui::Node::Spacer,
    }
}

fn tree_to_wit(tree: UiTree) -> gary::plugin::ui::Tree {
    gary::plugin::ui::Tree {
        nodes: tree.nodes.into_iter().map(node_to_wit).collect(),
        root: tree.root,
    }
}
