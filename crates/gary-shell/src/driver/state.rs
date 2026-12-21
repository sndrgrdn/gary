//! Explicit runtime state types owned by [`crate::driver::ShellDriver`].

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use gary_plugin_sdk::{
    DynPluginSlot, HostEffect, InvariantViolation, RuntimeError, Surface, UiTree,
};
use gary_protocol::ProcessExit;
use gary_types::{Instant, PluginId};
use gary_ui::ThemeTokens;

use crate::ui_lower::{
    ArtworkCache, IconCache, RenderAssets, RenderOptions, SymbolResolver, UiEventSink,
    render_tree_to_el,
};

pub(crate) type WakeCallback = Arc<dyn Fn() + Send + Sync>;
pub(crate) type WakeSlot = Arc<Mutex<Option<WakeCallback>>>;

pub(crate) fn set_wake(slot: &WakeSlot, cb: WakeCallback) {
    let prev = {
        let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
        guard.replace(cb)
    };
    drop(prev);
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
    pub hovered_marquees: Option<&'a Rc<RefCell<BTreeSet<String>>>>,
    pub panel_open: bool,
}

struct SlotCell {
    slot: Box<dyn DynPluginSlot>,
    cached_trees: BTreeMap<Surface, Option<UiTree>>,
}

/// Active native `GaryPlugin` runtime backing one enabled plugin.
#[derive(Clone)]
pub(crate) struct SlotRuntime {
    inner: Rc<RefCell<SlotCell>>,
    hovered_marquees: Rc<RefCell<BTreeSet<String>>>,
    bar_widget_key: Arc<str>,
}

impl SlotRuntime {
    pub(crate) fn new(slot: Box<dyn DynPluginSlot>) -> Self {
        let bar_widget_key: Arc<str> = crate::bar_layout::bar_widget_key(slot.plugin_id()).into();
        Self {
            inner: Rc::new(RefCell::new(SlotCell {
                slot,
                cached_trees: BTreeMap::new(),
            })),
            hovered_marquees: Rc::new(RefCell::new(BTreeSet::new())),
            bar_widget_key,
        }
    }

    pub(crate) fn hovered_marquees(&self) -> &Rc<RefCell<BTreeSet<String>>> {
        &self.hovered_marquees
    }

    pub(crate) fn hovered_marquees_snapshot(&self) -> Rc<RefCell<BTreeSet<String>>> {
        let copy = self
            .hovered_marquees
            .try_borrow()
            .map(|g| g.clone())
            .unwrap_or_default();
        Rc::new(RefCell::new(copy))
    }

    pub(crate) fn clear_hovered_marquees(&self) {
        if let Ok(mut g) = self.hovered_marquees.try_borrow_mut() {
            g.clear();
        }
    }

    pub(crate) fn dispatch(
        &self,
        f: impl FnOnce(&mut dyn DynPluginSlot) -> Result<Vec<HostEffect>, RuntimeError>,
    ) -> Result<Vec<HostEffect>, Option<RuntimeError>> {
        let Ok(mut guard) = self.inner.try_borrow_mut() else {
            return Err(None);
        };
        let res = f(guard.slot.as_mut());
        if res.is_ok() {
            guard.cached_trees.clear();
        }
        res.map_err(Some)
    }

    pub(crate) fn take_initial_effects(&self) -> Vec<HostEffect> {
        self.inner
            .try_borrow_mut()
            .map(|mut g| g.slot.take_initial_effects())
            .unwrap_or_default()
    }

    pub(crate) fn invalidate_views(&self) {
        if let Ok(mut guard) = self.inner.try_borrow_mut() {
            guard.cached_trees.clear();
        }
    }

    pub(crate) fn check_invariants(&self) -> Result<(), InvariantViolation> {
        match self.inner.try_borrow() {
            Ok(guard) => guard.slot.check_invariants(),
            Err(_) => Err(InvariantViolation::new(
                "ShellDriver",
                "plugin runtime is mutably borrowed during check_invariants",
            )),
        }
    }

    pub(crate) fn render_bar_el(
        &self,
        _plugin: &PluginId,
        tokens: &ThemeTokens,
        render_ctx: RenderCtx<'_>,
    ) -> rune::El {
        self.render_surface_el(Surface::MenuBarItem.as_str(), tokens, render_ctx)
            .key(&*self.bar_widget_key)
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
        let Ok(mut guard) = self.inner.try_borrow_mut() else {
            return rune::el();
        };
        if !guard.cached_trees.contains_key(&surf) {
            match guard.slot.render(surf) {
                Ok(maybe_tree) => {
                    guard.cached_trees.insert(surf, maybe_tree);
                }
                Err(_) => return rune::el(),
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
                .with_hovered_marquees(ctx.hovered_marquees)
                .with_on_event(ctx.sink)
                .with_assets(RenderAssets {
                    symbols: ctx.symbols,
                    now_playing_artwork: artwork_pixels.as_ref(),
                    icons: ctx.icon_cache,
                }),
        )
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
            Self::Exiting(code) => Some(code),
        }
    }
}

/// Guards against re-opening a menu immediately after clicking its active bar icon dismissed it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum BarDismiss {
    #[default]
    Idle,
    Armed {
        at: Instant,
        addresses: Vec<(PluginId, String)>,
    },
}

/// Authority tracking whether disk theme or live daemon preview currently owns the active theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ThemeSource {
    #[default]
    Disk,
    DaemonPreview,
}

/// Sync state for hardware media-key claims with explicit retry state on failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SyncState<T> {
    InSync { applied: T },
    Failed { desired: T, error: String },
}
