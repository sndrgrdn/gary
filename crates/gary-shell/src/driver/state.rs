//! Explicit runtime state types owned by [`crate::driver::ShellDriver`].

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use gary_core::VmId;
use gary_protocol::ProcessExit;
use gary_script::PluginVm;
use gary_types::{CapabilityName, Instant, PluginId, SlotKey, Topic};
use gary_ui::ThemeTokens;
use gary_wasm::{
    ArtworkCache, RenderAssets, RenderOptions, SymbolResolver, UiEventSink, WasmError,
    WasmPluginSlot, render_tree_to_el,
};

pub(crate) type WasmRenderFailures = Rc<RefCell<Vec<(SlotKey, VmId, String)>>>;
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

pub(crate) struct WasmRenderCtx<'a> {
    pub sink: Option<UiEventSink>,
    pub symbols: Option<&'a SymbolResolver>,
    pub artwork_cache: Option<&'a Rc<RefCell<ArtworkCache>>>,
    pub failure_sink: Option<(&'a SlotKey, VmId, &'a WasmRenderFailures)>,
}

/// Catalog-derived bindings installed into a slot's host environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ManifestBindings {
    pub allowed_uses: BTreeSet<CapabilityName>,
    pub subscribed_topics: BTreeSet<Topic>,
    pub entry_point: String,
}

/// Active plugin runtime backing one loaded slot.
#[derive(Clone)]
pub(crate) enum SlotRuntime {
    Script(Rc<PluginVm>),
    Wasm(Rc<RefCell<WasmPluginSlot>>),
}

impl SlotRuntime {
    pub(crate) const fn is_wasm(&self) -> bool {
        matches!(self, Self::Wasm(_))
    }

    pub(crate) fn as_script(&self) -> Option<&Rc<PluginVm>> {
        match self {
            Self::Script(vm) => Some(vm),
            Self::Wasm(_) => None,
        }
    }

    pub(crate) fn render_bar_el<S: 'static>(
        &self,
        plugin: &PluginId,
        tokens: &ThemeTokens,
        cx: &mut rune::Cx<S>,
        render_ctx: WasmRenderCtx<'_>,
    ) -> rune::El {
        match self {
            Self::Script(vm) => vm.view(cx),
            Self::Wasm(slot) => render_wasm_slot_el(slot, "bar", tokens, render_ctx)
                .key(crate::bar_layout::wasm_bar_widget_key(plugin)),
        }
    }

    pub(crate) fn render_surface_el<S: 'static>(
        &self,
        surface: &str,
        tokens: &ThemeTokens,
        cx: &rune::Cx<S>,
        render_ctx: WasmRenderCtx<'_>,
    ) -> rune::El {
        match self {
            Self::Script(vm) => crate::headless::surface_el(vm, surface, cx),
            Self::Wasm(slot) => render_wasm_slot_el(slot, surface, tokens, render_ctx),
        }
    }
}

fn render_wasm_slot_el(
    slot: &Rc<RefCell<WasmPluginSlot>>,
    surface: &str,
    tokens: &ThemeTokens,
    ctx: WasmRenderCtx<'_>,
) -> rune::El {
    let Ok(mut guard) = slot.try_borrow_mut() else {
        return rune::el();
    };
    let tree = match guard.render(surface) {
        Ok(Some(t)) => t,
        Ok(None) => return rune::el(),
        Err(err) => {
            if (guard.is_trapped() || matches!(err, WasmError::Trapped(_) | WasmError::Call(_)))
                && let Some((slot_key, vm_id, failures)) = ctx.failure_sink
                && let Ok(mut pending) = failures.try_borrow_mut()
                && !pending.iter().any(|(s, v, _)| s == slot_key && *v == vm_id)
            {
                pending.push((slot_key.clone(), vm_id, err.to_string()));
            }
            return rune::el();
        }
    };
    let artwork_url = guard.now_playing_artwork().map(str::to_owned);
    drop(guard);
    let artwork_pixels = artwork_url
        .as_deref()
        .zip(ctx.artwork_cache)
        .and_then(|(url, cache)| cache.try_borrow_mut().ok()?.resolve(url));
    render_tree_to_el(
        tokens,
        &tree,
        RenderOptions::new()
            .with_on_event(ctx.sink)
            .with_assets(RenderAssets {
                symbols: ctx.symbols,
                now_playing_artwork: artwork_pixels.as_ref(),
            }),
    )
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
        addresses: Vec<(PluginId, String)>,
        at: Instant,
    },
}
