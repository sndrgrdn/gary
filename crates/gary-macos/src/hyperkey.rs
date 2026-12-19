#![allow(unsafe_code)]

//! Unified native macOS `HIDEventTap` for both Hyper key and global hotkeys.
//!
//! Runs a single `CGEventTap` at `HIDEventTap` (`HeadInsertEventTap`) listening to `KeyDown`,
//! `KeyUp`, and `FlagsChanged`:
//! 1. Ignores events stamped with `OWN_TAG`.
//! 2. Evaluates [`HyperKeyGate::decide`] when a Hyper spec is active.
//! 3. Computes modifiers from the decision's resulting flags and matches registered hotkeys.
//! 4. Swallows matched `KeyDown` and its paired `KeyUp` (tracking swallowed keycodes so `KeyUp`
//!    never leaks even if modifiers are released first).
//! 5. Dispatches hotkey callbacks, synthetic taps, and serialized HID keyboard remaps on a
//!    persistent worker thread (never spawning OS threads inside the tap callback).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};
use std::thread::JoinHandle;
use std::time::Instant;

use gary_types::{
    Hotkey, HyperKeyDecision, HyperKeyEvent, HyperKeyGate, HyperKeyMapping, HyperKeySpec,
    HyperKeyTap, Modifiers, hyper_flags,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType,
};

use crate::event_tap::{self, SendRunLoop, TapPort, cgflags_to_modifiers};
use crate::hid_remap;

/// Callback invoked when an intercepted global hotkey is pressed.
pub type HotkeyCallback = Arc<dyn Fn(Hotkey) + Send + Sync>;

const OWN_TAG: i64 = 0x4859_5052;
const KVK_CONTROL: i64 = 0x3b;

enum TapWork {
    Hotkey {
        hotkey: Hotkey,
        callback: HotkeyCallback,
    },
    SyntheticTap {
        tap: HyperKeyTap,
        flags: u64,
    },
    Remap {
        generation: u64,
    },
    Shutdown,
}

enum UnifiedTapAction {
    Pass,
    Drop,
    Flags(u64),
    Modifier(u64),
    Tap {
        flags: u64,
        tap: HyperKeyTap,
    },
    Remap {
        generation: u64,
    },
    Hotkey {
        hotkey: Hotkey,
        callback: Option<HotkeyCallback>,
    },
}

struct UnifiedTapState {
    gate: Option<HyperKeyGate>,
    origin: Instant,
    hotkey_index: BTreeMap<(u16, Modifiers), Hotkey>,
    hotkey_callback: Option<HotkeyCallback>,
    swallowed_keys: BTreeSet<u16>,
    replaced: BTreeMap<String, Vec<HyperKeyMapping>>,
    remap_generation: u64,
    stopped: bool,
}

struct TapContext {
    state: Mutex<UnifiedTapState>,
    tap_port: TapPort,
    worker_tx: mpsc::Sender<TapWork>,
    remap_pending: AtomicBool,
}

