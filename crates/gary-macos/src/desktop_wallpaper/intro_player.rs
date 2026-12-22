#![allow(unsafe_code)]

//! Zero-idle-cost `AVPlayerLayer` one-shot muted intro `.mp4` player over the virtual desktop.

use std::cell::RefCell;
use std::sync::{Condvar, Mutex, OnceLock};
use std::thread;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{MainThreadMarker, msg_send};
use objc2_app_kit::NSWorkspace;
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSString, NSURL};

use super::intro_fetch::resolve_or_fetch_intro;
use super::intro_state::{IntroEffect, IntroEvent, IntroPlaybackMachine};
use super::{dispatch_main, with_desktop_host_layers};

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVLayerVideoGravityResizeAspectFill: *const NSString;
    static AVPlayerItemDidPlayToEndTimeNotification: *const NSString;
    static AVPlayerItemFailedToPlayToEndTimeNotification: *const NSString;
}

const CA_LAYER_WIDTH_SIZABLE: usize = 1 << 1;
const CA_LAYER_HEIGHT_SIZABLE: usize = 1 << 4;
const AV_PLAYER_ACTION_PAUSE: isize = 1;

static INTRO_MACHINE: Mutex<IntroPlaybackMachine> = Mutex::new(IntroPlaybackMachine::new());
static INTRO_FETCH_QUEUE: OnceLock<IntroFetchQueue> = OnceLock::new();

struct IntroFetchQueue {
    pending: Mutex<Option<(u64, String)>>,
    cv: Condvar,
}

impl IntroFetchQueue {
    fn global() -> &'static Self {
        INTRO_FETCH_QUEUE.get_or_init(|| {
            let q = Self {
                pending: Mutex::new(None),
                cv: Condvar::new(),
            };
            drop(
                thread::Builder::new()
                    .name("gary-wallpaper-intro-fetch".to_owned())
                    .spawn(intro_fetch_loop),
            );
            q
        })
    }

    fn enqueue(&self, generation: u64, wallpaper_path: String) {
        let guard = self.pending.lock();
        if let Ok(mut slot) = guard {
            *slot = Some((generation, wallpaper_path));
            self.cv.notify_one();
        }
    }
}

struct IntroController {
    active_player: Option<Retained<AnyObject>>,
    active_layers: Vec<Retained<AnyObject>>,
    item_observers: Vec<Retained<AnyObject>>,
    system_observers: Vec<(Retained<AnyObject>, Retained<AnyObject>)>,
}

thread_local! {
    static INTRO_CTRL: RefCell<Option<IntroController>> = const { RefCell::new(None) };
}

fn intro_fetch_loop() {
    let q = IntroFetchQueue::global();
    loop {
        let job = {
            let guard = q.pending.lock();
            let Ok(mut slot) = guard else {
                return;
            };
            while slot.is_none() {
                slot = match q.cv.wait(slot) {
                    Ok(s) => s,
                    Err(_) => return,
                };
            }
            slot.take()
        };
        let Some((generation, wallpaper_path)) = job else {
            continue;
        };
        let resolved =
            resolve_or_fetch_intro(&wallpaper_path).map(|p| p.to_string_lossy().into_owned());
        dispatch_main(move || on_fetch_complete(generation, resolved));
    }
}

fn on_fetch_complete(generation: u64, resolved: Option<String>) {
    let Some(_mtm) = MainThreadMarker::new() else {
        return;
    };
    let (effects, became_idle) = {
        let guard = INTRO_MACHINE.lock();
        let Ok(mut m) = guard else {
            return;
        };
        let fx = match resolved {
            Some(intro_path) => m.step(IntroEvent::FetchReady {
                generation,
                intro_path,
            }),
            None => m.step(IntroEvent::FetchUnavailable { generation }),
        };
        (
            fx,
            matches!(m.phase(), super::intro_state::IntroPhase::Idle),
        )
    };
    apply_intro_effects_on_main(effects);
    if became_idle {
        super::notify_intro_ended();
    }
}

