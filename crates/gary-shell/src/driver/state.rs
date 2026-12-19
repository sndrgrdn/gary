//! Explicit runtime state types owned by [`crate::driver::ShellDriver`].

use std::collections::BTreeSet;
use std::rc::Rc;

use gary_core::VmId;
use gary_protocol::ProcessExit;
use gary_script::PluginVm;
use gary_types::{CapabilityName, Instant, PluginId, Topic};

/// Catalog-derived bindings installed into a slot's VM host environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ManifestBindings {
    pub allowed_uses: BTreeSet<CapabilityName>,
    pub subscribed_topics: BTreeSet<Topic>,
    pub entry_point: String,
}

/// Live plugin VM plus the exact host bindings it was booted with.
pub(crate) struct LoadedVm {
    pub vm_id: VmId,
    pub vm: Rc<PluginVm>,
    pub bindings: ManifestBindings,
}

/// Hardware or OS-resource synchronization state retried until the desired value is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SyncState<T> {
    InSync { applied: T },
    Failed { desired: T, error: String },
}

impl<T> SyncState<T> {
    pub fn desired(&self) -> &T {
        match self {
            Self::InSync { applied } => applied,
            Self::Failed { desired, .. } => desired,
        }
    }

    pub fn applied(&self) -> Option<&T> {
        match self {
            Self::InSync { applied } => Some(applied),
            Self::Failed { .. } => None,
        }
    }

    pub const fn is_failed(&self) -> bool {
        matches!(self, Self::Failed { .. })
    }
}

/// Ownership of the Dock auto-hide preference Gary may temporarily mutate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum DockAutohide {
    #[default]
    NotOwned,
    Owned {
        prior: Option<bool>,
    },
}

impl DockAutohide {
    pub const fn prior(self) -> Option<bool> {
        match self {
            Self::NotOwned => None,
            Self::Owned { prior } => prior,
        }
    }
}

/// Lifecycle phase of the shell driver process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ProcessPhase {
    #[default]
    Running,
    Exiting(ProcessExit),
}

impl ProcessPhase {
    pub const fn exit(self) -> Option<ProcessExit> {
        match self {
            Self::Running => None,
            Self::Exiting(exit) => Some(exit),
        }
    }
}

/// Authoritative source for the currently applied shell theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ThemeSource {
    #[default]
    Disk,
    DaemonPreview,
}

/// Bar-widget toggle guard armed by a click inside the bar band.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum BarDismiss {
    #[default]
    Idle,
    Armed {
        at: Instant,
        addresses: Vec<(PluginId, String)>,
    },
}
