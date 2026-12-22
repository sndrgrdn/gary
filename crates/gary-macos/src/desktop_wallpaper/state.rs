#![forbid(unsafe_code)]

//! Pure deterministic state machine for the hybrid virtual desktop wallpaper layer.

use std::collections::BTreeMap;

use gary_types::{InvariantViolation, ensure};

/// Maximum decoded pixel side for virtual desktop wallpaper backing `CGImage`s.
pub const MAX_BACKDROP_DECODE_SIDE_PX: u32 = 3456;

/// Settle grace after `NativeSyncFinished` before closing virtual desktop windows (`WallpaperAgent` crossfade).
pub const VIRTUAL_RELEASE_GRACE_MS: u64 = 1500;

/// Active screen geometry keyed by CoreGraphics display ID.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenFrame {
    pub id: u32,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Phase of the virtual desktop wallpaper layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WallpaperPhase {
    Idle,
    Decoding {
        generation: u64,
        path: String,
        displayed: Option<String>,
    },
    Transitioning {
        path: String,
        pending_native_gen: Option<u64>,
    },
    Releasing {
        path: String,
        release_token: u64,
    },
    Dormant {
        path: String,
    },
}

/// Inputs driving [`DesktopWallpaperMachine::step`].
#[derive(Clone, Debug, PartialEq)]
pub enum WallpaperEvent {
    RequestSet { path: String },
    DecodeFinished { generation: u64, path: String },
    DecodeFailed { generation: u64 },
    NativeSyncFinished { generation: u64 },
    ReleaseTimerFired { token: u64, intro_idle: bool },
    IntroStarted,
    IntroEnded,
    ScreensChanged { screens: Vec<ScreenFrame> },
}

/// Data-only effects emitted by [`DesktopWallpaperMachine::step`].
#[derive(Clone, Debug, PartialEq)]
pub enum WallpaperEffect {
    StartDecode {
        generation: u64,
        path: String,
        max_side_px: u32,
    },
    ApplyLayerAllScreens {
        path: String,
    },
    ScheduleNativeSync {
        generation: u64,
        path: String,
    },
    ScheduleRelease {
        token: u64,
    },
    EnsureVirtualLayer {
        path: String,
    },
    ReleaseVirtualLayer,
    ReconcileWindows {
        screens: Vec<ScreenFrame>,
    },
}

/// Explicit state machine coordinating async image decoding, layer swaps, display hotplug,
/// coalesced native Lock-Screen wallpaper sync, and auto-release to zero idle window memory.
#[derive(Clone, Debug, PartialEq)]
pub struct DesktopWallpaperMachine {
    phase: WallpaperPhase,
    next_gen: u64,
    screens: BTreeMap<u32, ScreenFrame>,
}

