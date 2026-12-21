use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{
    AwakeMode, CapabilityName, ClockSnapshot, DisplayId, DisplayInfo, NotchRange, Platform, Rect,
};
use gary_wasm::wit::ui;
use gary_wasm::{HostCommand, ValidatedTree, WasmEngine, WasmError, WasmPluginSlot};
use tear_host::Failure;

use super::actions::SlotProfile;

pub fn seed_clock() -> ClockSnapshot {
    ClockSnapshot {
        unix: 1_700_000_000,
        hour: 9,
        minute: 41,
        second: 0,
        text: Arc::from("09:41"),
        formatted: Arc::from("09:41"),
    }
}

#[derive(Default)]
pub struct HarvestedActions {
    pub press: BTreeSet<u32>,
    pub middle_press: BTreeSet<u32>,
    pub scroll: BTreeSet<u32>,
    pub toggle: BTreeSet<u32>,
    pub change: BTreeSet<u32>,
    pub select: BTreeSet<u32>,
    pub all: BTreeSet<u32>,
}

impl HarvestedActions {
    pub fn clear(&mut self) {
        self.press.clear();
        self.middle_press.clear();
        self.scroll.clear();
        self.toggle.clear();
        self.change.clear();
        self.select.clear();
        self.all.clear();
    }

    pub fn harvest(&mut self, tree: &ui::Tree) {
        let mut add = |set: &mut BTreeSet<u32>, opt: Option<u32>| {
            if let Some(id) = opt {
                set.insert(id);
                self.all.insert(id);
            }
        };
        for node in &tree.nodes {
            match node {
                ui::Node::BarPill(p) => {
                    add(&mut self.press, p.on_press);
                    add(&mut self.middle_press, p.on_middle_press);
                    add(&mut self.scroll, p.on_scroll);
                }
                ui::Node::ListRow(p) => add(&mut self.press, p.on_press),
                ui::Node::IconButton(p) => add(&mut self.press, p.on_press),
                ui::Node::EmptyState(p) => {
                    add(&mut self.press, p.action.as_ref().map(|a| a.on_action));
                }
                ui::Node::Slider(p) => add(&mut self.change, p.on_change),
                ui::Node::ToggleSwitch(p) => add(&mut self.toggle, p.on_toggle),
                ui::Node::Segmented(p) => add(&mut self.select, p.on_select),
                ui::Node::Popover(_)
                | ui::Node::OsdPill(_)
                | ui::Node::PanelHeader(_)
                | ui::Node::SectionLabel(_)
                | ui::Node::Hairline
                | ui::Node::ProgressTrack(_)
                | ui::Node::NowPlayingArtwork(_)
                | ui::Node::Symbol(_)
                | ui::Node::Label(_)
                | ui::Node::Row(_)
                | ui::Node::Col(_)
                | ui::Node::Spacer => {}
            }
        }
    }

    pub fn pick(set: &BTreeSet<u32>, fallback: &BTreeSet<u32>, selector: usize) -> Option<u32> {
        let source = if set.is_empty() { fallback } else { set };
        if source.is_empty() {
            return None;
        }
        source.iter().nth(selector % source.len()).copied()
    }
}

#[derive(Clone, Copy)]
pub enum ActionCategory {
    Press,
    MiddlePress,
    Scroll,
    Toggle,
    Change,
    Select,
}

struct ProtectedBaseline {
    brightness: Option<f32>,
    audio_volume: Option<f32>,
    audio_muted: Option<bool>,
    bluetooth_power: Option<bool>,
    awake_mode: AwakeMode,
}