struct ActiveUnifiedTap {
    ctx: Arc<TapContext>,
    runloop: SendRunLoop,
    tap_thread: Option<JoinHandle<()>>,
    worker_thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct UnifiedManager {
    hyper_spec: Option<HyperKeySpec>,
    hotkeys: BTreeSet<Hotkey>,
    hotkey_callback: Option<HotkeyCallback>,
    active: Option<ActiveUnifiedTap>,
}

impl UnifiedManager {
    fn should_run(&self) -> bool {
        self.hyper_spec.is_some() || !self.hotkeys.is_empty()
    }
}

static UNIFIED_TAP: OnceLock<Mutex<UnifiedManager>> = OnceLock::new();
static REMAP_LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn build_hotkey_index(hotkeys: &BTreeSet<Hotkey>) -> BTreeMap<(u16, Modifiers), Hotkey> {
    hotkeys
        .iter()
        .copied()
        .map(|hk| ((hk.key().keycode(), hk.modifiers()), hk))
        .collect()
}

fn process_unified_event(
    st: &mut UnifiedTapState,
    input: HyperKeyEvent,
    flags: u64,
    at_ns: u64,
) -> UnifiedTapAction {
    let decision = match st.gate.as_mut() {
        Some(gate) => gate.decide(input, flags, at_ns),
        None => HyperKeyDecision::Pass,
    };

    let (resulting_flags, injected) = match decision {
        HyperKeyDecision::Pass => (flags, false),
        HyperKeyDecision::Flags(f) => (f, true),
        HyperKeyDecision::Drop => return UnifiedTapAction::Drop,
        HyperKeyDecision::Modifier(f) => return UnifiedTapAction::Modifier(f),
        HyperKeyDecision::Tap { flags: f, tap } => return UnifiedTapAction::Tap { flags: f, tap },
        HyperKeyDecision::Remap => {
            return UnifiedTapAction::Remap {
                generation: st.remap_generation,
            };
        }
    };

    match input {
        HyperKeyEvent::KeyDown {
            keycode,
            autorepeat,
        } => {
            let modifiers = cgflags_to_modifiers(CGEventFlags::from_bits_retain(resulting_flags));
            if let Some(&hotkey) = st.hotkey_index.get(&(keycode, modifiers)) {
                if autorepeat {
                    return UnifiedTapAction::Drop;
                }
                st.swallowed_keys.insert(keycode);
                return UnifiedTapAction::Hotkey {
                    hotkey,
                    callback: st.hotkey_callback.clone(),
                };
            }
            if autorepeat && st.swallowed_keys.contains(&keycode) {
                return UnifiedTapAction::Drop;
            }
        }
        HyperKeyEvent::KeyUp { keycode } => {
            if st.swallowed_keys.remove(&keycode) {
                return UnifiedTapAction::Drop;
            }
        }
        HyperKeyEvent::FlagsChanged { .. } => {}
    }

    if injected {
        UnifiedTapAction::Flags(resulting_flags)
    } else {
        UnifiedTapAction::Pass
    }
}

fn should_claim_now(st: &UnifiedTapState, generation: u64) -> bool {
    !st.stopped
        && st.remap_generation == generation
        && st
            .gate
            .as_ref()
            .is_some_and(|g| g.spec().trigger.is_caps_lock())
}

fn claim_keyboards_for(ctx: &TapContext, generation: u64) {
    let _serial = REMAP_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let should_claim = {
        let st = ctx.state.lock().unwrap_or_else(PoisonError::into_inner);
        should_claim_now(&st, generation)
    };
    if !should_claim {
        return;
    }
    let batch = hid_remap::claim_all_keyboards();
    let should_restore = {
        let mut st = ctx.state.lock().unwrap_or_else(PoisonError::into_inner);
        if should_claim_now(&st, generation) {
            for (id, prior) in batch.newly_claimed {
                st.replaced.entry(id).or_insert(prior);
            }
            for id in batch.adopted {
                st.replaced.entry(id).or_default();
            }
            return;
        }
        batch.newly_claimed
    };
    if !should_restore.is_empty() {
        hid_remap::restore_all_keyboards(&should_restore);
    }
}

fn restore_keyboards_for(ctx: &TapContext) {
    let _serial = REMAP_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let replaced = {
        let mut st = ctx.state.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut st.replaced)
    };
    if !replaced.is_empty() {
        hid_remap::restore_all_keyboards(&replaced);
    }
}

fn post_let_go(gate: &mut HyperKeyGate) {
    if !gate.let_go() {
        return;
    }
    let Some(src) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else {
        return;
    };
    if let Some(ev) = CGEvent::new_keyboard_event(Some(&src), KVK_CONTROL as u16, false) {
        CGEvent::set_type(Some(&ev), CGEventType::FlagsChanged);
        let held = CGEventSource::flags_state(CGEventSourceStateID::HIDSystemState).0;
        let clean = gate.spec().trigger.stripping(held) & !hyper_flags::HYPER;
        CGEvent::set_flags(Some(&ev), CGEventFlags::from_bits_retain(clean));
        CGEvent::set_integer_value_field(Some(&ev), CGEventField::EventSourceUserData, OWN_TAG);
        CGEvent::post(CGEventTapLocation::SessionEventTap, Some(&ev));
    }
}

fn transform_to_modifier(event: &CGEvent, flags: u64) {
    CGEvent::set_type(Some(event), CGEventType::FlagsChanged);
    CGEvent::set_integer_value_field(Some(event), CGEventField::KeyboardEventKeycode, KVK_CONTROL);
    CGEvent::set_flags(Some(event), CGEventFlags::from_bits_retain(flags));
}