impl Default for DesktopWallpaperMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl DesktopWallpaperMachine {
    /// Creates an idle wallpaper controller with no screens yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            phase: WallpaperPhase::Idle,
            next_gen: 1,
            screens: BTreeMap::new(),
        }
    }

    /// Returns the current phase.
    #[must_use]
    pub const fn phase(&self) -> &WallpaperPhase {
        &self.phase
    }

    /// Returns the committed wallpaper path whether virtual windows are live or dormant.
    #[must_use]
    pub fn active_path(&self) -> Option<&str> {
        match &self.phase {
            WallpaperPhase::Idle => None,
            WallpaperPhase::Decoding { displayed, .. } => displayed.as_deref(),
            WallpaperPhase::Transitioning { path, .. }
            | WallpaperPhase::Releasing { path, .. }
            | WallpaperPhase::Dormant { path } => Some(path.as_str()),
        }
    }

    /// Returns `true` when the virtual desktop `NSWindow` layer is active.
    #[must_use]
    pub const fn is_virtual_live(&self) -> bool {
        matches!(
            self.phase,
            WallpaperPhase::Decoding { .. }
                | WallpaperPhase::Transitioning { .. }
                | WallpaperPhase::Releasing { .. }
        )
    }

    /// Returns the currently tracked display geometries ordered by display ID.
    #[must_use]
    pub fn screens(&self) -> Vec<ScreenFrame> {
        self.screens.values().copied().collect()
    }

    fn alloc_token(&mut self) -> u64 {
        let token = self.next_gen;
        self.next_gen = self.next_gen.saturating_add(1);
        token
    }

    /// Total, exhaustive transition returning data-only effects.
    pub fn step(&mut self, event: WallpaperEvent) -> Vec<WallpaperEffect> {
        match event {
            WallpaperEvent::RequestSet { path } => {
                if path.is_empty() {
                    return Vec::new();
                }
                let displayed = match &self.phase {
                    WallpaperPhase::Idle => None,
                    WallpaperPhase::Decoding { displayed, .. } => displayed.clone(),
                    WallpaperPhase::Transitioning { path, .. }
                    | WallpaperPhase::Releasing { path, .. }
                    | WallpaperPhase::Dormant { path } => Some(path.clone()),
                };
                let generation = self.alloc_token();
                self.phase = WallpaperPhase::Decoding {
                    generation,
                    path: path.clone(),
                    displayed,
                };
                vec![WallpaperEffect::StartDecode {
                    generation,
                    path,
                    max_side_px: MAX_BACKDROP_DECODE_SIDE_PX,
                }]
            }
            WallpaperEvent::DecodeFinished { generation, path } => match &self.phase {
                WallpaperPhase::Decoding {
                    generation: active_gen,
                    ..
                } if *active_gen == generation => {
                    self.phase = WallpaperPhase::Transitioning {
                        path: path.clone(),
                        pending_native_gen: Some(generation),
                    };
                    vec![
                        WallpaperEffect::ApplyLayerAllScreens { path: path.clone() },
                        WallpaperEffect::ScheduleNativeSync { generation, path },
                    ]
                }
                WallpaperPhase::Idle
                | WallpaperPhase::Decoding { .. }
                | WallpaperPhase::Transitioning { .. }
                | WallpaperPhase::Releasing { .. }
                | WallpaperPhase::Dormant { .. } => Vec::new(),
            },
            WallpaperEvent::DecodeFailed { generation } => match &self.phase {
                WallpaperPhase::Decoding {
                    generation: active_gen,
                    displayed,
                    ..
                } if *active_gen == generation => match displayed.clone() {
                    Some(prev) => {
                        let token = self.alloc_token();
                        self.phase = WallpaperPhase::Releasing {
                            path: prev,
                            release_token: token,
                        };
                        vec![WallpaperEffect::ScheduleRelease { token }]
                    }
                    None => {
                        self.phase = WallpaperPhase::Idle;
                        Vec::new()
                    }
                },
                WallpaperPhase::Idle
                | WallpaperPhase::Decoding { .. }
                | WallpaperPhase::Transitioning { .. }
                | WallpaperPhase::Releasing { .. }
                | WallpaperPhase::Dormant { .. } => Vec::new(),
            },
            WallpaperEvent::NativeSyncFinished { generation } => match &self.phase {
                WallpaperPhase::Transitioning {
                    path,
                    pending_native_gen,
                } if *pending_native_gen == Some(generation) => {
                    let path = path.clone();
                    let token = self.alloc_token();
                    self.phase = WallpaperPhase::Releasing {
                        path,
                        release_token: token,
                    };
                    vec![WallpaperEffect::ScheduleRelease { token }]
                }
                WallpaperPhase::Idle
                | WallpaperPhase::Decoding { .. }
                | WallpaperPhase::Transitioning { .. }
                | WallpaperPhase::Releasing { .. }
                | WallpaperPhase::Dormant { .. } => Vec::new(),
            },
            WallpaperEvent::ReleaseTimerFired { token, intro_idle } => match &self.phase {
                WallpaperPhase::Releasing {
                    path,
                    release_token,
                } if *release_token == token => {
                    let path = path.clone();
                    if intro_idle {
                        self.phase = WallpaperPhase::Dormant { path };
                        vec![WallpaperEffect::ReleaseVirtualLayer]
                    } else {
                        self.phase = WallpaperPhase::Transitioning {
                            path,
                            pending_native_gen: None,
                        };
                        Vec::new()
                    }
                }
                WallpaperPhase::Idle
                | WallpaperPhase::Decoding { .. }
                | WallpaperPhase::Transitioning { .. }
                | WallpaperPhase::Releasing { .. }
                | WallpaperPhase::Dormant { .. } => Vec::new(),
            },
            WallpaperEvent::IntroStarted => match &self.phase {
                WallpaperPhase::Dormant { path } => {
                    let path = path.clone();
                    self.phase = WallpaperPhase::Transitioning {
                        path: path.clone(),
                        pending_native_gen: None,
                    };
                    vec![WallpaperEffect::EnsureVirtualLayer { path }]
                }
                WallpaperPhase::Releasing { path, .. } => {
                    let path = path.clone();
                    self.phase = WallpaperPhase::Transitioning {
                        path,
                        pending_native_gen: None,
                    };
                    Vec::new()
                }
                WallpaperPhase::Idle
                | WallpaperPhase::Decoding { .. }
                | WallpaperPhase::Transitioning { .. } => Vec::new(),
            },
            WallpaperEvent::IntroEnded => match &self.phase {
                WallpaperPhase::Transitioning {
                    path,
                    pending_native_gen: None,
                } => {
                    let path = path.clone();
                    let token = self.alloc_token();
                    self.phase = WallpaperPhase::Releasing {
                        path,
                        release_token: token,
                    };
                    vec![WallpaperEffect::ScheduleRelease { token }]
                }
                WallpaperPhase::Idle
                | WallpaperPhase::Decoding { .. }
                | WallpaperPhase::Transitioning {
                    pending_native_gen: Some(_),
                    ..
                }
                | WallpaperPhase::Releasing { .. }
                | WallpaperPhase::Dormant { .. } => Vec::new(),
            },
            WallpaperEvent::ScreensChanged { screens } => {
                let mut next_map = BTreeMap::new();
                for s in screens {
                    if s.x.is_finite()
                        && s.y.is_finite()
                        && s.w.is_finite()
                        && s.h.is_finite()
                        && s.w > 0.0
                        && s.h > 0.0
                    {
                        next_map.insert(s.id, s);
                    }
                }
                if next_map == self.screens {
                    return Vec::new();
                }
                self.screens = next_map;
                if self.is_virtual_live() {
                    vec![WallpaperEffect::ReconcileWindows {
                        screens: self.screens.values().copied().collect(),
                    }]
                } else {
                    Vec::new()
                }
            }
        }
    }

    /// Checks structural invariants across phase, generation counters, and screen bounds.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(self.next_gen >= 1, "DesktopWallpaperMachine", || {
            "next_gen must be >= 1".to_owned()
        })?;
        for s in self.screens.values() {
            ensure(
                s.x.is_finite()
                    && s.y.is_finite()
                    && s.w.is_finite()
                    && s.h.is_finite()
                    && s.w > 0.0
                    && s.h > 0.0,
                "DesktopWallpaperMachine",
                || format!("invalid screen frame {s:?}"),
            )?;
        }
        match &self.phase {
            WallpaperPhase::Idle => Ok(()),
            WallpaperPhase::Decoding {
                generation,
                path,
                displayed,
            } => {
                ensure(
                    *generation > 0 && *generation < self.next_gen,
                    "DesktopWallpaperMachine",
                    || {
                        format!(
                            "decoding generation {generation} out of range 1..{}",
                            self.next_gen
                        )
                    },
                )?;
                ensure(!path.is_empty(), "DesktopWallpaperMachine", || {
                    "decoding path is empty".to_owned()
                })?;
                if let Some(prev) = displayed {
                    ensure(!prev.is_empty(), "DesktopWallpaperMachine", || {
                        "displayed rollback path is empty".to_owned()
                    })?;
                }
                Ok(())
            }
            WallpaperPhase::Transitioning {
                path,
                pending_native_gen,
            } => {
                ensure(!path.is_empty(), "DesktopWallpaperMachine", || {
                    "transitioning path is empty".to_owned()
                })?;
                if let Some(g) = pending_native_gen {
                    ensure(
                        *g > 0 && *g < self.next_gen,
                        "DesktopWallpaperMachine",
                        || format!("pending_native_gen {g} out of range 1..{}", self.next_gen),
                    )?;
                }
                Ok(())
            }
            WallpaperPhase::Releasing {
                path,
                release_token,
            } => {
                ensure(!path.is_empty(), "DesktopWallpaperMachine", || {
                    "releasing path is empty".to_owned()
                })?;
                ensure(
                    *release_token > 0 && *release_token < self.next_gen,
                    "DesktopWallpaperMachine",
                    || {
                        format!(
                            "release_token {release_token} out of range 1..{}",
                            self.next_gen
                        )
                    },
                )?;
                Ok(())
            }
            WallpaperPhase::Dormant { path } => {
                ensure(!path.is_empty(), "DesktopWallpaperMachine", || {
                    "dormant path is empty".to_owned()
                })?;
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    fn path_from_idx(idx: u8) -> String {
        format!("/tmp/wall-{idx}.webp")
    }

    #[tear_pbt::test]
    fn rapid_requests_coalesce_and_reject_stale_decodes() {
        property(gens::u8_range(1..=10), |_cx, first_idx| {
            let mut m = DesktopWallpaperMachine::new();
            let p1 = path_from_idx(first_idx);
            let p2 = path_from_idx(first_idx.wrapping_add(1));

            let fx1 = m.step(WallpaperEvent::RequestSet { path: p1.clone() });
            prop_assert_eq!(m.check_invariants(), Ok(()));
            let Some(WallpaperEffect::StartDecode { generation: g1, .. }) = fx1.first() else {
                prop_assert!(false);
                return;
            };
            let g1 = *g1;

            let fx2 = m.step(WallpaperEvent::RequestSet { path: p2.clone() });
            prop_assert_eq!(m.check_invariants(), Ok(()));
            let Some(WallpaperEffect::StartDecode { generation: g2, .. }) = fx2.first() else {
                prop_assert!(false);
                return;
            };
            let g2 = *g2;
            prop_assert!(g2 > g1);

            let stale = m.step(WallpaperEvent::DecodeFinished {
                generation: g1,
                path: p1,
            });
            prop_assert!(stale.is_empty());
            prop_assert_eq!(m.active_path(), None);

            let ok = m.step(WallpaperEvent::DecodeFinished {
                generation: g2,
                path: p2.clone(),
            });
            prop_assert_eq!(
                ok,
                vec![
                    WallpaperEffect::ApplyLayerAllScreens { path: p2.clone() },
                    WallpaperEffect::ScheduleNativeSync {
                        generation: g2,
                        path: p2.clone(),
                    },
                ]
            );
            prop_assert_eq!(m.active_path(), Some(p2.as_str()));
            prop_assert!(m.is_virtual_live());
            prop_assert_eq!(m.check_invariants(), Ok(()));
        })
        .check();
    }

    #[tear_pbt::test]
    fn decode_failure_rolls_back_and_schedules_release() {
        property(gens::u8_range(1..=20), |_cx, seed| {
            let mut m = DesktopWallpaperMachine::new();
            let p1 = path_from_idx(seed);
            let p2 = path_from_idx(seed.wrapping_add(1));

            let fx1 = m.step(WallpaperEvent::RequestSet { path: p1.clone() });
            let Some(WallpaperEffect::StartDecode { generation: g1, .. }) = fx1.first() else {
                prop_assert!(false);
                return;
            };
            let g1 = *g1;
            let _ = m.step(WallpaperEvent::DecodeFinished {
                generation: g1,
                path: p1.clone(),
            });
            let fx2 = m.step(WallpaperEvent::RequestSet { path: p2 });
            let Some(WallpaperEffect::StartDecode { generation: g2, .. }) = fx2.first() else {
                prop_assert!(false);
                return;
            };
            let g2 = *g2;

            let fail_fx = m.step(WallpaperEvent::DecodeFailed { generation: g2 });
            prop_assert_eq!(fail_fx.len(), 1);
            prop_assert!(matches!(
                fail_fx[0],
                WallpaperEffect::ScheduleRelease { .. }
            ));
            prop_assert_eq!(m.active_path(), Some(p1.as_str()));
            prop_assert!(matches!(m.phase(), WallpaperPhase::Releasing { .. }));
            prop_assert_eq!(m.check_invariants(), Ok(()));
        })
        .check();
    }

    #[tear_pbt::test]
    fn auto_release_defers_for_intro_and_reopens_from_dormant() {
        property(gens::u8_range(1..=12), |_cx, seed| {
            let mut m = DesktopWallpaperMachine::new();
            let p1 = path_from_idx(seed);
            let s1 = ScreenFrame {
                id: 1,
                x: 0.0,
                y: 0.0,
                w: 1728.0,
                h: 1117.0,
            };
            let fx = m.step(WallpaperEvent::RequestSet { path: p1.clone() });
            let Some(WallpaperEffect::StartDecode { generation: g1, .. }) = fx.first() else {
                prop_assert!(false);
                return;
            };
            let g1 = *g1;
            let _ = m.step(WallpaperEvent::DecodeFinished {
                generation: g1,
                path: p1.clone(),
            });
            let rel_fx = m.step(WallpaperEvent::NativeSyncFinished { generation: g1 });
            let Some(WallpaperEffect::ScheduleRelease { token: t1 }) = rel_fx.first() else {
                prop_assert!(false);
                return;
            };
            let t1 = *t1;

            // Active intro defers release until IntroEnded.
            let deferred = m.step(WallpaperEvent::ReleaseTimerFired {
                token: t1,
                intro_idle: false,
            });
            prop_assert!(deferred.is_empty());
            prop_assert!(m.is_virtual_live());
            let end_fx = m.step(WallpaperEvent::IntroEnded);
            let Some(WallpaperEffect::ScheduleRelease { token: t2 }) = end_fx.first() else {
                prop_assert!(false);
                return;
            };
            let t2 = *t2;
            prop_assert!(t2 > t1);

            // Stale timer token ignored.
            prop_assert!(
                m.step(WallpaperEvent::ReleaseTimerFired {
                    token: t1,
                    intro_idle: true,
                })
                .is_empty()
            );

            // Matching timer releases virtual layer to Dormant while keeping active_path.
            prop_assert_eq!(
                m.step(WallpaperEvent::ReleaseTimerFired {
                    token: t2,
                    intro_idle: true,
                }),
                vec![WallpaperEffect::ReleaseVirtualLayer]
            );
            prop_assert_eq!(m.phase(), &WallpaperPhase::Dormant { path: p1.clone() });
            prop_assert_eq!(m.active_path(), Some(p1.as_str()));
            prop_assert!(!m.is_virtual_live());

            // ScreensChanged updates tracked screens without recreating windows while Dormant.
            prop_assert!(
                m.step(WallpaperEvent::ScreensChanged { screens: vec![s1] })
                    .is_empty()
            );
            prop_assert_eq!(m.screens(), vec![s1]);

            // IntroStarted re-materializes the virtual layer on demand.
            prop_assert_eq!(
                m.step(WallpaperEvent::IntroStarted),
                vec![WallpaperEffect::EnsureVirtualLayer { path: p1 }]
            );
            prop_assert!(m.is_virtual_live());
            prop_assert_eq!(m.check_invariants(), Ok(()));
        })
        .check();
    }

    #[tear_pbt::test]
    fn screens_hotplug_deduplicates_and_filters_invalid_frames() {
        let s1 = ScreenFrame {
            id: 1,
            x: 0.0,
            y: 0.0,
            w: 1728.0,
            h: 1117.0,
        };
        let s2 = ScreenFrame {
            id: 2,
            x: 1728.0,
            y: 0.0,
            w: 2560.0,
            h: 1440.0,
        };
        let bad = ScreenFrame {
            id: 3,
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: f64::NAN,
        };
        property(gens::bool(), |_cx, include_s2| {
            let mut m = DesktopWallpaperMachine::new();
            let _ = m.step(WallpaperEvent::RequestSet {
                path: path_from_idx(1),
            });
            let mut initial = vec![s1, bad];
            if include_s2 {
                initial.push(s2);
            }
            let fx = m.step(WallpaperEvent::ScreensChanged {
                screens: initial.clone(),
            });
            prop_assert_eq!(fx.len(), 1);
            prop_assert_eq!(m.screens().len(), if include_s2 { 2 } else { 1 });
            let dup = m.step(WallpaperEvent::ScreensChanged { screens: initial });
            prop_assert!(dup.is_empty());
            let resized = ScreenFrame { w: 1512.0, ..s1 };
            let fx_r = m.step(WallpaperEvent::ScreensChanged {
                screens: vec![resized],
            });
            prop_assert_eq!(
                fx_r,
                vec![WallpaperEffect::ReconcileWindows {
                    screens: vec![resized],
                }]
            );
            prop_assert_eq!(m.check_invariants(), Ok(()));
        })
        .check();
    }
}