fn on_playback_ended(generation: u64) {
    let (effects, became_idle) = {
        let guard = INTRO_MACHINE.lock();
        let Ok(mut m) = guard else {
            return;
        };
        let fx = m.step(IntroEvent::PlaybackEnded { generation });
        (
            fx,
            matches!(m.phase(), super::intro_state::IntroPhase::Idle),
        )
    };
    apply_intro_effects_on_main(effects);
    if became_idle {
        super::notify_intro_ended();
    }
}

fn replay_active_intro() {
    let last = {
        let guard = INTRO_MACHINE.lock();
        guard
            .ok()
            .and_then(|m| m.last_wallpaper_path().map(str::to_owned))
    };
    if let Some(path) = last {
        trigger_intro(&path);
    }
}

fn remove_observer(center: &AnyObject, observer: &AnyObject) {
    // SAFETY: `center` is an `NSNotificationCenter` and `observer` is its registered token.
    unsafe {
        let _: () = msg_send![center, removeObserver: observer];
    }
}

fn add_notification_observer(
    center: *mut AnyObject,
    name: &NSString,
    object: Option<&AnyObject>,
    callback: impl Fn() + 'static,
) -> Option<Retained<AnyObject>> {
    if center.is_null() {
        return None;
    }
    let block = RcBlock::new(move |_note: *mut AnyObject| {
        callback();
    });
    let obj_ptr: *const AnyObject = object.map_or(std::ptr::null(), std::ptr::from_ref);
    let nil_queue: *const AnyObject = std::ptr::null();
    // SAFETY: `center` is a non-null `NSNotificationCenter`, `name` is valid, `obj_ptr` is either
    // null or valid for registration, and `block` is copied by Foundation.
    unsafe {
        let token: Option<Retained<AnyObject>> = msg_send![
            center,
            addObserverForName: name,
            object: obj_ptr,
            queue: nil_queue,
            usingBlock: &*block
        ];
        token
    }
}

/// Returns `true` when no intro `.mp4` fetch or playback is active.
pub(crate) fn is_intro_idle() -> bool {
    let guard = INTRO_MACHINE.lock();
    guard
        .ok()
        .is_none_or(|m| matches!(m.phase(), super::intro_state::IntroPhase::Idle))
}

/// Registers unlock, display-wake, and active-Space observers once on the main thread.
pub(crate) fn ensure_system_observers(_mtm: MainThreadMarker) {
    INTRO_CTRL.with(|cell| {
        let mut opt = cell.borrow_mut();
        let ctrl = opt.get_or_insert_with(|| IntroController {
            active_player: None,
            active_layers: Vec::new(),
            item_observers: Vec::new(),
            system_observers: Vec::new(),
        });
        if !ctrl.system_observers.is_empty() {
            return;
        }
        if let Some(dist_cls) = AnyClass::get(c"NSDistributedNotificationCenter") {
            // SAFETY: Standard Foundation class method returning the shared distributed center.
            let dist_center: *mut AnyObject = unsafe { msg_send![dist_cls, defaultCenter] };
            let unlock_name = NSString::from_str("com.apple.screenIsUnlocked");
            if let Some(token) = add_notification_observer(dist_center, &unlock_name, None, || {
                dispatch_main(replay_active_intro);
            }) {
                // SAFETY: `dist_center` is non-null and alive for the process lifetime.
                if let Some(retained_center) = unsafe { Retained::retain(dist_center) } {
                    ctrl.system_observers.push((retained_center, token));
                }
            }
        }
        let ws = NSWorkspace::sharedWorkspace();
        // SAFETY: `notificationCenter` returns AppKit's shared workspace notification center.
        let ws_center: *mut AnyObject = unsafe { msg_send![&*ws, notificationCenter] };
        let wake_name = NSString::from_str("NSWorkspaceScreensDidWakeNotification");
        if let Some(token) = add_notification_observer(ws_center, &wake_name, None, || {
            dispatch_main(replay_active_intro);
        }) {
            // SAFETY: `ws_center` is non-null and alive for the process lifetime.
            if let Some(retained_center) = unsafe { Retained::retain(ws_center) } {
                ctrl.system_observers.push((retained_center, token));
            }
        }
        let space_name = NSString::from_str("NSWorkspaceActiveSpaceDidChangeNotification");
        if let Some(token) = add_notification_observer(ws_center, &space_name, None, || {
            dispatch_main(super::sync_active_space_wallpaper);
        }) {
            // SAFETY: `ws_center` is non-null and alive for the process lifetime.
            if let Some(retained_center) = unsafe { Retained::retain(ws_center) } {
                ctrl.system_observers.push((retained_center, token));
            }
        }
    });
}

