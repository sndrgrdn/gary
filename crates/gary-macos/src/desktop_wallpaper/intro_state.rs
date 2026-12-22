#![forbid(unsafe_code)]

//! Pure deterministic state machine and path parser for lazy intro `.mp4` wallpaper playback.

use std::path::{Path, PathBuf};

use gary_types::{InvariantViolation, ensure};

/// Phase of one-shot muted intro `.mp4` playback over the static virtual desktop wallpaper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IntroPhase {
    Idle,
    Fetching {
        generation: u64,
        wallpaper_path: String,
    },
    Playing {
        generation: u64,
        intro_path: String,
    },
}

/// Events driving [`IntroPlaybackMachine::step`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IntroEvent {
    TriggerIntro { wallpaper_path: String },
    FetchReady { generation: u64, intro_path: String },
    FetchUnavailable { generation: u64 },
    PlaybackEnded { generation: u64 },
    Cancel,
}

/// Data-only effects emitted by [`IntroPlaybackMachine::step`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IntroEffect {
    StartFetch {
        generation: u64,
        wallpaper_path: String,
    },
    StartPlayback {
        generation: u64,
        intro_path: String,
    },
    StopPlayback,
}

/// Explicit state machine correlating lazy intro `.mp4` fetches and `AVPlayerLayer` playback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntroPlaybackMachine {
    phase: IntroPhase,
    next_gen: u64,
    last_wallpaper_path: Option<String>,
}

impl Default for IntroPlaybackMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl IntroPlaybackMachine {
    /// Creates an idle intro playback controller.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            phase: IntroPhase::Idle,
            next_gen: 1,
            last_wallpaper_path: None,
        }
    }

    /// Returns the current playback phase.
    #[must_use]
    pub const fn phase(&self) -> &IntroPhase {
        &self.phase
    }

    /// Returns the most recently triggered wallpaper path, if any.
    #[must_use]
    pub fn last_wallpaper_path(&self) -> Option<&str> {
        self.last_wallpaper_path.as_deref()
    }

    /// Total, exhaustive transition returning data-only effects.
    pub fn step(&mut self, event: IntroEvent) -> Vec<IntroEffect> {
        match event {
            IntroEvent::TriggerIntro { wallpaper_path } => {
                if wallpaper_path.is_empty() {
                    return Vec::new();
                }
                let mut effects = Vec::new();
                if matches!(self.phase, IntroPhase::Playing { .. }) {
                    effects.push(IntroEffect::StopPlayback);
                }
                let generation = self.next_gen;
                self.next_gen = self.next_gen.saturating_add(1);
                self.last_wallpaper_path = Some(wallpaper_path.clone());
                self.phase = IntroPhase::Fetching {
                    generation,
                    wallpaper_path: wallpaper_path.clone(),
                };
                effects.push(IntroEffect::StartFetch {
                    generation,
                    wallpaper_path,
                });
                effects
            }
            IntroEvent::FetchReady {
                generation,
                intro_path,
            } => match &self.phase {
                IntroPhase::Fetching {
                    generation: active_gen,
                    ..
                } if *active_gen == generation => {
                    if intro_path.is_empty() {
                        self.phase = IntroPhase::Idle;
                        return Vec::new();
                    }
                    self.phase = IntroPhase::Playing {
                        generation,
                        intro_path: intro_path.clone(),
                    };
                    vec![IntroEffect::StartPlayback {
                        generation,
                        intro_path,
                    }]
                }
                IntroPhase::Idle | IntroPhase::Fetching { .. } | IntroPhase::Playing { .. } => {
                    Vec::new()
                }
            },
            IntroEvent::FetchUnavailable { generation } => match &self.phase {
                IntroPhase::Fetching {
                    generation: active_gen,
                    ..
                } if *active_gen == generation => {
                    self.phase = IntroPhase::Idle;
                    Vec::new()
                }
                IntroPhase::Idle | IntroPhase::Fetching { .. } | IntroPhase::Playing { .. } => {
                    Vec::new()
                }
            },
            IntroEvent::PlaybackEnded { generation } => match &self.phase {
                IntroPhase::Playing {
                    generation: active_gen,
                    ..
                } if *active_gen == generation => {
                    self.phase = IntroPhase::Idle;
                    vec![IntroEffect::StopPlayback]
                }
                IntroPhase::Idle | IntroPhase::Fetching { .. } | IntroPhase::Playing { .. } => {
                    Vec::new()
                }
            },
            IntroEvent::Cancel => {
                let was_playing = matches!(self.phase, IntroPhase::Playing { .. });
                self.phase = IntroPhase::Idle;
                if was_playing {
                    vec![IntroEffect::StopPlayback]
                } else {
                    Vec::new()
                }
            }
        }
    }

    /// Checks structural invariants on phase, generation bounds, and non-empty paths.
    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        if let Some(p) = &self.last_wallpaper_path {
            ensure(!p.is_empty(), "IntroPlaybackMachine", || {
                "last_wallpaper_path is empty".to_owned()
            })?;
        }
        match &self.phase {
            IntroPhase::Idle => Ok(()),
            IntroPhase::Fetching {
                generation,
                wallpaper_path,
            } => {
                ensure(
                    *generation > 0 && *generation < self.next_gen,
                    "IntroPlaybackMachine",
                    || {
                        format!(
                            "fetching generation {generation} out of range 1..{}",
                            self.next_gen
                        )
                    },
                )?;
                ensure(!wallpaper_path.is_empty(), "IntroPlaybackMachine", || {
                    "fetching wallpaper_path is empty".to_owned()
                })
            }
            IntroPhase::Playing {
                generation,
                intro_path,
            } => {
                ensure(
                    *generation > 0 && *generation < self.next_gen,
                    "IntroPlaybackMachine",
                    || {
                        format!(
                            "playing generation {generation} out of range 1..{}",
                            self.next_gen
                        )
                    },
                )?;
                ensure(!intro_path.is_empty(), "IntroPlaybackMachine", || {
                    "playing intro_path is empty".to_owned()
                })
            }
        }
    }
}

