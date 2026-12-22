#![forbid(unsafe_code)]

//! Pure deterministic state machine for the hybrid virtual desktop wallpaper layer.

use std::collections::BTreeMap;

use gary_types::{InvariantViolation, ensure};

/// Maximum decoded pixel side for virtual desktop wallpaper backing `CGImage`s.
pub const MAX_BACKDROP_DECODE_SIDE_PX: u32 = 3456;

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
    Displayed {
        path: String,
        pending_native_gen: Option<u64>,
    },
}

/// Inputs driving [`DesktopWallpaperMachine::step`].
#[derive(Clone, Debug, PartialEq)]
pub enum WallpaperEvent {
    RequestSet { path: String },
    DecodeFinished { generation: u64, path: String },
    DecodeFailed { generation: u64 },
    NativeSyncFinished { generation: u64 },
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
    ReconcileWindows {
        screens: Vec<ScreenFrame>,
    },
}

/// Explicit state machine coordinating async image decoding, layer swaps, display hotplug,
/// and coalesced native Lock-Screen wallpaper sync.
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

    /// Returns the wallpaper path currently displayed on the virtual layer, if any.
    #[must_use]
    pub fn active_path(&self) -> Option<&str> {
        match &self.phase {
            WallpaperPhase::Idle => None,
            WallpaperPhase::Decoding { displayed, .. } => displayed.as_deref(),
            WallpaperPhase::Displayed { path, .. } => Some(path.as_str()),
        }
    }

    /// Returns the currently tracked display geometries ordered by display ID.
    #[must_use]
    pub fn screens(&self) -> Vec<ScreenFrame> {
        self.screens.values().copied().collect()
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
                    WallpaperPhase::Displayed { path, .. } => Some(path.clone()),
                };
                let generation = self.next_gen;
                self.next_gen = self.next_gen.saturating_add(1);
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
                    self.phase = WallpaperPhase::Displayed {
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
                | WallpaperPhase::Displayed { .. } => Vec::new(),
            },
            WallpaperEvent::DecodeFailed { generation } => match &self.phase {
                WallpaperPhase::Decoding {
                    generation: active_gen,
                    displayed,
                    ..
                } if *active_gen == generation => {
                    self.phase = match displayed.clone() {
                        Some(prev) => WallpaperPhase::Displayed {
                            path: prev,
                            pending_native_gen: None,
                        },
                        None => WallpaperPhase::Idle,
                    };
                    Vec::new()
                }
                WallpaperPhase::Idle
                | WallpaperPhase::Decoding { .. }
                | WallpaperPhase::Displayed { .. } => Vec::new(),
            },
            WallpaperEvent::NativeSyncFinished { generation } => {
                if let WallpaperPhase::Displayed {
                    pending_native_gen, ..
                } = &mut self.phase
                    && *pending_native_gen == Some(generation)
                {
                    *pending_native_gen = None;
                }
                Vec::new()
            }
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
                vec![WallpaperEffect::ReconcileWindows {
                    screens: self.screens.values().copied().collect(),
                }]
            }
        }
    }

    /// Checks structural invariants across phase, generation counters, and screen bounds.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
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
            WallpaperPhase::Displayed {
                path,
                pending_native_gen,
            } => {
                ensure(!path.is_empty(), "DesktopWallpaperMachine", || {
                    "displayed path is empty".to_owned()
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
            prop_assert_eq!(m.check_invariants(), Ok(()));
        })
        .check();
    }

    #[tear_pbt::test]
    fn decode_failure_rolls_back_to_previous_displayed_wallpaper() {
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
            prop_assert_eq!(m.active_path(), Some(p1.as_str()));

            let fx2 = m.step(WallpaperEvent::RequestSet { path: p2 });
            let Some(WallpaperEffect::StartDecode { generation: g2, .. }) = fx2.first() else {
                prop_assert!(false);
                return;
            };
            let g2 = *g2;
            prop_assert_eq!(m.active_path(), Some(p1.as_str()));

            let fail_fx = m.step(WallpaperEvent::DecodeFailed { generation: g2 });
            prop_assert!(fail_fx.is_empty());
            prop_assert_eq!(m.active_path(), Some(p1.as_str()));
            prop_assert_eq!(
                m.phase(),
                &WallpaperPhase::Displayed {
                    path: p1,
                    pending_native_gen: None,
                }
            );
            prop_assert_eq!(m.check_invariants(), Ok(()));
        })
        .check();
    }

    #[tear_pbt::test]
    fn native_sync_ignores_stale_gen_and_clears_matching_gen() {
        property(gens::u8_range(1..=8), |_cx, n| {
            let mut m = DesktopWallpaperMachine::new();
            let p1 = path_from_idx(n);
            let p2 = path_from_idx(n + 1);
            let fx1 = m.step(WallpaperEvent::RequestSet { path: p1.clone() });
            let Some(WallpaperEffect::StartDecode { generation: g1, .. }) = fx1.first() else {
                prop_assert!(false);
                return;
            };
            let g1 = *g1;
            let _ = m.step(WallpaperEvent::DecodeFinished {
                generation: g1,
                path: p1,
            });
            let fx2 = m.step(WallpaperEvent::RequestSet { path: p2.clone() });
            let Some(WallpaperEffect::StartDecode { generation: g2, .. }) = fx2.first() else {
                prop_assert!(false);
                return;
            };
            let g2 = *g2;
            let _ = m.step(WallpaperEvent::DecodeFinished {
                generation: g2,
                path: p2.clone(),
            });
            let _ = m.step(WallpaperEvent::NativeSyncFinished { generation: g1 });
            prop_assert_eq!(
                m.phase(),
                &WallpaperPhase::Displayed {
                    path: p2.clone(),
                    pending_native_gen: Some(g2),
                }
            );
            let _ = m.step(WallpaperEvent::NativeSyncFinished { generation: g2 });
            prop_assert_eq!(
                m.phase(),
                &WallpaperPhase::Displayed {
                    path: p2,
                    pending_native_gen: None,
                }
            );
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