fn stop_playback_on_main() {
    INTRO_CTRL.with(|cell| {
        let mut opt = cell.borrow_mut();
        let Some(ctrl) = opt.as_mut() else {
            return;
        };
        if !ctrl.item_observers.is_empty()
            && let Some(nc_cls) = AnyClass::get(c"NSNotificationCenter")
        {
            // SAFETY: Standard Foundation class method returning the default notification center.
            let nc: *mut AnyObject = unsafe { msg_send![nc_cls, defaultCenter] };
            if !nc.is_null() {
                for observer in ctrl.item_observers.drain(..) {
                    // SAFETY: `nc` is the non-null default `NSNotificationCenter`.
                    unsafe {
                        remove_observer(&*nc, &observer);
                    }
                }
            }
        }
        if let Some(player) = ctrl.active_player.take() {
            // SAFETY: `player` is our retained `AVPlayer`.
            unsafe {
                let _: () = msg_send![&*player, pause];
            }
        }
        for pl in ctrl.active_layers.drain(..) {
            let nil_player: *const AnyObject = std::ptr::null();
            // SAFETY: `pl` is our retained `AVPlayerLayer`.
            unsafe {
                let _: () = msg_send![&*pl, setPlayer: nil_player];
                let _: () = msg_send![&*pl, removeFromSuperlayer];
            }
        }
    });
}

