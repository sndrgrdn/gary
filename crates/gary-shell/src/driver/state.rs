//! Explicit runtime state types owned by [`crate::driver::ShellDriver`].

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use gary_core::VmId;
use gary_plugin_sdk::{
    DynPluginSlot, HostEffect, InvariantViolation, RuntimeError, Surface, UiTree,
};
use gary_protocol::ProcessExit;
use gary_types::{CapabilityName, Instant, PluginId, SlotKey, Topic};
use gary_ui::ThemeTokens;

use crate::ui_lower::{
    ArtworkCache, IconCache, RenderAssets, RenderOptions, SymbolResolver, UiEventSink,
    render_tree_to_el,
};

pub(crate) type RenderFailures = Rc<RefCell<Vec<(SlotKey, VmId, String)>>>;
pub(crate) type WakeCallback = Arc<dyn Fn() + Send + Sync>;
pub(crate) type WakeSlot = Arc<Mutex<Option<WakeCallback>>>;

pub(crate) fn set_wake(slot: &WakeSlot, cb: WakeCallback) {
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(cb);
}

pub(crate) fn fire_wake(slot: &WakeSlot) {
    let cb = slot
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .cloned();
    if let Some(wake) = cb {
        wake();
    }
}

pub(crate) struct RenderCtx<'a> {
    pub sink: Option<UiEventSink>,
    pub symbols: Option<&'a SymbolResolver>,
    pub artwork_cache: Option<&'a Rc<RefCell<ArtworkCache>>>,
    pub artwork_url: Option<&'a str>,
    pub icon_cache: Option<&'a Rc<RefCell<IconCache>>>,
    pub failure_sink: Option<(&'a SlotKey, VmId, &'a RenderFailures)>,
    pub panel_open: bool,
}

/// Catalog-derived bindings installed into a slot's host environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ManifestBindings {
    pub allowed_uses: BTreeSet<CapabilityName>,
    pub subscribed_topics: BTreeSet<Topic>,
    pub entry_point: String,
}

struct SlotCell {
    slot: Box<dyn DynPluginSlot>,
    cached_trees: BTreeMap<Surface, Option<UiTree>>,
}

/// Active native `GaryPlugin` runtime backing one loaded slot.
#[derive(Clone)]
pub(crate) struct SlotRuntime(Rc<RefCell<SlotCell>>);

impl SlotRuntime {
    pub(crate) fn new(slot: Box<dyn DynPluginSlot>) -> Self {
        Self(Rc::new(RefCell::new(SlotCell {
            slot,
            cached_trees: BTreeMap::new(),
        })))
    }

    pub(crate) fn dispatch(
        &self,
        f: impl FnOnce(&mut dyn DynPluginSlot) -> Result<Vec<HostEffect>, RuntimeError>,
    ) -> Result<Vec<HostEffect>, Option<RuntimeError>> {
        let Ok(mut guard) = self.0.try_borrow_mut() else {
            return Err(None);
        };
        let res = f(guard.slot.as_mut());
        if res.is_ok() {
            guard.cached_trees.clear();
        }
        res.map_err(Some)
    }

    pub(crate) fn take_initial_effects(&self) -> Vec<HostEffect> {
        self.0
            .try_borrow_mut()
            .map(|mut g| g.slot.take_initial_effects())
            .unwrap_or_default()
    }

    pub(crate) fn invalidate_views(&self) {
        if let Ok(mut guard) = self.0.try_borrow_mut() {
            guard.cached_trees.clear();
        }
    }

    pub(crate) fn check_invariants(&self) -> Result<(), InvariantViolation> {
        match self.0.try_borrow() {
            Ok(guard) => guard.slot.check_invariants(),
            Err(_) => Err(InvariantViolation::new(
                "ShellDriver",
                "plugin slot is mutably borrowed during check_invariants",
            )),
        }
    }

    pub(crate) fn render_bar_el(
        &self,
        plugin: &PluginId,
        tokens: &ThemeTokens,
        render_ctx: RenderCtx<'_>,
    ) -> rune::El {
        self.render_surface_el(Surface::MenuBarItem.as_str(), tokens, render_ctx)
            .key(crate::bar_layout::bar_widget_key(plugin))
    }

    pub(crate) fn render_surface_el(
        &self,
        surface: &str,
        tokens: &ThemeTokens,
        ctx: RenderCtx<'_>,
    ) -> rune::El {
        let Some(surf) = Surface::parse(surface) else {
            return rune::el();
        };
        let Ok(mut guard) = self.0.try_borrow_mut() else {
            return rune::el();
        };
        if !guard.cached_trees.contains_key(&surf) {
            match guard.slot.render(surf) {
                Ok(maybe_tree) => {
                    guard.cached_trees.insert(surf, maybe_tree);
                }
                Err(err) => {
                    if let Some((slot_key, vm_id, failures)) = ctx.failure_sink
                        && let Ok(mut pending) = failures.try_borrow_mut()
                        && !pending.iter().any(|(s, v, _)| s == slot_key && *v == vm_id)
                    {
                        pending.push((slot_key.clone(), vm_id, err.to_string()));
                    }
                    return rune::el();
                }
            }
        }
        let Some(Some(tree)) = guard.cached_trees.get(&surf) else {
            return rune::el();
        };
        let artwork_pixels = ctx
            .artwork_url
            .zip(ctx.artwork_cache)
            .and_then(|(url, cache)| cache.try_borrow_mut().ok()?.resolve(url));
        render_tree_to_el(
            tokens,
            tree,
            RenderOptions::new()
                .with_panel_open(ctx.panel_open)
                .with_on_event(ctx.sink)
                .with_assets(RenderAssets {
                    symbols: ctx.symbols,
                    now_playing_artwork: artwork_pixels.as_ref(),
                    icons: ctx.icon_cache,
                }),
        )
    }
}

/// Live plugin slot plus the exact host bindings it was booted with.
pub(crate) struct LoadedVm {
    pub vm_id: VmId,
    pub runtime: SlotRuntime,
    pub bindings: ManifestBindings,
}

/// Hardware or OS-resource synchronization state retried until the desired value is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SyncState<T> {
    InSync { applied: T },
    Failed { desired: T, error: String },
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
        addresses: Vec<(PluginId, String)>,
        at: Instant,
    },
}
