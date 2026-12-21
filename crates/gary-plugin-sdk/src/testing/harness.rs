//! High-level plugin test harness driving UI events and asserting observed effects.

use crate::domain::{
    AirplayTarget, AudioSnapshot, AwakeMode, BatterySnapshot, BluetoothSnapshot,
    BrightnessSnapshot, ClockSnapshot, FocusSnapshot, NowPlayingSnapshot, Percent, WifiNetwork,
    WifiSnapshot,
};
use crate::effects::Effect;
use crate::plugin::{GaryPlugin, Input, Runtime, RuntimeError};
use crate::testing::MockHost;
use crate::ui::{DragPhase, UiEvent, UiNode, UiTree};

/// Test harness owning a [`Runtime<P>`] and a recording [`MockHost`].
pub struct Harness<P: GaryPlugin> {
    runtime: Runtime<P>,
    pub host: MockHost,
}

impl<P: GaryPlugin> Default for Harness<P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P: GaryPlugin> Harness<P> {
    #[must_use]
    pub fn new() -> Self {
        Self {
            runtime: Runtime::new(),
            host: MockHost::new(),
        }
    }

    #[must_use]
    pub fn with_audio(mut self, audio: AudioSnapshot) -> Self {
        self.host.audio = audio.clone();
        self.runtime.topics_mut().audio = Some(audio);
        self
    }

    #[must_use]
    pub fn with_brightness(mut self, brightness: BrightnessSnapshot) -> Self {
        self.host.brightness = brightness.clone();
        self.runtime.topics_mut().brightness = Some(brightness);
        self
    }

    #[must_use]
    pub fn with_clock(mut self, clock: ClockSnapshot) -> Self {
        self.host.clock = clock.clone();
        self.runtime.topics_mut().clock = Some(clock);
        self
    }

    #[must_use]
    pub fn with_airplay(mut self, targets: Vec<AirplayTarget>) -> Self {
        self.host.airplay_targets = targets;
        self
    }

    #[must_use]
    pub fn with_bluetooth(mut self, bluetooth: BluetoothSnapshot) -> Self {
        self.host.bluetooth = bluetooth.clone();
        self.runtime.topics_mut().bluetooth = Some(bluetooth);
        self
    }

    #[must_use]
    pub fn with_battery(mut self, battery: BatterySnapshot) -> Self {
        self.host.battery = battery;
        self.runtime.topics_mut().battery = Some(battery);
        self
    }

    #[must_use]
    pub fn with_focus(mut self, focus: FocusSnapshot) -> Self {
        self.host.focus = focus.clone();
        self.runtime.topics_mut().focus = Some(focus);
        self
    }

    #[must_use]
    pub fn with_now_playing(mut self, now_playing: NowPlayingSnapshot) -> Self {
        self.host.now_playing = now_playing.clone();
        self.runtime.topics_mut().now_playing = Some(now_playing);
        self
    }

    #[must_use]
    pub fn with_wifi(mut self, wifi: WifiSnapshot) -> Self {
        self.host.wifi = wifi.clone();
        self.runtime.topics_mut().wifi = Some(wifi);
        self
    }

    #[must_use]
    pub fn with_wifi_networks(mut self, networks: Vec<WifiNetwork>) -> Self {
        self.host.wifi_networks = networks;
        self
    }

    #[must_use]
    pub fn with_power_awake(mut self, mode: AwakeMode) -> Self {
        self.host.power_awake = mode;
        self.runtime.topics_mut().power_awake = Some(mode);
        self
    }

    pub fn fail_next_effect(&mut self, message: impl Into<String>) {
        self.host.fail_next_effect = Some(message.into());
    }

    pub fn try_send(&mut self, input: Input<P::Event>) -> Result<(), RuntimeError> {
        self.runtime.dispatch(input, &mut self.host)
    }

    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn send(&mut self, input: Input<P::Event>) {
        if let Err(err) = self.try_send(input) {
            panic!("plugin dispatch failed: {err}");
        }
    }

    #[track_caller]
    pub fn send_action(&mut self, event: P::Event) {
        self.send(Input::Action(event));
    }

    pub fn try_render(&mut self, surface: &str) -> Result<Option<UiTree>, RuntimeError> {
        self.runtime.render(surface)
    }

    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn render(&mut self, surface: &str) -> Option<UiTree> {
        match self.try_render(surface) {
            Ok(tree) => tree,
            Err(err) => panic!("plugin render({surface}) failed: {err}"),
        }
    }

