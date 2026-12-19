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

#[derive(Debug, Clone, Copy, PartialEq)]
struct Applied {
    menubar: bool,
    dock: Option<DockReserve>,
}

/// M6: Tracks which plugin slots hold system menu-bar hide or Dock reserve claims.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SystemClaims {
    drives_system: bool,
    menubar_hide_owners: BTreeSet<SlotKey>,
    dock_reserve_owners: BTreeMap<SlotKey, DockReserve>,
}

impl SystemClaims {
    #[must_use]
    pub fn new(drives_system: bool) -> Self {
        Self {
            drives_system,
            menubar_hide_owners: BTreeSet::new(),
            dock_reserve_owners: BTreeMap::new(),
        }
    }

    pub fn set_drives_system(&mut self, drives: bool, effects: &mut Vec<Effect>) {
        let was = self.applied();
        self.drives_system = drives;
        self.reconcile(was, effects);
    }

    pub fn claim_menubar_hide(&mut self, owner: SlotKey, effects: &mut Vec<Effect>) {
        let was = self.applied();
        self.menubar_hide_owners.insert(owner);
        self.reconcile(was, effects);
    }

    pub fn release_menubar_hide(&mut self, owner: &SlotKey, effects: &mut Vec<Effect>) {
        let was = self.applied();
        self.menubar_hide_owners.remove(owner);
        self.reconcile(was, effects);
    }

    pub fn claim_dock_reserve(
        &mut self,
        owner: SlotKey,
        edge: DockEdge,
        size: f64,
        effects: &mut Vec<Effect>,
    ) {
        if !size.is_finite() || size <= 0.0 {
            return;
        }
        let was = self.applied();
        self.dock_reserve_owners
            .insert(owner, DockReserve { edge, size });
        self.reconcile(was, effects);
    }

    pub fn release_dock_reserve(&mut self, owner: &SlotKey, effects: &mut Vec<Effect>) {
        let was = self.applied();
        self.dock_reserve_owners.remove(owner);
        self.reconcile(was, effects);
    }

    /// Releases every claim held by `owner` (invoked when a slot stops, fails, or is disabled).
    pub fn release_slot(&mut self, owner: &SlotKey, effects: &mut Vec<Effect>) {
        let was = self.applied();
        let had_menubar = self.menubar_hide_owners.remove(owner);
        let had_dock = self.dock_reserve_owners.remove(owner).is_some();
        if had_menubar || had_dock {
            self.reconcile(was, effects);
        }
    }

    /// Releases every claim on graceful shutdown so the desktop returns to its pre-Gary state.
    pub fn release_all(&mut self, effects: &mut Vec<Effect>) {
        let was = self.applied();
        self.menubar_hide_owners.clear();
        self.dock_reserve_owners.clear();
        self.reconcile(was, effects);
    }

    #[must_use]
    pub fn menubar_hidden(&self) -> bool {
        self.drives_system && !self.menubar_hide_owners.is_empty()
    }

    #[must_use]
    pub fn active_dock_reserve(&self) -> Option<(DockEdge, f64)> {
        self.applied().dock.map(|d| (d.edge, d.size))
    }

    #[must_use]
    pub fn has_any_applied_claim(&self) -> bool {
        let applied = self.applied();
        applied.menubar || applied.dock.is_some()
    }

    #[must_use]
    pub fn all_owners(&self) -> BTreeSet<SlotKey> {
        self.menubar_hide_owners
            .iter()
            .chain(self.dock_reserve_owners.keys())
            .cloned()
            .collect()
    }

    fn applied(&self) -> Applied {
        Applied {
            menubar: self.menubar_hidden(),
            dock: if self.drives_system {
                self.dock_reserve_owners.values().next().copied()
            } else {
                None
            },
        }
    }

    fn reconcile(&mut self, was: Applied, effects: &mut Vec<Effect>) {
        let now = self.applied();
        if now.menubar != was.menubar {
            effects.push(Effect::ApplyMenuBarHidden(now.menubar));
        }
        if now.dock != was.dock {
            effects.push(Effect::ApplyDockReserve(now.dock.map(|d| (d.edge, d.size))));
        }
        let was_any = was.menubar || was.dock.is_some();
        let is_any = now.menubar || now.dock.is_some();
        if is_any != was_any {
            effects.push(Effect::PersistSystemRestore(is_any));
        }
    }

    pub fn check_invariants(&self) -> Result<(), InvariantViolation> {
        for reserve in self.dock_reserve_owners.values() {
            ensure(
                reserve.size.is_finite() && reserve.size > 0.0,
                "SystemClaims",
                || format!("invalid dock reserve size {}", reserve.size),
            )?;
        }
        Ok(())
    }
}
