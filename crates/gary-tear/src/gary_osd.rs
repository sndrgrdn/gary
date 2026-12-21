//! Synchronous zero-wait Tear model for the built-in `gary.osd` plugin.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gary_core::{Event, MountState};
use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{
    AudioScope, DisplayId, DisplayInfo, Instant, MediaKey, Modifiers, Platform, Rect, WallTime,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::plugin_harness::PluginHarness;
use crate::ui_check::{OSD_VIEWPORT, VisualOpts};

const OSD_ID: &str = "gary.osd";
const OSD_TARGET: &str = "gary.osd:osd";
const STEP: f32 = 1.0 / 16.0;
const FINE_STEP: f32 = STEP * 0.5;
const AUTO_HIDE_MS: u64 = 1400;

static MATRIX_CHECKED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum OsdAction {
    MediaKey {
        key: MediaKey,
        down: bool,
        fine: bool,
    },
    AdvanceHalfDelay,
    ExpireAutoHide,
    SetEnabled {
        enabled: bool,
    },
}

fn shell_config_json(enabled: bool) -> String {
    if enabled {
        format!(r#"{{ "enabled": ["{OSD_ID}"] }}"#)
    } else {
        r#"{ "enabled": [] }"#.to_owned()
    }
}

fn clamp_unit(v: f32) -> f32 {
    if !v.is_finite() || v <= 0.0 {
        0.0
    } else if v >= 1.0 {
        1.0
    } else {
        v
    }
}

fn pct_label(v: f32) -> String {
    format!("{}%", (clamp_unit(v) * 100.0).round() as u32)
}

pub struct OsdApp {
    harness: PluginHarness,
    fake: Arc<FakePlatform>,
    enabled: bool,
    showing: bool,
    auto_hide_deadline_ms: Option<u64>,
    volume: f32,
    muted: bool,
    brightness: f32,
}

impl OsdApp {
    fn open() -> Result<Self, Failure> {
        let fake = Arc::new(FakePlatform::new());
        let display = DisplayInfo {
            id: DisplayId::parse("cg-1").map_err(|e| Failure::assert("disp", e.to_string()))?,
            index: 0,
            frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
            band: 38.0,
            notch: None,
            refresh_rate: 120,
        };
        fake.set_displays(vec![display]);
        let initial_audio = fake.audio_snapshot();
        let initial_volume = initial_audio
            .output
            .as_ref()
            .and_then(|o| o.volume)
            .unwrap_or(0.0);
        let initial_muted = initial_audio
            .output
            .as_ref()
            .and_then(|o| o.muted)
            .unwrap_or(false);
        let initial_brightness = fake.get_brightness(None).unwrap_or(0.0);
        let platform: Arc<dyn Platform> = Arc::clone(&fake) as Arc<dyn Platform>;
        let harness =
            PluginHarness::boot("osd", &shell_config_json(true), platform, 4646, |_| Ok(()))?;
        let app = Self {
            harness,
            fake,
            enabled: true,
            showing: false,
            auto_hide_deadline_ms: None,
            volume: initial_volume,
            muted: initial_muted,
            brightness: initial_brightness,
        };
        if !MATRIX_CHECKED.load(Ordering::Relaxed) {
            Self::check_visual_matrix()?;
            MATRIX_CHECKED.store(true, Ordering::Relaxed);
        }
        Ok(app)
    }

    fn check_visual_matrix() -> Result<(), Failure> {
        let fake = Arc::new(FakePlatform::new());
        let display = DisplayInfo {
            id: DisplayId::parse("cg-1").map_err(|e| Failure::assert("disp", e.to_string()))?,
            index: 0,
            frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
            band: 38.0,
            notch: None,
            refresh_rate: 120,
        };
        fake.set_displays(vec![display]);
        let platform: Arc<dyn Platform> = Arc::clone(&fake) as Arc<dyn Platform>;
        let mut harness = PluginHarness::boot(
            "osd-matrix",
            &shell_config_json(true),
            platform,
            4647,
            |_| Ok(()),
        )?;
        let opts = VisualOpts::osd();
        let cases = [
            (MediaKey::VolumeUp, false, 0.0),
            (MediaKey::VolumeUp, false, 0.99),
            (MediaKey::Mute, false, 0.5),
            (MediaKey::BrightnessUp, true, 0.5),
        ];
        for (key, fine, vol) in cases {
            let _ = fake.set_audio_volume(AudioScope::Output, vol);
            let _ = fake.set_audio_muted(AudioScope::Output, false);
            let _ = fake.set_brightness(None, vol);
            harness.now_ms += 10;
            let now = harness.now();
            harness.driver_mut().dispatch(
                now,
                WallTime::EPOCH,
                Event::MediaKeyPressed {
                    key,
                    down: true,
                    repeat: false,
                    modifiers: if fine {
                        Modifiers::SHIFT.union(Modifiers::ALT)
                    } else {
                        Modifiers::NONE
                    },
                },
            );
            harness.check_surface_visuals(OSD_ID, "osd", OSD_VIEWPORT, &opts)?;
        }
        Ok(())
    }

    fn is_osd_mounted(&self) -> bool {
        self.harness
            .driver()
            .shell()
            .surfaces()
            .mounts()
            .iter()
            .any(|(k, state)| {
                k.plugin.as_str() == OSD_ID
                    && k.surface.as_str() == "osd"
                    && matches!(state, MountState::Mounted { .. })
            })
    }

    fn assert_osd_state(&mut self, expected_pct: Option<&str>) -> Result<(), Failure> {
        let mounted = self.is_osd_mounted();
        if mounted != self.showing {
            return Err(Failure::mismatch("osd-mounted", self.showing, mounted));
        }
        let actual_deadline = self.harness.driver().next_timer_deadline();
        if self.showing {
            let expected_deadline = self.auto_hide_deadline_ms.map(Instant::from_millis);
            if actual_deadline != expected_deadline {
                return Err(Failure::mismatch(
                    "osd-autohide-deadline",
                    format!("{expected_deadline:?}"),
                    format!("{actual_deadline:?}"),
                ));
            }
        } else if let Some(deadline) = actual_deadline {
            // `gary-core` keeps a 60s park-destroy timer in `armed_timers` after hiding a surface;
            // no short plugin auto-hide timer may remain armed while hidden.
            let min_park_deadline = Instant::from_millis(self.harness.now_ms + AUTO_HIDE_MS);
            if deadline <= min_park_deadline {
                return Err(Failure::assert(
                    "unexpected-autohide-deadline",
                    format!("unexpected short timer {deadline:?} while OSD is hidden"),
                ));
            }
        }
        if let Some(pct) = expected_pct
            && self.showing
        {
            let elements = self.harness.surface_elements(OSD_TARGET)?;
            let has_pct = elements
                .iter()
                .any(|el| el.get("text").and_then(Value::as_str) == Some(pct));
            if !has_pct {
                return Err(Failure::assert(
                    "missing-osd-pct",
                    format!("expected OSD label {pct:?} in {elements:?}"),
                ));
            }
        }
        Ok(())
    }

    fn assert_platform_state(&self) -> Result<(), Failure> {
        let snap = self.fake.audio_snapshot();
        let out = snap
            .output
            .as_ref()
            .ok_or_else(|| Failure::assert("missing-output", "fake audio output missing"))?;
        let actual_vol = out.volume.unwrap_or(0.0);
        if actual_vol.to_bits() != self.volume.to_bits() {
            return Err(Failure::mismatch("audio-volume", self.volume, actual_vol));
        }
        let actual_muted = out.muted.unwrap_or(false);
        if actual_muted != self.muted {
            return Err(Failure::mismatch("audio-muted", self.muted, actual_muted));
        }
        let actual_brightness = self.fake.get_brightness(None).unwrap_or(0.0);
        if actual_brightness.to_bits() != self.brightness.to_bits() {
            return Err(Failure::mismatch(
                "brightness",
                self.brightness,
                actual_brightness,
            ));
        }
        Ok(())
    }

    fn apply(&mut self, action: OsdAction) -> Result<Value, Failure> {
        match action {
            OsdAction::MediaKey { key, down, fine } => {
                let _ignored = self.fake.take_mutations();
                let modifiers = if fine {
                    Modifiers::SHIFT.union(Modifiers::ALT)
                } else {
                    Modifiers::NONE
                };
                self.harness.now_ms += 10;
                let now = self.harness.now();
                self.harness.driver_mut().dispatch(
                    now,
                    WallTime::EPOCH,
                    Event::MediaKeyPressed {
                        key,
                        down,
                        repeat: false,
                        modifiers,
                    },
                );
                let mutations = self.fake.take_mutations();
                let handled = self.enabled
                    && down
                    && matches!(
                        key,
                        MediaKey::VolumeUp
                            | MediaKey::VolumeDown
                            | MediaKey::Mute
                            | MediaKey::BrightnessUp
                            | MediaKey::BrightnessDown
                    );
                if !handled {
                    if !mutations.is_empty() {
                        return Err(Failure::assert(
                            "unexpected-osd-mutation",
                            format!(
                                "did not expect mutations for {key:?} down={down}: {mutations:?}"
                            ),
                        ));
                    }
                    self.assert_osd_state(None)?;
                    self.assert_platform_state()?;
                    return Ok(json!({ "handled": false }));
                }

                let step = if fine { FINE_STEP } else { STEP };
                let (expected_muts, expected_pct) = match key {
                    MediaKey::VolumeUp => {
                        let next = clamp_unit(self.volume + step);
                        let mut expected =
                            vec![FakeMutation::SetAudioVolume(AudioScope::Output, next)];
                        if self.muted {
                            expected.push(FakeMutation::SetAudioMuted(AudioScope::Output, false));
                            self.muted = false;
                        }
                        self.volume = next;
                        (expected, pct_label(next))
                    }
                    MediaKey::VolumeDown => {
                        let next = clamp_unit(self.volume - step);
                        self.volume = next;
                        (
                            vec![FakeMutation::SetAudioVolume(AudioScope::Output, next)],
                            pct_label(next),
                        )
                    }
                    MediaKey::Mute => {
                        let next_muted = !self.muted;
                        self.muted = next_muted;
                        (
                            vec![FakeMutation::SetAudioMuted(AudioScope::Output, next_muted)],
                            pct_label(self.volume),
                        )
                    }
                    MediaKey::BrightnessUp => {
                        let next = clamp_unit(self.brightness + step);
                        self.brightness = next;
                        (
                            vec![FakeMutation::SetBrightness(None, next)],
                            pct_label(next),
                        )
                    }
                    MediaKey::BrightnessDown => {
                        let next = clamp_unit(self.brightness - step);
                        self.brightness = next;
                        (
                            vec![FakeMutation::SetBrightness(None, next)],
                            pct_label(next),
                        )
                    }
                    MediaKey::Play
                    | MediaKey::Next
                    | MediaKey::Previous
                    | MediaKey::IlluminationUp
                    | MediaKey::IlluminationDown => {
                        return Err(Failure::assert(
                            "unreachable-handled-key",
                            format!("key {key:?} should not be handled"),
                        ));
                    }
                };
                if mutations != expected_muts {
                    return Err(Failure::mismatch(
                        "osd-mutations",
                        format!("{expected_muts:?}"),
                        format!("{mutations:?}"),
                    ));
                }
                self.showing = true;
                self.auto_hide_deadline_ms = Some(self.harness.now_ms + AUTO_HIDE_MS);
                self.assert_osd_state(Some(&expected_pct))?;
                self.assert_platform_state()?;
                Ok(json!({ "handled": true, "label": expected_pct }))
            }
            OsdAction::AdvanceHalfDelay => {
                let Some(deadline) = self.auto_hide_deadline_ms else {
                    self.assert_osd_state(None)?;
                    return Ok(json!({ "fired": 0 }));
                };
                let target = self
                    .harness
                    .now_ms
                    .saturating_add(AUTO_HIDE_MS / 2)
                    .min(deadline.saturating_sub(1));
                self.harness.now_ms = target;
                let now = self.harness.now();
                let fired = self
                    .harness
                    .driver_mut()
                    .fire_due_timers(now, WallTime::EPOCH);
                if fired != 0 {
                    return Err(Failure::mismatch("premature-autohide", 0, fired));
                }
                self.assert_osd_state(None)?;
                Ok(json!({ "fired": fired }))
            }
            OsdAction::ExpireAutoHide => {
                let Some(deadline) = self.auto_hide_deadline_ms else {
                    self.assert_osd_state(None)?;
                    return Ok(json!({ "fired": 0 }));
                };
                self.harness.now_ms = deadline;
                let now = self.harness.now();
                let fired = self
                    .harness
                    .driver_mut()
                    .fire_due_timers(now, WallTime::EPOCH);
                if fired != 1 {
                    return Err(Failure::mismatch("autohide-fired", 1, fired));
                }
                self.showing = false;
                self.auto_hide_deadline_ms = None;
                self.assert_osd_state(None)?;
                Ok(json!({ "fired": fired }))
            }
            OsdAction::SetEnabled { enabled } => {
                self.enabled = enabled;
                if !enabled {
                    self.showing = false;
                    self.auto_hide_deadline_ms = None;
                }
                self.harness.reload_config(&shell_config_json(enabled))?;
                self.assert_osd_state(None)?;
                self.assert_platform_state()?;
                Ok(json!({ "enabled": enabled }))
            }
        }
    }
}

struct OsdHost;

impl Host for OsdHost {
    type App = OsdApp;
    type Action = OsdAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<OsdApp, Failure> {
        OsdApp::open()
    }

    fn act(&self, app: &mut OsdApp, action: OsdAction, _ctx: &HostCtx) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &OsdApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "enabled": app.enabled,
            "showing": app.showing,
            "volume": app.volume,
            "muted": app.muted,
            "brightness": app.brightness,
        }))
    }
}