pub const fn required_mutation_capability(mutation: &FakeMutation) -> Option<CapabilityName> {
    match mutation {
        FakeMutation::SetAudioVolume(..)
        | FakeMutation::SetAudioMuted(..)
        | FakeMutation::SetDefaultAudioDevice(..)
        | FakeMutation::SelectAirPlay(..)
        | FakeMutation::SetAppVolume(..)
        | FakeMutation::SetEqualizer(..) => Some(CapabilityName::Audio),
        FakeMutation::SetBrightness(..) => Some(CapabilityName::Brightness),
        FakeMutation::SetBluetoothPower(..)
        | FakeMutation::BluetoothConnect(..)
        | FakeMutation::BluetoothDisconnect(..)
        | FakeMutation::BluetoothPair(..)
        | FakeMutation::BluetoothDiscover(..) => Some(CapabilityName::Bluetooth),
        FakeMutation::MediaCommand(..) | FakeMutation::SeekMedia(..) => {
            Some(CapabilityName::NowPlaying)
        }
        FakeMutation::WifiSetPower(..)
        | FakeMutation::WifiJoin(..)
        | FakeMutation::WifiForget(..) => Some(CapabilityName::WiFi),
        FakeMutation::PowerAction(..) | FakeMutation::StayAwake(..) => Some(CapabilityName::Power),
        FakeMutation::WriteClipboard(..)
        | FakeMutation::WriteClipboardImage(..)
        | FakeMutation::WriteClipboardFiles(..) => Some(CapabilityName::Clipboard),
        FakeMutation::SetMenuBarHidden(..) => Some(CapabilityName::MenuBar),
        FakeMutation::SetDockAutoHide(..) | FakeMutation::SetDockReserve(..) => {
            Some(CapabilityName::Dock)
        }
        FakeMutation::RequestPermission(..) | FakeMutation::OpenSettings(..) => {
            Some(CapabilityName::Permissions)
        }
        FakeMutation::LaunchApp(..)
        | FakeMutation::ActivateApp(..)
        | FakeMutation::QuitApp(..)
        | FakeMutation::RestoreAppFocus(..) => Some(CapabilityName::Apps),
        FakeMutation::Paste => Some(CapabilityName::Paste),
        FakeMutation::PostNotification(..) => Some(CapabilityName::Notify),
        FakeMutation::SetWallpaper(..) => Some(CapabilityName::Wallpaper),
        FakeMutation::PickColor => Some(CapabilityName::ColorPicker),
        FakeMutation::TrayPress(..) => Some(CapabilityName::Tray),
        FakeMutation::SetHyperKey(..) => Some(CapabilityName::HyperKey),
        FakeMutation::SetGlobalHotkeys(..) => Some(CapabilityName::Hotkeys),
        FakeMutation::ScreenCapture(..)
        | FakeMutation::ScreenRecord(..)
        | FakeMutation::ScreenStopRecording(..) => Some(CapabilityName::Screen),
        FakeMutation::StopPluginResources(..) => None,
    }
}

pub const fn required_command_capability(cmd: &HostCommand) -> Option<CapabilityName> {
    match cmd {
        HostCommand::SurfaceSummon(_)
        | HostCommand::SurfaceHide(_)
        | HostCommand::SurfaceToggle(_)
        | HostCommand::TimerAfter { .. }
        | HostCommand::TimerCancel(_) => None,
        HostCommand::PowerAwakeChanged(_) | HostCommand::PowerExecute(_) => {
            Some(CapabilityName::Power)
        }
        HostCommand::RefreshTopic(cap) => Some(*cap),
        HostCommand::LoadAirplay | HostCommand::SelectAirplay(_) => Some(CapabilityName::Audio),
        HostCommand::BluetoothConnect(_)
        | HostCommand::BluetoothDisconnect(_)
        | HostCommand::BluetoothPair(_) => Some(CapabilityName::Bluetooth),
        HostCommand::WifiScan | HostCommand::WifiJoin { .. } | HostCommand::WifiForget(_) => {
            Some(CapabilityName::WiFi)
        }
    }
}

pub struct ManagedSlot {
    pub profile: SlotProfile,
    pub allowed_uses: BTreeSet<CapabilityName>,
    pub slot: WasmPluginSlot,
    pub fake: Arc<FakePlatform>,
    baseline: ProtectedBaseline,
    pub scheduled_tokens: BTreeSet<u64>,
    pub actions: HarvestedActions,
    pick_cursor: usize,
    pub cached_renders: BTreeMap<String, Option<ValidatedTree>>,
}

impl ManagedSlot {
    pub fn open(engine: &WasmEngine, bytes: &[u8], profile: SlotProfile) -> Result<Self, Failure> {
        let fake = Arc::new(FakePlatform::new());
        let display_id = DisplayId::parse("builtin-display")
            .map_err(|e| Failure::assert("display-id", e.to_string()))?;
        let notch = NotchRange::new(656.0, 856.0)
            .ok_or_else(|| Failure::assert("notch", "invalid notch range"))?;
        fake.set_displays(vec![DisplayInfo {
            id: display_id,
            index: 0,
            frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
            band: 38.0,
            notch: Some(notch),
            refresh_rate: 120,
        }]);
        let audio_out = fake.audio_snapshot().output;
        let baseline = ProtectedBaseline {
            brightness: fake.get_brightness(None),
            audio_volume: audio_out.as_ref().and_then(|o| o.volume),
            audio_muted: audio_out.as_ref().and_then(|o| o.muted),
            bluetooth_power: fake.bluetooth_snapshot().power,
            awake_mode: fake.stay_awake_mode(),
        };
        let allowed_uses = profile.allowed_uses();
        let platform: Arc<dyn Platform> = fake.clone();
        let holder = profile.holder_id();
        let mut slot = WasmPluginSlot::load_bytes(
            engine,
            bytes,
            holder,
            platform,
            allowed_uses.clone(),
            profile.subscribed_topics(),
        )
        .map_err(|e| Failure::assert("wasm-load", format!("{holder}: {e}")))?;
        slot.seed_platform_topics(Some(&seed_clock()))
            .map_err(|e| Failure::assert("wasm-seed", format!("{holder}: {e}")))?;
        let mut managed = Self {
            profile,
            allowed_uses,
            slot,
            fake,
            baseline,
            scheduled_tokens: BTreeSet::new(),
            actions: HarvestedActions::default(),
            pick_cursor: 0,
            cached_renders: BTreeMap::new(),
        };
        managed.drain_and_verify_commands()?;
        managed.verify_invariants()?;
        Ok(managed)
    }

