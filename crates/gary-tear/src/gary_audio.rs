//! Synchronous zero-wait Tear model for the built-in `gary.audio` plugin.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{AirPlayTarget, AudioDeviceSummary, AudioScope, Platform, WallTime};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::plugin_harness::PluginHarness;
use crate::ui_check::{PANEL_SHADOW_PAD, VisualOpts};

const AUDIO_ID: &str = "gary.audio";
const BAR_TARGET: &str = "builtin.bar";
const PANEL_TARGET: &str = "gary.audio:panel";

static MATRIX_CHECKED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum AudioAction {
    SetVolume {
        scope: AudioScope,
        volume: f32,
    },
    SetMuted {
        scope: AudioScope,
        muted: bool,
    },
    ConfigureDevices {
        multi_input: bool,
        with_input: bool,
    },
    SetAirplay {
        targets: Vec<AirPlayTarget>,
        error: Option<String>,
    },
    ClickBar,
    ClickPanelControl {
        label: String,
    },
    SetEnabled {
        enabled: bool,
    },
}

fn shell_config_json(enabled: bool) -> String {
    if enabled {
        format!(r#"{{ "enabled": ["{AUDIO_ID}"], "bar": {{ "right": ["{AUDIO_ID}"] }} }}"#)
    } else {
        r#"{ "enabled": [] }"#.to_owned()
    }
}

fn build_devices(with_input: bool, multi_input: bool) -> Vec<AudioDeviceSummary> {
    let mut devices = vec![
        AudioDeviceSummary {
            id: "builtin-out".to_owned(),
            name: "MacBook Pro Speakers".to_owned(),
            transport: "builtIn".to_owned(),
            output: true,
            input: false,
        },
        AudioDeviceSummary {
            id: "airpods-out".to_owned(),
            name: "AirPods Pro".to_owned(),
            transport: "bluetooth".to_owned(),
            output: true,
            input: false,
        },
    ];
    if with_input {
        devices.push(AudioDeviceSummary {
            id: "builtin-in".to_owned(),
            name: "MacBook Pro Microphone".to_owned(),
            transport: "builtIn".to_owned(),
            output: false,
            input: true,
        });
        if multi_input {
            devices.push(AudioDeviceSummary {
                id: "usb-in".to_owned(),
                name: "USB Studio Mic".to_owned(),
                transport: "usb".to_owned(),
                output: false,
                input: true,
            });
        }
    }
    devices
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum AirplayModel {
    Idle,
    Loaded(Vec<AirPlayTarget>),
    Error(String),
}

pub struct AudioApp {
    harness: PluginHarness,
    fake: Arc<FakePlatform>,
    enabled: bool,
    panel_open: bool,
    with_input: bool,
    multi_input: bool,
    airplay: AirplayModel,
}

impl AudioApp {
    fn open() -> Result<Self, Failure> {
        let fake = Arc::new(FakePlatform::new());
        let devices = build_devices(true, false);
        fake.set_audio_devices(
            devices,
            Some("builtin-out".to_owned()),
            Some("builtin-in".to_owned()),
        );
        let platform: Arc<dyn Platform> = Arc::clone(&fake) as Arc<dyn Platform>;
        let harness = PluginHarness::boot(
            "audio",
            &shell_config_json(true),
            platform,
            4545,
            |_| Ok(()),
        )?;
        let mut app = Self {
            harness,
            fake,
            enabled: true,
            panel_open: false,
            with_input: true,
            multi_input: false,
            airplay: AirplayModel::Idle,
        };
        if !MATRIX_CHECKED.load(Ordering::Relaxed) {
            app.check_visual_matrix()?;
            MATRIX_CHECKED.store(true, Ordering::Relaxed);
        }
        Ok(app)
    }

    fn check_visual_matrix(&mut self) -> Result<(), Failure> {
        let long_name = "Studio Monitor Thunderbolt Audio Interface Pro Ultra Edition";
        let mut many: Vec<AudioDeviceSummary> = (0..6)
            .map(|i| AudioDeviceSummary {
                id: format!("out-{i}"),
                name: if i == 0 {
                    long_name.to_owned()
                } else {
                    format!("Audio Output Device #{i}")
                },
                transport: if i % 2 == 0 { "builtin" } else { "bluetooth" }.to_owned(),
                output: true,
                input: false,
            })
            .collect();
        many.push(AudioDeviceSummary {
            id: "builtin-in".to_owned(),
            name: "MacBook Pro Microphone".to_owned(),
            transport: "builtIn".to_owned(),
            output: false,
            input: true,
        });
        many.push(AudioDeviceSummary {
            id: "usb-in".to_owned(),
            name: "USB Studio Condenser Microphone".to_owned(),
            transport: "usb".to_owned(),
            output: false,
            input: true,
        });
        self.fake.set_audio_devices(
            many,
            Some("out-0".to_owned()),
            Some("builtin-in".to_owned()),
        );
        let _ = self.fake.set_audio_volume(AudioScope::Output, 0.0);
        let _ = self.fake.set_audio_muted(AudioScope::Output, true);
        self.tick();
        let allowed = [long_name];
        let opts = VisualOpts::panel(PANEL_SHADOW_PAD).allow_text_cut(&allowed);
        let elements = self
            .harness
            .check_bar_and_panel_visuals(AUDIO_ID, Some("panel"), &opts)?;
        let has_idle_hint = elements.iter().any(|e| {
            !e.exiting && e.text.as_deref() == Some("Refresh to search for AirPlay devices")
        });
        if !has_idle_hint {
            return Err(Failure::assert(
                "audio-airplay-idle-hint-missing",
                "expected idle AirPlay hint text instead of blank space",
            ));
        }
        let _ = self.fake.set_audio_volume(AudioScope::Output, 1.0);
        let _ = self.fake.set_audio_muted(AudioScope::Output, false);
        self.tick();
        let _ = self
            .harness
            .check_bar_and_panel_visuals(AUDIO_ID, Some("panel"), &opts)?;
        self.fake.set_audio_devices(
            build_devices(true, false),
            Some("builtin-out".to_owned()),
            Some("builtin-in".to_owned()),
        );
        self.tick();
        self.check_real_device_quick_eq_round_trip()?;
        self.fake.set_audio_devices(
            build_devices(true, false),
            Some("builtin-out".to_owned()),
            Some("builtin-in".to_owned()),
        );
        self.tick();
        drop(self.fake.take_mutations());
        Ok(())
    }

    fn check_real_device_quick_eq_round_trip(&mut self) -> Result<(), Failure> {
        use gary_equalizer::{EqualizerEvent, EqualizerMachine, OutputState};
        use gary_types::AudioOutputKind;

        const REAL_DEVICES: [(&str, &str, &str, AudioOutputKind); 4] = [
            (
                "BuiltInSpeakerDevice",
                "MacBook Pro Speakers",
                "builtin",
                AudioOutputKind::MacBookSpeakers,
            ),
            (
                "BuiltInHeadphoneOutputDevice",
                "External Headphones",
                "builtin",
                AudioOutputKind::WiredHeadphones,
            ),
            (
                "90-9C-4A-D5-EC-BD:output",
                "Sander’s AirPods Max",
                "bluetooth",
                AudioOutputKind::AirPodsMax,
            ),
            (
                "AppleUSBAudioEngine:Apple Inc.:Studio Display XDR:00008150-001239363A88401C:10,11",
                "Studio Display XDR",
                "usb",
                AudioOutputKind::StudioDisplay,
            ),
        ];

        let _ = self.harness.click(BAR_TARGET, "Audio".to_owned())?;
        self.tick();
        let mut machine = EqualizerMachine::new(Default::default());
        for (uid, name, transport, expected_kind) in REAL_DEVICES {
            let actual_kind = AudioOutputKind::classify(name, transport);
            if actual_kind != expected_kind {
                return Err(Failure::mismatch(
                    "real-uid-classify",
                    format!("{expected_kind:?}"),
                    format!("{actual_kind:?}"),
                ));
            }
            let devs = vec![AudioDeviceSummary {
                id: uid.to_owned(),
                name: name.to_owned(),
                transport: transport.to_owned(),
                output: true,
                input: false,
            }];
            self.fake
                .set_audio_devices(devs, Some(uid.to_owned()), None);
            let _ = machine.step(EqualizerEvent::SetOutput(OutputState::Connected {
                id: uid.to_owned(),
                name: name.to_owned(),
                transport: transport.to_owned(),
            }));
            self.tick();
            let _ = self.harness.driver_mut().drain_pending_actions();

            let quick = actual_kind.quick_presets();
            for &preset in quick.iter().cycle().skip(1).take(4) {
                let _ = self.harness.click(PANEL_TARGET, preset.label.to_owned())?;
                self.tick();
                let actions = self.harness.driver_mut().drain_pending_actions();
                let expected_action = format!("gary-equalizer:preset:{}", preset.id);
                if !actions.contains(&expected_action) {
                    return Err(Failure::assert(
                        "real-uid-quick-action",
                        format!("{name} {:?} -> {actions:?}", preset.label),
                    ));
                }
                let _ = machine.step(EqualizerEvent::SelectPreset(preset.id.to_owned()));
                let summary = machine.summary();
                let expected_meta = summary.preset_name.clone();
                let expected_status = if summary.active { "Active" } else { "Off" };
                let now = self.harness.now();
                self.harness.driver_mut().set_equalizer_summary(
                    now,
                    WallTime::EPOCH,
                    Some(summary),
                );
                self.tick();
                let elements = self.harness.surface_elements(PANEL_TARGET)?;
                let has_text = |s: &str| {
                    elements
                        .iter()
                        .any(|el| el.get("text").and_then(Value::as_str) == Some(s))
                };
                if !has_text(expected_status) || !has_text(&expected_meta) {
                    return Err(Failure::assert(
                        "real-uid-summary-stale",
                        format!(
                            "{name} preset {} missing {expected_status:?}/{expected_meta:?}",
                            preset.id
                        ),
                    ));
                }
            }
        }
        let _ = self.harness.click(BAR_TARGET, "Audio".to_owned())?;
        let now = self.harness.now();
        self.harness
            .driver_mut()
            .set_equalizer_summary(now, WallTime::EPOCH, None);
        self.tick();
        Ok(())
    }

    fn tick(&mut self) {
        self.harness.now_ms += 1000;
        let now = self.harness.now();
        let _ignored = self.harness.driver_mut().tick_feeds(now, WallTime::EPOCH);
        self.harness
            .driver_mut()
            .flush_plugin_events(now, WallTime::EPOCH);
    }

    fn assert_bar_matches(&mut self) -> Result<(), Failure> {
        let elements = self.harness.bar_elements()?;
        let has_pill = elements
            .iter()
            .any(|el| el.get("label").and_then(Value::as_str) == Some("Audio"));
        if has_pill != self.enabled {
            return Err(Failure::mismatch("audio-bar-pill", self.enabled, has_pill));
        }
        Ok(())
    }

    fn assert_panel_matches(&mut self) -> Result<(), Failure> {
        if !self.enabled || !self.panel_open {
            return Ok(());
        }
        let elements = self.harness.surface_elements(PANEL_TARGET)?;
        let has_label = |needle: &str| {
            elements
                .iter()
                .any(|el| el.get("label").and_then(Value::as_str) == Some(needle))
        };
        let has_text = |needle: &str| {
            elements
                .iter()
                .any(|el| el.get("text").and_then(Value::as_str) == Some(needle))
        };
        if !has_label("Output volume") {
            return Err(Failure::assert(
                "missing-output-slider",
                "expected 'Output volume' slider in panel",
            ));
        }
        let has_input = has_label("Input volume");
        if has_input != self.with_input {
            return Err(Failure::mismatch(
                "audio-input-slider",
                self.with_input,
                has_input,
            ));
        }
        let has_second_mic = has_label("USB Studio Mic");
        let expect_second_mic = self.with_input && self.multi_input;
        if has_second_mic != expect_second_mic {
            return Err(Failure::mismatch(
                "audio-multi-input-list",
                expect_second_mic,
                has_second_mic,
            ));
        }
        if !has_label("Refresh AirPlay") {
            return Err(Failure::assert(
                "missing-airplay-refresh",
                "expected 'Refresh AirPlay' button in panel",
            ));
        }
        let snap = self.fake.audio_snapshot();
        let expected_quick = snap
            .output
            .as_ref()
            .map_or(gary_types::AudioOutputKind::ExternalOutput, |o| {
                gary_types::AudioOutputKind::classify(&o.name, &o.transport)
            })
            .quick_presets();
        for preset in expected_quick {
            if !has_label(preset.label) {
                return Err(Failure::assert(
                    "missing-quick-eq-segment",
                    format!(
                        "expected quick EQ segment {:?} for output {:?}",
                        preset.label,
                        snap.output.as_ref().map(|o| o.name.as_str())
                    ),
                ));
            }
        }
        match &self.airplay {
            AirplayModel::Idle => {
                if has_text("Searching...") || has_text("No AirPlay devices") {
                    return Err(Failure::assert(
                        "unexpected-airplay-status",
                        "expected no AirPlay status text while Idle",
                    ));
                }
                match self.fake.airplay_targets() {
                    Ok(targets) => {
                        for target in targets {
                            if has_label(&target.name) {
                                return Err(Failure::assert(
                                    "unexpected-airplay-autoload",
                                    format!(
                                        "AirPlay target {:?} appeared before Refresh AirPlay",
                                        target.name
                                    ),
                                ));
                            }
                        }
                    }
                    Err(msg) => {
                        if has_text(&msg) {
                            return Err(Failure::assert(
                                "unexpected-airplay-autoload-error",
                                format!("AirPlay error {msg:?} appeared before Refresh AirPlay"),
                            ));
                        }
                    }
                }
            }
            AirplayModel::Loaded(targets) => {
                if targets.is_empty() {
                    if !has_text("No AirPlay devices") {
                        return Err(Failure::assert(
                            "missing-no-airplay-devices",
                            "expected 'No AirPlay devices' when refreshed list is empty",
                        ));
                    }
                } else {
                    for target in targets {
                        if !has_label(&target.name) {
                            return Err(Failure::assert(
                                "missing-airplay-row",
                                format!("expected AirPlay target {:?}", target.name),
                            ));
                        }
                    }
                }
            }
            AirplayModel::Error(msg) => {
                if !has_text(msg) {
                    return Err(Failure::assert(
                        "missing-airplay-error",
                        format!("expected AirPlay error {msg:?}"),
                    ));
                }
            }
        }
        Ok(())
    }

    fn apply(&mut self, action: AudioAction) -> Result<Value, Failure> {
        match action {
            AudioAction::SetVolume { scope, volume } => {
                let _ok = self.fake.set_audio_volume(scope, volume);
                self.tick();
                self.assert_bar_matches()?;
                self.assert_panel_matches()?;
                Ok(json!({ "scope": scope, "volume": volume }))
            }
            AudioAction::SetMuted { scope, muted } => {
                let _ok = self.fake.set_audio_muted(scope, muted);
                self.tick();
                self.assert_bar_matches()?;
                self.assert_panel_matches()?;
                Ok(json!({ "scope": scope, "muted": muted }))
            }
            AudioAction::ConfigureDevices {
                multi_input,
                with_input,
            } => {
                self.with_input = with_input;
                self.multi_input = multi_input;
                let devices = build_devices(with_input, multi_input);
                let in_id = with_input.then(|| "builtin-in".to_owned());
                self.fake
                    .set_audio_devices(devices, Some("builtin-out".to_owned()), in_id);
                self.tick();
                self.assert_panel_matches()?;
                Ok(json!({ "withInput": with_input, "multiInput": multi_input }))
            }
            AudioAction::SetAirplay { targets, error } => {
                let next = match error {
                    Some(msg) => Err(msg),
                    None => Ok(targets),
                };
                self.fake.set_airplay_targets(next);
                Ok(json!({ "updated": true }))
            }
            AudioAction::ClickBar => {
                let res = self.harness.click(BAR_TARGET, "Audio".to_owned())?;
                if self.enabled {
                    self.panel_open = !self.panel_open;
                    if self.panel_open {
                        self.tick();
                    } else {
                        self.airplay = AirplayModel::Idle;
                    }
                    self.assert_panel_matches()?;
                }
                Ok(res)
            }
            AudioAction::ClickPanelControl { label } => {
                let _ignored = self.fake.take_mutations();
                let before = self.fake.audio_snapshot();
                let res = self.harness.click(PANEL_TARGET, label.clone())?;
                self.tick();
                let mutations = self.fake.take_mutations();
                if !self.enabled {
                    if !mutations.is_empty() {
                        return Err(Failure::assert(
                            "unexpected-disabled-mutation",
                            format!("did not expect mutations for {label:?}: {mutations:?}"),
                        ));
                    }
                    return Ok(res);
                }

                let expected = match label.as_str() {
                    "Mute output" => before
                        .output
                        .as_ref()
                        .filter(|o| !o.muted.unwrap_or(false))
                        .map(|_| FakeMutation::SetAudioMuted(AudioScope::Output, true)),
                    "Unmute output" => before
                        .output
                        .as_ref()
                        .filter(|o| o.muted.unwrap_or(false))
                        .map(|_| FakeMutation::SetAudioMuted(AudioScope::Output, false)),
                    "Mute input" => before
                        .input
                        .as_ref()
                        .filter(|i| !i.muted.unwrap_or(false))
                        .map(|_| FakeMutation::SetAudioMuted(AudioScope::Input, true)),
                    "Unmute input" => before
                        .input
                        .as_ref()
                        .filter(|i| i.muted.unwrap_or(false))
                        .map(|_| FakeMutation::SetAudioMuted(AudioScope::Input, false)),
                    "AirPods Pro" => Some(FakeMutation::SetDefaultAudioDevice(
                        AudioScope::Output,
                        "airpods-out".to_owned(),
                    )),
                    "MacBook Pro Speakers" => Some(FakeMutation::SetDefaultAudioDevice(
                        AudioScope::Output,
                        "builtin-out".to_owned(),
                    )),
                    "USB Studio Mic" if self.with_input && self.multi_input => Some(
                        FakeMutation::SetDefaultAudioDevice(AudioScope::Input, "usb-in".to_owned()),
                    ),
                    "Refresh AirPlay" => {
                        self.airplay = match self.fake.airplay_targets() {
                            Ok(targets) => AirplayModel::Loaded(targets),
                            Err(msg) => AirplayModel::Error(msg),
                        };
                        self.assert_panel_matches()?;
                        None
                    }
                    "Living Room"
                        if matches!(
                            &self.airplay,
                            AirplayModel::Loaded(ts) if ts.iter().any(|t| t.name == "Living Room")
                        ) =>
                    {
                        Some(FakeMutation::SelectAirPlay("Living Room".to_owned()))
                    }
                    _ => None,
                };
                if let Some(expected_mut) = expected {
                    if !mutations.contains(&expected_mut) {
                        return Err(Failure::assert(
                            "missing-audio-mutation",
                            format!(
                                "expected {expected_mut:?} for click {label:?}, got {mutations:?}"
                            ),
                        ));
                    }
                } else if !mutations.is_empty() {
                    return Err(Failure::assert(
                        "unexpected-audio-mutation",
                        format!("unexpected mutations for {label:?}: {mutations:?}"),
                    ));
                }
                Ok(res)
            }
            AudioAction::SetEnabled { enabled } => {
                self.enabled = enabled;
                if !enabled {
                    self.panel_open = false;
                    self.airplay = AirplayModel::Idle;
                }
                self.harness.reload_config(&shell_config_json(enabled))?;
                self.tick();
                self.assert_bar_matches()?;
                Ok(json!({ "enabled": enabled }))
            }
        }
    }
}

struct AudioHost;

impl Host for AudioHost {
    type App = AudioApp;
    type Action = AudioAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<AudioApp, Failure> {
        AudioApp::open()
    }

    fn act(
        &self,
        app: &mut AudioApp,
        action: AudioAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &AudioApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "enabled": app.enabled,
            "panelOpen": app.panel_open,
            "withInput": app.with_input,
            "multiInput": app.multi_input,
        }))
    }
}

