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
    ArtworkCache, IconCache, RenderAssets, RenderOptions, ScrollAccumMap, SymbolResolver,
    UiEventSink, render_tree_to_el,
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
    pub scroll_accums: Option<&'a ScrollAccumMap>,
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
    scroll_accums: ScrollAccumMap,
    event_sink: Option<UiEventSink>,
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
            scroll_accums: Rc::new(RefCell::new(BTreeMap::new())),
            event_sink: None,
            bar_widget_key,
        }
    }

    pub(crate) fn with_event_sink(mut self, sink: UiEventSink) -> Self {
        self.event_sink = Some(sink);
        self
    }

    pub(crate) fn event_sink(&self) -> Option<UiEventSink> {
        self.event_sink.clone()
    }

    pub(crate) fn scroll_accums(&self) -> &ScrollAccumMap {
        &self.scroll_accums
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

    pub(crate) fn dispatch_diff(
        &self,
        has_bar: bool,
        mounted_surfaces: &[Surface],
        f: impl FnOnce(&mut dyn DynPluginSlot) -> Result<Vec<HostEffect>, RuntimeError>,
    ) -> Result<(Vec<HostEffect>, bool, bool), Option<RuntimeError>> {
        let Ok(mut guard) = self.inner.try_borrow_mut() else {
            return Err(None);
        };
        let res = f(guard.slot.as_mut());
        let Ok(effects) = res else {
            return Err(res.err());
        };
        let prev = std::mem::take(&mut guard.cached_trees);
        let mut bar_changed = false;
        if has_bar {
            let next_bar = guard.slot.render(Surface::MenuBarItem).ok().flatten();
            bar_changed =
                prev.get(&Surface::MenuBarItem).and_then(Option::as_ref) != next_bar.as_ref();
            guard.cached_trees.insert(Surface::MenuBarItem, next_bar);
        }
        let mut surface_changed = false;
        for &surf in mounted_surfaces {
            if surf == Surface::MenuBarItem {
                continue;
            }
            let next_tree = guard.slot.render(surf).ok().flatten();
            let changed = prev.get(&surf).and_then(Option::as_ref) != next_tree.as_ref();
            surface_changed |= changed;
            guard.cached_trees.insert(surf, next_tree);
        }
        Ok((effects, bar_changed, surface_changed))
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
                .with_scroll_accums(ctx.scroll_accums)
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

#[cfg(test)]
mod tests {
    use super::*;
    use gary_plugin_sdk::ui::UiNode;
    use gary_plugin_sdk::{SurfaceEvent, TopicPayload, UiEvent};
    use tear_pbt::prelude::*;

    struct DummySlot {
        bar_label: String,
        panel_label: String,
    }

    impl DynPluginSlot for DummySlot {
        fn plugin_id(&self) -> &'static str {
            "gary.test"
        }
        fn take_initial_effects(&mut self) -> Vec<HostEffect> {
            Vec::new()
        }
        fn dispatch_topic(
            &mut self,
            _payload: TopicPayload,
        ) -> Result<Vec<HostEffect>, RuntimeError> {
            Ok(Vec::new())
        }
        fn dispatch_timer(&mut self, key: u64) -> Result<Vec<HostEffect>, RuntimeError> {
            if key == 1 {
                self.bar_label.push('!');
            } else if key == 2 {
                self.panel_label.push('!');
            }
            Ok(Vec::new())
        }
        fn dispatch_ui_event(&mut self, _event: UiEvent) -> Result<Vec<HostEffect>, RuntimeError> {
            Ok(Vec::new())
        }
        fn dispatch_surface(
            &mut self,
            _event: SurfaceEvent,
        ) -> Result<Vec<HostEffect>, RuntimeError> {
            Ok(Vec::new())
        }
        fn dispatch_async(
            &mut self,
            _id: gary_plugin_sdk::RequestId,
            _result: Result<gary_plugin_sdk::AsyncResult, String>,
        ) -> Result<Vec<HostEffect>, RuntimeError> {
            Ok(Vec::new())
        }
        fn dispatch_media_key(
            &mut self,
            _event: gary_plugin_sdk::MediaKeyEvent,
        ) -> Result<Vec<HostEffect>, RuntimeError> {
            Ok(Vec::new())
        }
        fn render(&mut self, surface: Surface) -> Result<Option<UiTree>, RuntimeError> {
            let text = match surface {
                Surface::MenuBarItem => self.bar_label.clone(),
                Surface::Panel => self.panel_label.clone(),
                _ => return Ok(None),
            };
            Ok(Some(UiNode::SectionLabel(text)))
        }
        fn check_invariants(&self) -> Result<(), InvariantViolation> {
            Ok(())
        }
    }

    #[tear_pbt::test]
    fn dispatch_diff_marks_dirty_only_when_ui_tree_changes() {
        property(
            gens::tuple((gens::bool(), gens::bool(), gens::bool())),
            |_cx, (bar_flip, panel_flip, panel_mounted)| {
                let rt = SlotRuntime::new(Box::new(DummySlot {
                    bar_label: "a".to_owned(),
                    panel_label: "p0".to_owned(),
                }));
                let mounted: Vec<Surface> = if panel_mounted {
                    vec![Surface::Panel]
                } else {
                    Vec::new()
                };
                // Seed cache.
                let first = rt.dispatch_diff(true, &mounted, |_| Ok(Vec::new()));
                prop_assert_eq!(first, Ok((Vec::new(), true, panel_mounted)));
                // No change -> zero dirty flags.
                let same = rt.dispatch_diff(true, &mounted, |s| s.dispatch_timer(0));
                prop_assert_eq!(same, Ok((Vec::new(), false, false)));
                // Mutating bar only sets bar_changed.
                if bar_flip {
                    let bar_mut = rt.dispatch_diff(true, &mounted, |s| s.dispatch_timer(1));
                    prop_assert_eq!(bar_mut, Ok((Vec::new(), true, false)));
                }
                // Mutating panel sets surface_changed only when mounted.
                if panel_flip {
                    let panel_mut = rt.dispatch_diff(true, &mounted, |s| s.dispatch_timer(2));
                    prop_assert_eq!(panel_mut, Ok((Vec::new(), false, panel_mounted)));
                }
            },
        )
        .check();
    }
}