pub struct GaryOsdTest;

impl Test for GaryOsdTest {
    type State = ();
    type Action = OsdAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "gary-osd".to_owned(),
            description: Some(
                "gary.osd HUD/OSD plugin: media keys, fine stepping, mute/unmute, brightness, synchronous auto-hide timer reset and expiry, enable/disable"
                    .to_owned(),
            ),
            max_steps: Some(15),
            bug: None,
            services: None,
            hosts: vec!["osd".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("osd", OsdHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<OsdAction>> {
        vec![
            Choice::exact(OsdAction::MediaKey {
                key: MediaKey::VolumeUp,
                down: true,
                fine: false,
            })
            .weight(3),
            Choice::exact(OsdAction::MediaKey {
                key: MediaKey::VolumeUp,
                down: true,
                fine: true,
            })
            .weight(2),
            Choice::exact(OsdAction::MediaKey {
                key: MediaKey::VolumeDown,
                down: true,
                fine: false,
            })
            .weight(3),
            Choice::exact(OsdAction::MediaKey {
                key: MediaKey::VolumeDown,
                down: true,
                fine: true,
            }),
            Choice::exact(OsdAction::MediaKey {
                key: MediaKey::Mute,
                down: true,
                fine: false,
            })
            .weight(2),
            Choice::exact(OsdAction::MediaKey {
                key: MediaKey::BrightnessUp,
                down: true,
                fine: false,
            })
            .weight(3),
            Choice::exact(OsdAction::MediaKey {
                key: MediaKey::BrightnessUp,
                down: true,
                fine: true,
            }),
            Choice::exact(OsdAction::MediaKey {
                key: MediaKey::BrightnessDown,
                down: true,
                fine: false,
            })
            .weight(2),
            Choice::exact(OsdAction::MediaKey {
                key: MediaKey::VolumeUp,
                down: false,
                fine: false,
            }),
            Choice::exact(OsdAction::MediaKey {
                key: MediaKey::Play,
                down: true,
                fine: false,
            }),
            Choice::exact(OsdAction::AdvanceHalfDelay).weight(2),
            Choice::exact(OsdAction::ExpireAutoHide).weight(3),
            Choice::exact(OsdAction::SetEnabled { enabled: false }),
            Choice::exact(OsdAction::SetEnabled { enabled: true }),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: OsdAction) -> Result<(), Failure> {
        w.send("osd", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<OsdApp>("osd");
        app.harness.check_plugin_invariants(OSD_ID, app.enabled)?;
        app.fake
            .check_invariants()
            .map_err(|v| Failure::assert("fake-invariants", v.to_string()))
    }
}