fn run_worker(ctx: Arc<TapContext>, rx: mpsc::Receiver<TapWork>) {
    while let Ok(work) = rx.recv() {
        match work {
            TapWork::Hotkey { hotkey, callback } => {
                drop(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                    || callback(hotkey),
                )));
            }
            TapWork::SyntheticTap { tap, flags } => {
                hid_remap::post_synthetic_tap(tap, flags, OWN_TAG);
            }
            TapWork::Remap { generation } => {
                ctx.remap_pending.store(false, Ordering::Release);
                claim_keyboards_for(&ctx, generation);
            }
            TapWork::Shutdown => break,
        }
    }
}

unsafe extern "C-unwind" fn tap_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event_ptr: NonNull<CGEvent>,
    user_info: *mut c_void,
) -> *mut CGEvent {
    if user_info.is_null() {
        return event_ptr.as_ptr();
    }
    // SAFETY: `user_info` points to `Arc<TapContext>` kept alive until after `CFRunLoop::run()` returns.
    let ctx = unsafe { &*(user_info.cast::<TapContext>()) };

    if matches!(
        event_type,
        CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
    ) {
        {
            let mut st = ctx.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(ref mut gate) = st.gate {
                post_let_go(gate);
            }
            st.swallowed_keys.clear();
        }
        // Only auto-reenable after a timeout; do not fight explicit user/system disable.
        if event_type == CGEventType::TapDisabledByTimeout {
            ctx.tap_port.enable();
        }
        return event_ptr.as_ptr();
    }

    // SAFETY: `event_ptr` is a valid `CGEventRef` owned by the event tap callback.
    let event = unsafe { event_ptr.as_ref() };
    if CGEvent::integer_value_field(Some(event), CGEventField::EventSourceUserData) == OWN_TAG {
        return event_ptr.as_ptr();
    }

    let keycode =
        CGEvent::integer_value_field(Some(event), CGEventField::KeyboardEventKeycode) as u16;
    let input = match event_type {
        CGEventType::KeyDown => HyperKeyEvent::KeyDown {
            keycode,
            autorepeat: CGEvent::integer_value_field(
                Some(event),
                CGEventField::KeyboardEventAutorepeat,
            ) != 0,
        },
        CGEventType::KeyUp => HyperKeyEvent::KeyUp { keycode },
        CGEventType::FlagsChanged => HyperKeyEvent::FlagsChanged { keycode },
        _ => return event_ptr.as_ptr(),
    };
    let flags = CGEvent::flags(Some(event)).0;

    let action = {
        let mut st = ctx.state.lock().unwrap_or_else(PoisonError::into_inner);
        let at_ns = if st.gate.as_ref().is_some_and(|g| g.spec().tap.is_some()) {
            st.origin.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64
        } else {
            0
        };
        process_unified_event(&mut st, input, flags, at_ns)
    };

    match action {
        UnifiedTapAction::Pass => event_ptr.as_ptr(),
        UnifiedTapAction::Drop => std::ptr::null_mut(),
        UnifiedTapAction::Flags(new_flags) => {
            CGEvent::set_flags(Some(event), CGEventFlags::from_bits_retain(new_flags));
            event_ptr.as_ptr()
        }
        UnifiedTapAction::Modifier(new_flags) => {
            transform_to_modifier(event, new_flags);
            event_ptr.as_ptr()
        }
        UnifiedTapAction::Tap {
            flags: new_flags,
            tap,
        } => {
            drop(ctx.worker_tx.send(TapWork::SyntheticTap {
                tap,
                flags: new_flags,
            }));
            transform_to_modifier(event, new_flags);
            event_ptr.as_ptr()
        }
        UnifiedTapAction::Remap { generation } => {
            if !ctx.remap_pending.swap(true, Ordering::AcqRel) {
                drop(ctx.worker_tx.send(TapWork::Remap { generation }));
            }
            std::ptr::null_mut()
        }
        UnifiedTapAction::Hotkey { hotkey, callback } => {
            if let Some(callback) = callback {
                drop(ctx.worker_tx.send(TapWork::Hotkey { hotkey, callback }));
            }
            std::ptr::null_mut()
        }
    }
}

