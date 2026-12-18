//! M6 `SystemClaims`: exclusive/ref-counted ownership of system menu-bar hide and Dock reserve.

use std::collections::{BTreeMap, BTreeSet};

use gary_types::{DockEdge, InvariantViolation, SlotKey, ensure};

use crate::effect::Effect;

/// Active Dock reserve claim.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DockReserve {
    pub edge: DockEdge,
    pub size: f64,
}

/// M6: Tracks which plugin slots hold system menu-bar hide or Dock reserve claims.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SystemClaims {
    drives_system: bool,
    menubar_hide_owners: BTreeSet<SlotKey>,
    dock_reserve_owners: BTreeMap<SlotKey, DockReserve>,
    menubar_hidden_applied: bool,
    dock_applied: Option<DockReserve>,
}

impl SystemClaims {
    #[must_use]
    pub fn new(drives_system: bool) -> Self {
        Self {
            drives_system,
            menubar_hide_owners: BTreeSet::new(),
            dock_reserve_owners: BTreeMap::new(),
            menubar_hidden_applied: false,
            dock_applied: None,
        }
    }

    pub fn set_drives_system(&mut self, drives: bool) -> Vec<Effect> {
        self.drives_system = drives;
        self.reconcile()
    }

    pub fn claim_menubar_hide(&mut self, owner: SlotKey) -> Vec<Effect> {
        self.menubar_hide_owners.insert(owner);
        self.reconcile()
    }

    pub fn release_menubar_hide(&mut self, owner: &SlotKey) -> Vec<Effect> {
        self.menubar_hide_owners.remove(owner);
        self.reconcile()
    }

    pub fn claim_dock_reserve(&mut self, owner: SlotKey, edge: DockEdge, size: f64) -> Vec<Effect> {
        if !size.is_finite() || size <= 0.0 {
            return Vec::new();
        }
        self.dock_reserve_owners
            .insert(owner, DockReserve { edge, size });
        self.reconcile()
    }

    pub fn release_dock_reserve(&mut self, owner: &SlotKey) -> Vec<Effect> {
        self.dock_reserve_owners.remove(owner);
        self.reconcile()
    }

    /// Releases every claim held by `owner` (invoked when a slot stops, fails, or is disabled).
    pub fn release_slot(&mut self, owner: &SlotKey) -> Vec<Effect> {
        let mut changed = false;
        if self.menubar_hide_owners.remove(owner) {
            changed = true;
        }
        if self.dock_reserve_owners.remove(owner).is_some() {
            changed = true;
        }
        if changed {
            self.reconcile()
        } else {
            Vec::new()
        }
    }

    /// Releases every claim on graceful shutdown so the desktop returns to its pre-Gary state.
    pub fn release_all(&mut self) -> Vec<Effect> {
        self.menubar_hide_owners.clear();
        self.dock_reserve_owners.clear();
        self.reconcile()
    }

    #[must_use]
    pub const fn menubar_hidden(&self) -> bool {
        self.menubar_hidden_applied
    }

    #[must_use]
    pub const fn has_any_applied_claim(&self) -> bool {
        self.menubar_hidden_applied || self.dock_applied.is_some()
    }

    #[must_use]
    pub fn all_owners(&self) -> BTreeSet<SlotKey> {
        self.menubar_hide_owners
            .iter()
            .chain(self.dock_reserve_owners.keys())
            .cloned()
            .collect()
    }

    fn reconcile(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        let was_any = self.has_any_applied_claim();

        let want_menubar = self.drives_system && !self.menubar_hide_owners.is_empty();
        if want_menubar != self.menubar_hidden_applied {
            self.menubar_hidden_applied = want_menubar;
            effects.push(Effect::ApplyMenuBarHidden(want_menubar));
        }

        let want_dock = if self.drives_system {
            self.dock_reserve_owners.values().next().copied()
        } else {
            None
        };
        if want_dock != self.dock_applied {
            self.dock_applied = want_dock;
            effects.push(Effect::ApplyDockReserve(
                want_dock.map(|d| (d.edge, d.size)),
            ));
        }

        let is_any = self.has_any_applied_claim();
        if is_any != was_any {
            effects.push(Effect::PersistSystemRestore(is_any));
        }
        effects
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        let want_menubar = self.drives_system && !self.menubar_hide_owners.is_empty();
        ensure(
            self.menubar_hidden_applied == want_menubar,
            "SystemClaims",
            || "menubar_hidden_applied out of sync with owners".into(),
        )?;
        let want_dock = if self.drives_system {
            self.dock_reserve_owners.values().next().copied()
        } else {
            None
        };
        ensure(self.dock_applied == want_dock, "SystemClaims", || {
            "dock_applied out of sync with owners".into()
        })
    }
}
