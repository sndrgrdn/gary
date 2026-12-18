//! M9 `Onboarding`: required macOS TCC permissions and tri-state Location reporting grace.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use gary_config::PluginManifest;
use gary_types::{InvariantViolation, Permission, PluginId, ensure};

use crate::effect::Effect;
use crate::timer::{TimerCommand, TimerId, TimerKind, Token, Tokens};

const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Lifecycle phase of permission onboarding.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum OnboardingPhase {
    #[default]
    Idle,
    Prompting {
        poll_timer: Token,
        prompted: BTreeSet<Permission>,
    },
    Dismissed {
        dismissed_for: BTreeSet<Permission>,
    },
}

/// M9: Computes required permissions across enabled plugins and manages onboarding prompts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Onboarding {
    required: BTreeSet<Permission>,
    granted: BTreeSet<Permission>,
    location_reported: bool,
    phase: OnboardingPhase,
}

impl Onboarding {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Recomputes required permissions from the deduplicated enabled catalog.
    pub fn sync_catalog(
        &mut self,
        enabled: &BTreeSet<PluginId>,
        catalog: &BTreeMap<PluginId, PluginManifest>,
        tokens: &mut Tokens,
    ) -> Vec<Effect> {
        self.required.clear();
        for (id, manifest) in catalog {
            if enabled.contains(id) {
                self.required.extend(manifest.required_permissions());
            }
        }
        self.reconcile(tokens)
    }

    /// Updates observed TCC permissions from macOS.
    pub fn update_permissions(
        &mut self,
        location_reported: bool,
        granted: BTreeSet<Permission>,
        tokens: &mut Tokens,
    ) -> Vec<Effect> {
        self.location_reported = location_reported;
        self.granted = granted;
        self.reconcile(tokens)
    }

    /// Dismisses onboarding for the currently missing permissions; newly missing permissions
    /// introduced later will still prompt.
    pub fn dismiss(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        let current_missing: BTreeSet<Permission> =
            self.missing_permissions().into_iter().collect();
        if let OnboardingPhase::Prompting { poll_timer, .. } = self.phase {
            effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                kind: TimerKind::OnboardingPoll,
                token: poll_timer,
            })));
        }
        if current_missing.is_empty() {
            self.phase = OnboardingPhase::Idle;
        } else {
            self.phase = OnboardingPhase::Dismissed {
                dismissed_for: current_missing,
            };
        }
        effects
    }

    /// Cancels any armed poll timer on shell shutdown.
    pub fn shutdown(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        if let OnboardingPhase::Prompting { poll_timer, .. } = self.phase {
            effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                kind: TimerKind::OnboardingPoll,
                token: poll_timer,
            })));
        }
        self.phase = OnboardingPhase::Idle;
        effects
    }

    /// Re-arms poll timer if onboarding is still prompting.
    pub fn on_poll_timer(&mut self, token: Token, tokens: &mut Tokens) -> Vec<Effect> {
        let OnboardingPhase::Prompting {
            poll_timer,
            prompted,
        } = &self.phase
        else {
            return Vec::new();
        };
        if *poll_timer != token {
            return Vec::new();
        }
        let missing = self.missing_permissions();
        if missing.is_empty() {
            self.phase = OnboardingPhase::Idle;
            return Vec::new();
        }
        let next = tokens.issue();
        self.phase = OnboardingPhase::Prompting {
            poll_timer: next,
            prompted: prompted.clone(),
        };
        vec![Effect::Timer(TimerCommand::Arm {
            id: TimerId {
                kind: TimerKind::OnboardingPoll,
                token: next,
            },
            after: POLL_INTERVAL,
        })]
    }

    /// Missing permissions, respecting Location's unreported grace window.
    #[must_use]
    pub fn missing_permissions(&self) -> Vec<Permission> {
        self.required
            .iter()
            .copied()
            .filter(|&p| {
                if p == Permission::Location && !self.location_reported {
                    return false;
                }
                !self.granted.contains(&p)
            })
            .collect()
    }

    #[must_use]
    pub fn phase(&self) -> &OnboardingPhase {
        &self.phase
    }

    fn reconcile(&mut self, tokens: &mut Tokens) -> Vec<Effect> {
        let missing = self.missing_permissions();
        let missing_set: BTreeSet<Permission> = missing.iter().copied().collect();
        let mut effects = Vec::new();
        match &self.phase {
            OnboardingPhase::Dismissed { dismissed_for } => {
                if missing_set.is_empty() {
                    self.phase = OnboardingPhase::Idle;
                } else if !missing_set.is_subset(dismissed_for) {
                    let poll_timer = tokens.issue();
                    self.phase = OnboardingPhase::Prompting {
                        poll_timer,
                        prompted: missing_set,
                    };
                    effects.push(Effect::SummonOnboarding { missing });
                    effects.push(Effect::Timer(TimerCommand::Arm {
                        id: TimerId {
                            kind: TimerKind::OnboardingPoll,
                            token: poll_timer,
                        },
                        after: POLL_INTERVAL,
                    }));
                }
            }
            OnboardingPhase::Idle => {
                if !missing.is_empty() {
                    let poll_timer = tokens.issue();
                    self.phase = OnboardingPhase::Prompting {
                        poll_timer,
                        prompted: missing_set,
                    };
                    effects.push(Effect::SummonOnboarding { missing });
                    effects.push(Effect::Timer(TimerCommand::Arm {
                        id: TimerId {
                            kind: TimerKind::OnboardingPoll,
                            token: poll_timer,
                        },
                        after: POLL_INTERVAL,
                    }));
                }
            }
            OnboardingPhase::Prompting {
                poll_timer,
                prompted,
            } => {
                let poll_timer = *poll_timer;
                if missing_set.is_empty() {
                    self.phase = OnboardingPhase::Idle;
                    effects.push(Effect::Timer(TimerCommand::Cancel(TimerId {
                        kind: TimerKind::OnboardingPoll,
                        token: poll_timer,
                    })));
                } else if !missing_set.is_subset(prompted) {
                    self.phase = OnboardingPhase::Prompting {
                        poll_timer,
                        prompted: missing_set,
                    };
                    effects.push(Effect::SummonOnboarding { missing });
                }
            }
        }
        effects
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        match &self.phase {
            OnboardingPhase::Idle => Ok(()),
            OnboardingPhase::Prompting { prompted, .. } => {
                ensure(!self.missing_permissions().is_empty(), "Onboarding", || {
                    "Prompting with zero missing permissions".into()
                })?;
                ensure(!prompted.is_empty(), "Onboarding", || {
                    "Prompting with empty prompted set".into()
                })
            }
            OnboardingPhase::Dismissed { dismissed_for } => {
                ensure(!dismissed_for.is_empty(), "Onboarding", || {
                    "Dismissed with empty dismissed_for set".into()
                })
            }
        }
    }
}
