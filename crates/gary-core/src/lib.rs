#![forbid(unsafe_code)]

//! Pure deterministic shell coordinator (`M0..M11`), `StateHub`, and simulated macOS host (`sim`).

pub mod bar;
pub mod claims;
pub mod diagnostics;
pub mod effect;
pub mod event;
pub mod input_gates;
pub mod onboarding;
pub mod plugin_slots;
pub mod shell;
#[cfg(feature = "sim")]
pub mod sim;
pub mod state_hub;
pub mod supervisor;
pub mod surfaces;
pub mod timer;

pub use bar::{BarController, MenuBarReveal};
pub use claims::SystemClaims;
pub use diagnostics::{Diagnostics, FrameStats};
pub use effect::Effect;
pub use event::{Event, Input};
pub use input_gates::InputGates;
pub use onboarding::{Onboarding, OnboardingPhase};
pub use plugin_slots::{PluginSlots, SlotPhase, SlotRecord};
pub use shell::{Shell, ShellPhase};
pub use state_hub::{ReplayState, StateHub};
pub use supervisor::{Supervisor, SupervisorAction, SupervisorState};
pub use surfaces::{MountKey, MountState, SurfaceManager};
pub use timer::{RequestId, TimerCommand, TimerId, TimerKind, Token, Tokens, VmId};