    pub const fn holder(&self) -> &'static str {
        self.profile.holder_id()
    }

    pub fn invalidate_render_cache(&mut self) {
        self.cached_renders.clear();
    }

    fn verify_host_command(&self, cmd: &HostCommand) -> Result<(), Failure> {
        if let Some(cap) = required_command_capability(cmd)
            && !self.allowed_uses.contains(&cap)
        {
            return Err(Failure::assert(
                "unauthorized-host-command",
                format!(
                    "{} emitted command {cmd:?} requiring undeclared capability {cap}",
                    self.holder()
                ),
            ));
        }
        Ok(())
    }

    pub fn drain_and_verify_commands(&mut self) -> Result<usize, Failure> {
        let holder = self.holder();
        self.slot
            .check_invariants()
            .map_err(|v| Failure::assert("slot-invariants", format!("{holder}: {v}")))?;
        let cmds = self.slot.drain_commands();
        let count = cmds.len();
        for cmd in cmds {
            self.verify_host_command(&cmd)?;
            match cmd {
                HostCommand::TimerAfter { token, .. } => {
                    self.scheduled_tokens.insert(token);
                }
                HostCommand::TimerCancel(token) => {
                    self.scheduled_tokens.remove(&token);
                }
                HostCommand::SurfaceSummon(_)
                | HostCommand::SurfaceHide(_)
                | HostCommand::SurfaceToggle(_)
                | HostCommand::PowerAwakeChanged(_)
                | HostCommand::RefreshTopic(_)
                | HostCommand::LoadAirplay
                | HostCommand::SelectAirplay(_)
                | HostCommand::BluetoothConnect(_)
                | HostCommand::BluetoothDisconnect(_)
                | HostCommand::BluetoothPair(_)
                | HostCommand::WifiScan
                | HostCommand::WifiJoin { .. }
                | HostCommand::WifiForget(_)
                | HostCommand::PowerExecute(_) => {}
            }
        }
        Ok(count)
    }

    pub fn verify_invariants(&self) -> Result<(), Failure> {
        let holder = self.holder();
        self.slot
            .check_invariants()
            .map_err(|v| Failure::assert("slot-invariants", format!("{holder}: {v}")))?;
        self.fake
            .check_invariants()
            .map_err(|v| Failure::assert("fake-invariants", format!("{holder}: {v}")))?;
        let mutations = self.fake.take_mutations();
        if self.allowed_uses.is_empty() {
            if let Some(first) = mutations.first() {
                return Err(Failure::assert(
                    "denied-cap-mutated-platform",
                    format!("{holder} executed mutation {first:?} with empty allowed_uses"),
                ));
            }
        } else {
            for mutation in &mutations {
                let allowed = required_mutation_capability(mutation)
                    .is_some_and(|cap| self.allowed_uses.contains(&cap));
                if !allowed {
                    return Err(Failure::assert(
                        "unauthorized-platform-mutation",
                        format!(
                            "{holder} executed {mutation:?} outside allowed_uses {:?}",
                            self.allowed_uses
                        ),
                    ));
                }
            }
        }
        self.verify_ungranted_baselines()
    }

    fn verify_ungranted_baselines(&self) -> Result<(), Failure> {
        let holder = self.holder();
        if !self.allowed_uses.contains(&CapabilityName::Brightness) {
            let cur = self.fake.get_brightness(None);
            if cur != self.baseline.brightness {
                return Err(Failure::mismatch(
                    "denied-cap-brightness-changed",
                    self.baseline.brightness,
                    cur,
                ));
            }
        }
        if !self.allowed_uses.contains(&CapabilityName::Audio) {
            let cur_out = self.fake.audio_snapshot().output;
            let cur_vol = cur_out.as_ref().and_then(|o| o.volume);
            let cur_muted = cur_out.as_ref().and_then(|o| o.muted);
            if cur_vol != self.baseline.audio_volume || cur_muted != self.baseline.audio_muted {
                return Err(Failure::assert(
                    "denied-cap-audio-changed",
                    format!(
                        "{holder} changed audio from ({:?}, {:?}) to ({cur_vol:?}, {cur_muted:?})",
                        self.baseline.audio_volume, self.baseline.audio_muted
                    ),
                ));
            }
        }
        if !self.allowed_uses.contains(&CapabilityName::Bluetooth) {
            let cur = self.fake.bluetooth_snapshot().power;
            if cur != self.baseline.bluetooth_power {
                return Err(Failure::mismatch(
                    "denied-cap-bluetooth-changed",
                    self.baseline.bluetooth_power,
                    cur,
                ));
            }
        }
        if !self.allowed_uses.contains(&CapabilityName::Power) {
            let cur = self.fake.stay_awake_mode();
            if cur != self.baseline.awake_mode {
                return Err(Failure::assert(
                    "denied-cap-awake-changed",
                    format!(
                        "{holder} changed stay_awake from {:?} to {cur:?}",
                        self.baseline.awake_mode
                    ),
                ));
            }
        }
        Ok(())
    }

    pub fn resolve_action(
        &mut self,
        category: ActionCategory,
        use_known: bool,
        selector: u32,
    ) -> u32 {
        if !use_known {
            return selector;
        }
        let idx = (selector as usize).wrapping_add(self.pick_cursor);
        self.pick_cursor = self.pick_cursor.wrapping_add(1);
        let set = match category {
            ActionCategory::Press => &self.actions.press,
            ActionCategory::MiddlePress => &self.actions.middle_press,
            ActionCategory::Scroll => &self.actions.scroll,
            ActionCategory::Toggle => &self.actions.toggle,
            ActionCategory::Change => &self.actions.change,
            ActionCategory::Select => &self.actions.select,
        };
        HarvestedActions::pick(set, &self.actions.all, idx).unwrap_or(selector)
    }

    pub fn reload_valid(&mut self, engine: &WasmEngine, bytes: &[u8]) -> Result<(), Failure> {
        self.drain_and_verify_commands()?;
        self.verify_invariants()?;
        let holder = self.holder();
        let platform: Arc<dyn Platform> = self.fake.clone();
        let mut fresh = WasmPluginSlot::load_bytes(
            engine,
            bytes,
            holder,
            platform,
            self.allowed_uses.clone(),
            self.profile.subscribed_topics(),
        )
        .map_err(|e| Failure::assert("wasm-reload-valid", format!("{holder}: {e}")))?;
        fresh
            .seed_platform_topics(Some(&seed_clock()))
            .map_err(|e| Failure::assert("wasm-reload-seed", format!("{holder}: {e}")))?;
        if fresh.is_trapped() {
            return Err(Failure::assert(
                "wasm-reload-still-trapped",
                format!("{holder} reported is_trapped() after clean reload"),
            ));
        }
        self.slot = fresh;
        self.scheduled_tokens.clear();
        self.actions.clear();
        self.cached_renders.clear();
        self.pick_cursor = 0;
        self.drain_and_verify_commands()?;
        Ok(())
    }
}