fn start_playback_on_main(generation: u64, intro_path: &str) {
    stop_playback_on_main();
    if let Some(mtm) = MainThreadMarker::new() {
        super::notify_intro_started(mtm);
    }
    let (Some(item_cls), Some(player_cls), Some(layer_cls), Some(nc_cls)) = (
        AnyClass::get(c"AVPlayerItem"),
        AnyClass::get(c"AVPlayer"),
        AnyClass::get(c"AVPlayerLayer"),
        AnyClass::get(c"NSNotificationCenter"),
    ) else {
        on_playback_ended(generation);
        return;
    };
    let ns_path = NSString::from_str(intro_path);
    let url = NSURL::fileURLWithPath_isDirectory(&ns_path, false);
    // SAFETY: Standard `AVFoundation` factory selectors with valid retained arguments.
    let (item, player): (Option<Retained<AnyObject>>, Option<Retained<AnyObject>>) = unsafe {
        let item: Option<Retained<AnyObject>> = msg_send![item_cls, playerItemWithURL: &*url];
        let player = item.as_ref().and_then(|it| {
            let p: Option<Retained<AnyObject>> = msg_send![player_cls, playerWithPlayerItem: &**it];
            p
        });
        (item, player)
    };
    let (Some(item), Some(player)) = (item, player) else {
        on_playback_ended(generation);
        return;
    };
    // SAFETY: `player` is a valid `AVPlayer`.
    unsafe {
        let _: () = msg_send![&*player, setMuted: true];
        let _: () = msg_send![&*player, setActionAtItemEnd: AV_PLAYER_ACTION_PAUSE];
    }

    let mut attached_layers = Vec::new();
    with_desktop_host_layers(|host_layers| {
        for &host_layer in host_layers {
            if host_layer.is_null() {
                continue;
            }
            // SAFETY: `host_layer` is a valid `CALayer` owned by an active desktop `NSWindow`.
            unsafe {
                let bounds: CGRect = msg_send![host_layer, bounds];
                let pl: Option<Retained<AnyObject>> =
                    msg_send![layer_cls, playerLayerWithPlayer: &*player];
                if let Some(pl) = pl {
                    let _: () = msg_send![&*pl, setFrame: bounds];
                    if !AVLayerVideoGravityResizeAspectFill.is_null() {
                        let _: () = msg_send![
                            &*pl,
                            setVideoGravity: AVLayerVideoGravityResizeAspectFill
                        ];
                    }
                    let _: () = msg_send![
                        &*pl,
                        setAutoresizingMask: CA_LAYER_WIDTH_SIZABLE | CA_LAYER_HEIGHT_SIZABLE
                    ];
                    let _: () = msg_send![host_layer, addSublayer: &*pl];
                    attached_layers.push(pl);
                }
            }
        }
    });

    if attached_layers.is_empty() {
        on_playback_ended(generation);
        return;
    }

    let mut item_observers = Vec::new();
    // SAFETY: Static `AVFoundation` notification names and default `NSNotificationCenter`.
    unsafe {
        let nc: *mut AnyObject = msg_send![nc_cls, defaultCenter];
        for notif_ptr in [
            AVPlayerItemDidPlayToEndTimeNotification,
            AVPlayerItemFailedToPlayToEndTimeNotification,
        ] {
            if !notif_ptr.is_null()
                && let Some(obs) =
                    add_notification_observer(nc, &*notif_ptr, Some(&*item), move || {
                        dispatch_main(move || on_playback_ended(generation))
                    })
            {
                item_observers.push(obs);
            }
        }
    }

    INTRO_CTRL.with(|cell| {
        let mut opt = cell.borrow_mut();
        let ctrl = opt.get_or_insert_with(|| IntroController {
            active_player: None,
            active_layers: Vec::new(),
            item_observers: Vec::new(),
            system_observers: Vec::new(),
        });
        ctrl.active_player = Some(player.clone());
        ctrl.active_layers = attached_layers;
        ctrl.item_observers = item_observers;
    });

    // SAFETY: `player` is retained in `INTRO_CTRL` and muted with layers attached.
    unsafe {
        let _: () = msg_send![&*player, play];
    }
}

fn apply_intro_effects_on_main(effects: Vec<IntroEffect>) {
    for fx in effects {
        match fx {
            IntroEffect::StartFetch {
                generation,
                wallpaper_path,
            } => IntroFetchQueue::global().enqueue(generation, wallpaper_path),
            IntroEffect::StartPlayback {
                generation,
                intro_path,
            } => start_playback_on_main(generation, &intro_path),
            IntroEffect::StopPlayback => stop_playback_on_main(),
        }
    }
}

/// Triggers a lazy one-shot intro `.mp4` fetch/playback for `wallpaper_path`.
pub(crate) fn trigger_intro(wallpaper_path: &str) {
    let effects = {
        let guard = INTRO_MACHINE.lock();
        guard
            .ok()
            .map(|mut m| {
                m.step(IntroEvent::TriggerIntro {
                    wallpaper_path: wallpaper_path.to_owned(),
                })
            })
            .unwrap_or_default()
    };
    if MainThreadMarker::new().is_some() {
        apply_intro_effects_on_main(effects);
    } else {
        dispatch_main(move || apply_intro_effects_on_main(effects));
    }
}

/// Cancels any in-flight intro fetch or active `AVPlayerLayer` playback.
pub(crate) fn cancel_intro() {
    let (effects, was_active) = {
        let guard = INTRO_MACHINE.lock();
        guard
            .ok()
            .map(|mut m| {
                let active = !matches!(m.phase(), super::intro_state::IntroPhase::Idle);
                (m.step(IntroEvent::Cancel), active)
            })
            .unwrap_or_default()
    };
    if MainThreadMarker::new().is_some() {
        apply_intro_effects_on_main(effects);
        if was_active {
            super::notify_intro_ended();
        }
    } else {
        dispatch_main(move || {
            apply_intro_effects_on_main(effects);
            if was_active {
                super::notify_intro_ended();
            }
        });
    }
}