fn is_safe_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg != "."
        && seg != ".."
        && !seg.contains('/')
        && !seg.contains('\\')
        && !seg.contains('\0')
}

/// Parses `<theme_dir>/backgrounds/<stem>.<ext>` into `(theme_dir, theme_id, stem)`.
#[must_use]
pub fn intro_lookup_parts(wallpaper_path: &str) -> Option<(PathBuf, String, String)> {
    let path = Path::new(wallpaper_path);
    if !path.is_absolute() {
        return None;
    }
    let stem = path.file_stem()?.to_str()?.to_owned();
    let bg_dir = path.parent()?;
    if bg_dir.file_name()?.to_str()? != "backgrounds" {
        return None;
    }
    let theme_dir = bg_dir.parent()?.to_path_buf();
    let theme_id = theme_dir.file_name()?.to_str()?.to_owned();
    if !is_safe_segment(&theme_id) || !is_safe_segment(&stem) {
        return None;
    }
    Some((theme_dir, theme_id, stem))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    fn wall(idx: u8) -> String {
        format!("/themes/t{idx}/backgrounds/{idx}-scene.webp")
    }

    #[tear_pbt::test]
    fn rapid_switches_cancel_playback_and_ignore_stale_fetches() {
        property(gens::u8_range(1..=12), |_cx, n| {
            let mut m = IntroPlaybackMachine::new();
            let w1 = wall(n);
            let w2 = wall(n + 1);
            let fx1 = m.step(IntroEvent::TriggerIntro {
                wallpaper_path: w1.clone(),
            });
            let Some(IntroEffect::StartFetch { generation: g1, .. }) = fx1.first() else {
                prop_assert!(false);
                return;
            };
            let g1 = *g1;
            let play1 = m.step(IntroEvent::FetchReady {
                generation: g1,
                intro_path: format!("/cache/{n}.mp4"),
            });
            prop_assert_eq!(
                play1,
                vec![IntroEffect::StartPlayback {
                    generation: g1,
                    intro_path: format!("/cache/{n}.mp4"),
                }]
            );
            let fx2 = m.step(IntroEvent::TriggerIntro { wallpaper_path: w2 });
            prop_assert_eq!(fx2.first(), Some(&IntroEffect::StopPlayback));
            let Some(IntroEffect::StartFetch { generation: g2, .. }) = fx2.get(1) else {
                prop_assert!(false);
                return;
            };
            let g2 = *g2;
            prop_assert!(g2 > g1);
            let stale_ready = m.step(IntroEvent::FetchReady {
                generation: g1,
                intro_path: "/cache/stale.mp4".to_owned(),
            });
            prop_assert!(stale_ready.is_empty());
            let stale_end = m.step(IntroEvent::PlaybackEnded { generation: g1 });
            prop_assert!(stale_end.is_empty());
            prop_assert_eq!(m.check_invariants(), Ok(()));
        })
        .check();
    }

    #[tear_pbt::test]
    fn unavailable_and_ended_return_cleanly_to_idle() {
        property(gens::u8_range(1..=20), |_cx, n| {
            let mut m = IntroPlaybackMachine::new();
            let fx = m.step(IntroEvent::TriggerIntro {
                wallpaper_path: wall(n),
            });
            let Some(IntroEffect::StartFetch { generation: g1, .. }) = fx.first() else {
                prop_assert!(false);
                return;
            };
            let g1 = *g1;
            let miss = m.step(IntroEvent::FetchUnavailable { generation: g1 });
            prop_assert!(miss.is_empty());
            prop_assert_eq!(m.phase(), &IntroPhase::Idle);

            let fx2 = m.step(IntroEvent::TriggerIntro {
                wallpaper_path: wall(n + 1),
            });
            let Some(IntroEffect::StartFetch { generation: g2, .. }) = fx2.first() else {
                prop_assert!(false);
                return;
            };
            let g2 = *g2;
            let _ = m.step(IntroEvent::FetchReady {
                generation: g2,
                intro_path: format!("/cache/{n}.mp4"),
            });
            let ended = m.step(IntroEvent::PlaybackEnded { generation: g2 });
            prop_assert_eq!(ended, vec![IntroEffect::StopPlayback]);
            prop_assert_eq!(m.phase(), &IntroPhase::Idle);
            prop_assert_eq!(m.check_invariants(), Ok(()));
        })
        .check();
    }

    #[tear_pbt::test]
    fn lookup_parts_accepts_valid_and_rejects_malformed() {
        let seg = gens::vec(gens::u8_range(b'a'..=b'z'), 1..=10);
        let g = gens::tuple((
            seg.clone(),
            seg,
            gens::constant_from(["webp", "png", "jpg"]),
        ));
        property(g, |_cx, (theme_bytes, stem_bytes, ext)| {
            let theme = String::from_utf8_lossy(&theme_bytes).into_owned();
            let stem = String::from_utf8_lossy(&stem_bytes).into_owned();
            let valid = format!("/themes/{theme}/backgrounds/{stem}.{ext}");
            prop_assert_eq!(
                intro_lookup_parts(&valid),
                Some((
                    PathBuf::from(format!("/themes/{theme}")),
                    theme.clone(),
                    stem.clone()
                ))
            );
            prop_assert_eq!(
                intro_lookup_parts(&format!("{theme}/backgrounds/{stem}.{ext}")),
                None
            );
            prop_assert_eq!(
                intro_lookup_parts(&format!("/themes/{theme}/not-bg/{stem}.{ext}")),
                None
            );
            prop_assert_eq!(
                intro_lookup_parts(&format!("/themes/../backgrounds/{stem}.{ext}")),
                None
            );
        })
        .check();
    }
}