fn spawn_unified_tap(manager: &UnifiedManager) -> Result<ActiveUnifiedTap, String> {
    #[expect(
        clippy::disallowed_methods,
        reason = "HyperKey event tap measures tap-vs-hold threshold in monotonic real time"
    )]
    let origin = Instant::now();
    let (worker_tx, worker_rx) = mpsc::channel::<TapWork>();
    let ctx = Arc::new(TapContext {
        state: Mutex::new(UnifiedTapState {
            gate: manager.hyper_spec.map(HyperKeyGate::new),
            origin,
            hotkey_index: build_hotkey_index(&manager.hotkeys),
            hotkey_callback: manager.hotkey_callback.clone(),
            swallowed_keys: BTreeSet::new(),
            replaced: BTreeMap::new(),
            remap_generation: 0,
            stopped: false,
        }),
        tap_port: TapPort::new(),
        worker_tx,
        remap_pending: AtomicBool::new(false),
    });

    let worker_ctx = Arc::clone(&ctx);
    let worker_thread = std::thread::Builder::new()
        .name("gary-input-worker".to_owned())
        .spawn(move || run_worker(worker_ctx, worker_rx))
        .map_err(|e| format!("failed to spawn input worker thread: {e}"))?;

    let mask = (1u64 << CGEventType::KeyDown.0)
        | (1u64 << CGEventType::KeyUp.0)
        | (1u64 << CGEventType::FlagsChanged.0);
    let (runloop, tap_thread) = match event_tap::spawn_event_tap(
        "input",
        event_tap::TapConfig {
            location: CGEventTapLocation::HIDEventTap,
            placement: CGEventTapPlacement::HeadInsertEventTap,
            options: CGEventTapOptions::Default,
            mask,
            create_error: "CGEventTapCreate failed (Accessibility permission required)",
        },
        tap_callback,
        Arc::clone(&ctx),
        |c: &TapContext, port| c.tap_port.set(port),
    ) {
        Ok(pair) => pair,
        Err(err) => {
            drop(ctx.worker_tx.send(TapWork::Shutdown));
            drop(worker_thread.join());
            return Err(err);
        }
    };

    if manager
        .hyper_spec
        .is_some_and(|spec| spec.trigger.is_caps_lock())
    {
        claim_keyboards_for(&ctx, 0);
    }

    Ok(ActiveUnifiedTap {
        ctx,
        runloop,
        tap_thread: Some(tap_thread),
        worker_thread: Some(worker_thread),
    })
}

fn stop_active(mut active: ActiveUnifiedTap) {
    {
        let mut st = active
            .ctx
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        st.stopped = true;
        st.remap_generation = st.remap_generation.wrapping_add(1);
        st.swallowed_keys.clear();
        if let Some(ref mut gate) = st.gate {
            post_let_go(gate);
        }
    }
    active.runloop.stop();
    if let Some(th) = active.tap_thread.take() {
        drop(th.join());
    }
    drop(active.ctx.worker_tx.send(TapWork::Shutdown));
    if let Some(th) = active.worker_thread.take() {
        drop(th.join());
    }
    restore_keyboards_for(&active.ctx);
}

fn reconcile_manager(manager: &mut UnifiedManager) -> Result<(), String> {
    if !manager.should_run() {
        if let Some(active) = manager.active.take() {
            stop_active(active);
        }
        return Ok(());
    }

    let Some(ref active) = manager.active else {
        let active = spawn_unified_tap(manager)?;
        manager.active = Some(active);
        return Ok(());
    };

    let remap_action = {
        let mut st = active
            .ctx
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let old_caps = st
            .gate
            .as_ref()
            .is_some_and(|g| g.spec().trigger.is_caps_lock());
        let new_caps = manager.hyper_spec.is_some_and(|s| s.trigger.is_caps_lock());
        match (st.gate.as_mut(), manager.hyper_spec) {
            (Some(gate), Some(new_spec)) => {
                if gate.spec().trigger != new_spec.trigger {
                    post_let_go(gate);
                }
                gate.set_spec(new_spec);
            }
            (Some(gate), None) => {
                post_let_go(gate);
                st.gate = None;
            }
            (None, Some(new_spec)) => {
                st.gate = Some(HyperKeyGate::new(new_spec));
            }
            (None, None) => {}
        }
        st.hotkey_index = build_hotkey_index(&manager.hotkeys);
        st.hotkey_callback = manager.hotkey_callback.clone();
        (old_caps != new_caps).then(|| {
            st.remap_generation = st.remap_generation.wrapping_add(1);
            (new_caps, st.remap_generation)
        })
    };

    match remap_action {
        Some((true, generation)) => claim_keyboards_for(&active.ctx, generation),
        Some((false, _)) => restore_keyboards_for(&active.ctx),
        None => {}
    }
    Ok(())
}