    pub fn try_dispatch_ui(&mut self, ev: UiEvent) -> Result<(), RuntimeError> {
        self.runtime.dispatch_ui_event(ev, &mut self.host)
    }

    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn dispatch_ui(&mut self, ev: UiEvent) {
        if let Err(err) = self.try_dispatch_ui(ev) {
            panic!("plugin ui dispatch failed: {err}");
        }
    }

    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    fn render_tree(&mut self, surface: &str) -> UiTree {
        let Some(tree) = self.render(surface) else {
            panic!("surface {surface} rendered None");
        };
        tree
    }

    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn press_bar_pill(&mut self, surface: &str) {
        let tree = self.render_tree(surface);
        let Some(action) = find_bar_pill_action(&tree, BarPillAction::Press) else {
            panic!("surface {surface} has no bar pill with on_press");
        };
        self.dispatch_ui(UiEvent::Press(action));
    }

    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn middle_press_bar_pill(&mut self, surface: &str) {
        let tree = self.render_tree(surface);
        let Some(action) = find_bar_pill_action(&tree, BarPillAction::MiddlePress) else {
            panic!("surface {surface} has no bar pill with on_middle_press");
        };
        self.dispatch_ui(UiEvent::MiddlePress(action));
    }

    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn scroll_bar_pill(&mut self, surface: &str, dy: f32) {
        let tree = self.render_tree(surface);
        let Some(action) = find_bar_pill_action(&tree, BarPillAction::Scroll) else {
            panic!("surface {surface} has no bar pill with on_scroll");
        };
        self.dispatch_ui(UiEvent::Scroll { action, dy });
    }

    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn click_row(&mut self, surface: &str, label: &str) {
        let tree = self.render_tree(surface);
        let Some(action) = tree.nodes.iter().find_map(|node| {
            if let UiNode::ListRow(p) = node
                && p.label == label
            {
                p.on_press
            } else {
                None
            }
        }) else {
            panic!("surface {surface} has no clickable row {label:?}");
        };
        self.dispatch_ui(UiEvent::Press(action));
    }

    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn slide(&mut self, surface: &str, label: &str, value: Percent) {
        let tree = self.render_tree(surface);
        let Some(action) = tree.nodes.iter().find_map(|node| {
            if let UiNode::Slider(p) = node
                && p.label == label
            {
                p.on_change
            } else {
                None
            }
        }) else {
            panic!("surface {surface} has no slider {label:?}");
        };
        self.dispatch_ui(UiEvent::Change {
            action,
            value,
            phase: DragPhase::Commit,
        });
    }

    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn click_icon_button(&mut self, surface: &str, label: &str) {
        let tree = self.render_tree(surface);
        let Some(action) = tree.nodes.iter().find_map(|node| {
            if let UiNode::IconButton(p) = node
                && p.label == label
            {
                p.on_press
            } else {
                None
            }
        }) else {
            panic!("surface {surface} has no icon button {label:?}");
        };
        self.dispatch_ui(UiEvent::Press(action));
    }

    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn select_segmented(&mut self, surface: &str, index: u32) {
        let tree = self.render_tree(surface);
        let Some(action) = tree.nodes.iter().find_map(|node| {
            if let UiNode::Segmented(p) = node {
                p.on_select
            } else {
                None
            }
        }) else {
            panic!("surface {surface} has no segmented control with on_select");
        };
        self.dispatch_ui(UiEvent::Select { action, index });
    }

    pub fn clear_effects(&mut self) {
        self.host.recorded_effects.clear();
    }

    #[track_caller]
    #[expect(clippy::panic, reason = "test harness assertion helper")]
    pub fn observe(&mut self, expected: &[Effect]) {
        let actual = std::mem::take(&mut self.host.recorded_effects);
        if actual != expected {
            panic!("observed effects mismatch\nexpected: {expected:#?}\n  actual: {actual:#?}");
        }
    }

    #[must_use]
    pub const fn state(&self) -> &P::State {
        self.runtime.state()
    }

    #[must_use]
    pub fn registered_ui_events(&self, surface: &str) -> Vec<UiEvent> {
        self.runtime.registered_ui_events(surface)
    }
}

enum BarPillAction {
    Press,
    MiddlePress,
    Scroll,
}

fn find_bar_pill_action(tree: &UiTree, kind: BarPillAction) -> Option<u32> {
    tree.nodes.iter().find_map(|node| {
        if let UiNode::BarPill(p) = node {
            match kind {
                BarPillAction::Press => p.on_press,
                BarPillAction::MiddlePress => p.on_middle_press,
                BarPillAction::Scroll => p.on_scroll,
            }
        } else {
            None
        }
    })
}