pub struct GaryAudioTest;

impl Test for GaryAudioTest {
    type State = ();
    type Action = AudioAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "gary-audio".to_owned(),
            description: Some(
                "gary.audio menu bar item and panel: volume/mute, device switching, AirPlay load and select, enable/disable"
                    .to_owned(),
            ),
            max_steps: Some(15),
            bug: None,
            services: None,
            hosts: vec!["audio".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("audio", AudioHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<AudioAction>> {
        vec![
            Choice::exact(AudioAction::SetVolume {
                scope: AudioScope::Output,
                volume: 0.0,
            }),
            Choice::exact(AudioAction::SetVolume {
                scope: AudioScope::Output,
                volume: 0.25,
            })
            .weight(2),
            Choice::exact(AudioAction::SetVolume {
                scope: AudioScope::Output,
                volume: 0.85,
            })
            .weight(2),
            Choice::exact(AudioAction::SetMuted {
                scope: AudioScope::Output,
                muted: true,
            })
            .weight(2),
            Choice::exact(AudioAction::SetMuted {
                scope: AudioScope::Output,
                muted: false,
            })
            .weight(2),
            Choice::exact(AudioAction::SetMuted {
                scope: AudioScope::Input,
                muted: true,
            }),
            Choice::exact(AudioAction::SetMuted {
                scope: AudioScope::Input,
                muted: false,
            }),
            Choice::exact(AudioAction::ConfigureDevices {
                with_input: false,
                multi_input: false,
            }),
            Choice::exact(AudioAction::ConfigureDevices {
                with_input: true,
                multi_input: true,
            })
            .weight(2),
            Choice::exact(AudioAction::ConfigureDevices {
                with_input: true,
                multi_input: false,
            }),
            Choice::exact(AudioAction::SetAirplay {
                targets: vec![AirPlayTarget {
                    name: "Living Room".to_owned(),
                    selected: false,
                }],
                error: None,
            })
            .weight(2),
            Choice::exact(AudioAction::SetAirplay {
                targets: Vec::new(),
                error: None,
            }),
            Choice::exact(AudioAction::SetAirplay {
                targets: Vec::new(),
                error: Some("airplay unavailable".to_owned()),
            }),
            Choice::exact(AudioAction::ClickBar).weight(3),
            Choice::exact(AudioAction::ClickPanelControl {
                label: "Refresh AirPlay".to_owned(),
            })
            .weight(3),
            Choice::exact(AudioAction::ClickPanelControl {
                label: "Mute output".to_owned(),
            }),
            Choice::exact(AudioAction::ClickPanelControl {
                label: "Unmute output".to_owned(),
            }),
            Choice::exact(AudioAction::ClickPanelControl {
                label: "Mute input".to_owned(),
            }),
            Choice::exact(AudioAction::ClickPanelControl {
                label: "Unmute input".to_owned(),
            }),
            Choice::exact(AudioAction::ClickPanelControl {
                label: "AirPods Pro".to_owned(),
            }),
            Choice::exact(AudioAction::ClickPanelControl {
                label: "MacBook Pro Speakers".to_owned(),
            }),
            Choice::exact(AudioAction::ClickPanelControl {
                label: "USB Studio Mic".to_owned(),
            }),
            Choice::exact(AudioAction::ClickPanelControl {
                label: "Living Room".to_owned(),
            })
            .weight(2),
            Choice::exact(AudioAction::SetEnabled { enabled: false }),
            Choice::exact(AudioAction::SetEnabled { enabled: true }),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: AudioAction) -> Result<(), Failure> {
        w.send("audio", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<AudioApp>("audio");
        app.harness.check_plugin_invariants(AUDIO_ID, app.enabled)?;
        app.fake
            .check_invariants()
            .map_err(|v| Failure::assert("fake-invariants", v.to_string()))
    }
}