/// Activates, updates, or releases the native Hyper key state inside the unified `HIDEventTap`.
pub fn set_hyperkey(spec: Option<HyperKeySpec>) -> Result<(), String> {
    let slot = UNIFIED_TAP.get_or_init(|| Mutex::new(UnifiedManager::default()));
    let mut manager = slot
        .lock()
        .map_err(|_| "input event tap state lock poisoned".to_owned())?;
    manager.hyper_spec = spec;
    reconcile_manager(&mut manager)
}

/// Installs, updates, or clears global hotkey interception inside the unified `HIDEventTap`.
pub fn set_global_hotkeys(
    hotkeys: BTreeSet<Hotkey>,
    on_press: Option<HotkeyCallback>,
) -> Result<(), String> {
    let slot = UNIFIED_TAP.get_or_init(|| Mutex::new(UnifiedManager::default()));
    let mut manager = slot
        .lock()
        .map_err(|_| "input event tap state lock poisoned".to_owned())?;
    manager.hotkeys = hotkeys;
    manager.hotkey_callback = on_press;
    reconcile_manager(&mut manager)
}

/// Re-enables the active unified `HIDEventTap` port and schedules a HID keyboard Caps Lock -> F18
/// remap pass on the input worker thread after system wake or keyboard hotplug.
///
/// No-op when no unified input tap is currently active.
pub fn refresh_after_wake() -> Result<(), String> {
    let Some(slot) = UNIFIED_TAP.get() else {
        return Ok(());
    };
    let manager = slot
        .lock()
        .map_err(|_| "input event tap state lock poisoned".to_owned())?;
    let Some(ref active) = manager.active else {
        return Ok(());
    };
    active.ctx.tap_port.enable();
    let generation = {
        let st = active
            .ctx
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (!st.stopped
            && st
                .gate
                .as_ref()
                .is_some_and(|g| g.spec().trigger.is_caps_lock()))
        .then_some(st.remap_generation)
    };
    if let Some(generation) = generation
        && !active.ctx.remap_pending.swap(true, Ordering::AcqRel)
    {
        drop(active.ctx.worker_tx.send(TapWork::Remap { generation }));
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use gary_types::{F18_KEYCODE, HyperKeyTrigger};

    use super::*;

    fn test_state(hyper: Option<HyperKeySpec>, hotkeys: &[&str]) -> UnifiedTapState {
        let hk_set: BTreeSet<Hotkey> = hotkeys
            .iter()
            .map(|raw| Hotkey::parse(raw).expect("parse hotkey"))
            .collect();
        #[allow(clippy::disallowed_methods)]
        let origin = Instant::now();
        UnifiedTapState {
            gate: hyper.map(HyperKeyGate::new),
            origin,
            hotkey_index: build_hotkey_index(&hk_set),
            hotkey_callback: Some(Arc::new(|_| {})),
            swallowed_keys: BTreeSet::new(),
            replaced: BTreeMap::new(),
            remap_generation: 0,
            stopped: false,
        }
    }

    #[test]
    fn hyper_chord_matches_hotkey_and_swallows_paired_keyup_even_after_trigger_release() {
        let spec = HyperKeySpec {
            trigger: HyperKeyTrigger::CapsLock,
            tap: None,
            modifiers: Modifiers::HYPER,
            tap_threshold_ms: 200,
        };
        let mut st = test_state(Some(spec), &["hyper+return"]);
        let ret = Hotkey::parse("hyper+return").expect("parse");

        let down_f18 = process_unified_event(
            &mut st,
            HyperKeyEvent::KeyDown {
                keycode: F18_KEYCODE,
                autorepeat: false,
            },
            0,
            0,
        );
        assert!(matches!(down_f18, UnifiedTapAction::Modifier(f) if f & hyper_flags::HYPER != 0));

        let down_ret = process_unified_event(
            &mut st,
            HyperKeyEvent::KeyDown {
                keycode: ret.key().keycode(),
                autorepeat: false,
            },
            0,
            10,
        );
        assert!(matches!(down_ret, UnifiedTapAction::Hotkey { hotkey, .. } if hotkey == ret));

        let repeat_ret = process_unified_event(
            &mut st,
            HyperKeyEvent::KeyDown {
                keycode: ret.key().keycode(),
                autorepeat: true,
            },
            0,
            20,
        );
        assert!(matches!(repeat_ret, UnifiedTapAction::Drop));

        // Release Hyper BEFORE releasing Return: paired KeyUp(Return) must still be swallowed.
        let up_f18 = process_unified_event(
            &mut st,
            HyperKeyEvent::KeyUp {
                keycode: F18_KEYCODE,
            },
            0,
            30,
        );
        assert!(matches!(up_f18, UnifiedTapAction::Modifier(0)));

        let up_ret = process_unified_event(
            &mut st,
            HyperKeyEvent::KeyUp {
                keycode: ret.key().keycode(),
            },
            0,
            40,
        );
        assert!(matches!(up_ret, UnifiedTapAction::Drop));
        assert!(st.swallowed_keys.is_empty());

        // Subsequent plain Return passes through normally.
        let plain_ret = process_unified_event(
            &mut st,
            HyperKeyEvent::KeyDown {
                keycode: ret.key().keycode(),
                autorepeat: false,
            },
            0,
            50,
        );
        assert!(matches!(plain_ret, UnifiedTapAction::Pass));
    }

    #[test]
    fn hotkey_without_hyper_matches_and_swallows_key_pair() {
        let mut st = test_state(None, &["cmd+space"]);
        let cmd_space = Hotkey::parse("cmd+space").expect("parse");

        let down = process_unified_event(
            &mut st,
            HyperKeyEvent::KeyDown {
                keycode: cmd_space.key().keycode(),
                autorepeat: false,
            },
            CGEventFlags::MaskCommand.0,
            0,
        );
        assert!(matches!(down, UnifiedTapAction::Hotkey { hotkey, .. } if hotkey == cmd_space));

        // Paired KeyUp even without Cmd still held is swallowed.
        let up = process_unified_event(
            &mut st,
            HyperKeyEvent::KeyUp {
                keycode: cmd_space.key().keycode(),
            },
            0,
            10,
        );
        assert!(matches!(up, UnifiedTapAction::Drop));
    }

    #[test]
    fn worker_executes_hotkey_callbacks_serially_without_spawning_per_event() {
        let (tx, rx) = mpsc::channel();
        #[allow(clippy::disallowed_methods)]
        let origin = Instant::now();
        let ctx = Arc::new(TapContext {
            state: Mutex::new(UnifiedTapState {
                gate: None,
                origin,
                hotkey_index: BTreeMap::new(),
                hotkey_callback: None,
                swallowed_keys: BTreeSet::new(),
                replaced: BTreeMap::new(),
                remap_generation: 0,
                stopped: false,
            }),
            tap_port: TapPort::new(),
            worker_tx: tx.clone(),
            remap_pending: AtomicBool::new(false),
        });
        let worker_ctx = Arc::clone(&ctx);
        let worker = std::thread::spawn(move || run_worker(worker_ctx, rx));

        let count = Arc::new(AtomicUsize::new(0));
        let hk = Hotkey::parse("cmd+space").expect("parse");
        for _ in 0..8 {
            let c = Arc::clone(&count);
            tx.send(TapWork::Hotkey {
                hotkey: hk,
                callback: Arc::new(move |_| {
                    c.fetch_add(1, Ordering::Relaxed);
                }),
            })
            .expect("send");
        }
        tx.send(TapWork::Shutdown).expect("shutdown");
        worker.join().expect("join");
        assert_eq!(count.load(Ordering::Relaxed), 8);
    }

    #[test]
    fn refresh_after_wake_is_noop_when_inactive() {
        assert_eq!(refresh_after_wake(), Ok(()));
    }
}