pub fn check_render_coherence(
    holder: &str,
    surface: &str,
    first: &Option<ValidatedTree>,
    second: &Option<ValidatedTree>,
) -> Result<(), Failure> {
    match (first, second) {
        (None, None) => Ok(()),
        (Some(a), Some(b)) => {
            let same_arc = std::ptr::eq(std::ptr::from_ref(&**a), std::ptr::from_ref(&**b));
            if !same_arc {
                return Err(Failure::assert(
                    "render-cache-miss",
                    format!("{holder}/{surface}: consecutive render did not hit Arc tree_cache"),
                ));
            }
            if format!("{:?}", **a) != format!("{:?}", **b) {
                return Err(Failure::assert(
                    "render-cache-diverged",
                    format!("{holder}/{surface}: consecutive render trees diverged"),
                ));
            }
            Ok(())
        }
        _ => Err(Failure::assert(
            "render-cache-presence-mismatch",
            format!("{holder}/{surface}: consecutive render changed Some/None presence"),
        )),
    }
}

pub fn check_guest_call<T>(
    holder: &str,
    tag: &str,
    was_trapped: bool,
    is_trapped_now: bool,
    res: Result<T, WasmError>,
) -> Result<Option<T>, Failure> {
    if was_trapped {
        match res {
            Err(WasmError::Trapped(_)) => {
                if !is_trapped_now {
                    return Err(Failure::assert(
                        "trapped-flag-cleared",
                        format!("{holder}: is_trapped() became false without reload"),
                    ));
                }
                Ok(None)
            }
            Ok(_) => Err(Failure::assert(
                "trapped-slot-succeeded",
                format!("{holder}: {tag} succeeded on an already-trapped slot"),
            )),
            Err(other) => Err(Failure::assert(
                "trapped-slot-wrong-error",
                format!("{holder}: {tag} expected WasmError::Trapped, got {other}"),
            )),
        }
    } else {
        match res {
            Ok(val) => Ok(Some(val)),
            Err(e) => Err(Failure::assert(tag, format!("{holder}: {e}"))),
        }
    }
}
