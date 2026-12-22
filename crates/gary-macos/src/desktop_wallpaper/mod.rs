#![allow(unsafe_code)]

//! Hybrid `kCGDesktopWindowLevel + 1` virtual desktop wallpaper controller on macOS.
//!
//! Renders an instant `0.35s` CoreAnimation fade crossfade across all Spaces (`0%` idle CPU,
//! native Liquid Glass refraction preserved) and coalesces Lock-Screen `NSWorkspace` updates
//! onto a `400ms`-debounced background scheduler.

mod intro_fetch;
mod intro_player;
pub mod intro_state;
pub mod state;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::sync::{Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSImage, NSScreen, NSWindow, NSWindowCollectionBehavior,
    NSWindowStyleMask,
};
use objc2_core_foundation::{
    CFRetained, CFRunLoop, CGPoint, CGRect, CGSize, kCFRunLoopCommonModes,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImage,
    CGImageAlphaInfo, CGImageByteOrderInfo, CGWindowLevelForKey, CGWindowLevelKey,
};
use objc2_foundation::{NSNumber, NSString};

use state::{
    DesktopWallpaperMachine, MAX_BACKDROP_DECODE_SIDE_PX, ScreenFrame, VIRTUAL_RELEASE_GRACE_MS,
    WallpaperEffect, WallpaperEvent, WallpaperPhase,
};

const CROSSFADE_SECS: f64 = 0.35;
const NATIVE_SYNC_DEBOUNCE: Duration = Duration::from_millis(400);
const VIRTUAL_RELEASE_GRACE: Duration = Duration::from_millis(VIRTUAL_RELEASE_GRACE_MS);

struct SendCgImage(CFRetained<CGImage>);

// SAFETY: Immutable `CGImage` instances are documented thread-safe by Apple Core Graphics.
unsafe impl Send for SendCgImage {}
// SAFETY: Immutable `CGImage` instances may be shared across threads safely.
unsafe impl Sync for SendCgImage {}

static MACHINE: Mutex<DesktopWallpaperMachine> = Mutex::new(DesktopWallpaperMachine::new());
static ACTIVE_PATH: Mutex<Option<String>> = Mutex::new(None);
static DECODE_QUEUE: OnceLock<DecodeQueue> = OnceLock::new();
static NATIVE_SYNC_QUEUE: OnceLock<NativeSyncQueue> = OnceLock::new();
static RELEASE_QUEUE: OnceLock<ReleaseQueue> = OnceLock::new();

struct DecodeQueue {
    pending: Mutex<Option<(u64, String, u32)>>,
    cv: Condvar,
}

impl DecodeQueue {
    fn global() -> &'static Self {
        DECODE_QUEUE.get_or_init(|| {
            let q = Self {
                pending: Mutex::new(None),
                cv: Condvar::new(),
            };
            drop(
                thread::Builder::new()
                    .name("gary-wallpaper-decode".to_owned())
                    .spawn(decode_worker_loop),
            );
            q
        })
    }

    fn enqueue(&self, generation: u64, path: String, max_side_px: u32) {
        let guard = self.pending.lock();
        if let Ok(mut slot) = guard {
            *slot = Some((generation, path, max_side_px));
            self.cv.notify_one();
        }
    }
}

struct NativeSyncQueue {
    pending: Mutex<Option<(u64, String, Instant)>>,
    cv: Condvar,
}

impl NativeSyncQueue {
    fn global() -> &'static Self {
        NATIVE_SYNC_QUEUE.get_or_init(|| {
            let q = Self {
                pending: Mutex::new(None),
                cv: Condvar::new(),
            };
            drop(
                thread::Builder::new()
                    .name("gary-wallpaper-native-sync".to_owned())
                    .spawn(native_sync_worker_loop),
            );
            q
        })
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "live OS debounce timer coalescing Lock-Screen NSWorkspace sync"
    )]
    fn schedule(&self, generation: u64, path: String) {
        let due = Instant::now() + NATIVE_SYNC_DEBOUNCE;
        let guard = self.pending.lock();
        if let Ok(mut slot) = guard {
            *slot = Some((generation, path, due));
            self.cv.notify_one();
        }
    }
}

struct DesktopController {
    windows: BTreeMap<u32, Retained<NSWindow>>,
    last_image: Option<CFRetained<CGImage>>,
}

thread_local! {
    static CONTROLLER: RefCell<Option<DesktopController>> = const { RefCell::new(None) };
}

/// Returns the wallpaper path currently displayed by the virtual desktop layer, if any.
#[must_use]
pub fn active_wallpaper_path() -> Option<String> {
    let guard = ACTIVE_PATH.lock();
    guard.ok().and_then(|g| g.clone())
}

fn dispatch_main(f: impl FnOnce() + 'static) {
    let Some(main_rl) = CFRunLoop::main() else {
        return;
    };
    let cell = RefCell::new(Some(f));
    let block = RcBlock::new(move || {
        if let Ok(mut slot) = cell.try_borrow_mut()
            && let Some(job) = slot.take()
        {
            job();
        }
    });
    // SAFETY: `main_rl` is the retained main `CFRunLoop`, `kCFRunLoopCommonModes` is static,
    // and `block` is retained by CoreFoundation until invocation completes.
    unsafe {
        main_rl.perform_block(kCFRunLoopCommonModes.map(|m| m.as_ref()), Some(&block));
    }
    main_rl.wake_up();
}

fn decode_scaled_cgimage(path: &str, max_side_px: u32) -> Option<SendCgImage> {
    objc2::rc::autoreleasepool(|_| {
        let ns_path = NSString::from_str(path);
        let img = NSImage::initWithContentsOfFile(NSImage::alloc(), &ns_path)?;
        // SAFETY: Passing null rect/context/hints retrieves the image's default `CGImage`.
        let src =
            unsafe { img.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) }?;
        let src_w = CGImage::width(Some(&src));
        let src_h = CGImage::height(Some(&src));
        if src_w == 0 || src_h == 0 {
            return None;
        }
        let cap = max_side_px.clamp(1, MAX_BACKDROP_DECODE_SIDE_PX) as usize;
        let longest = src_w.max(src_h);
        let (dst_w, dst_h) = if longest > cap {
            let scale = cap as f64 / longest as f64;
            (
                ((src_w as f64 * scale).round() as usize).max(1),
                ((src_h as f64 * scale).round() as usize).max(1),
            )
        } else {
            (src_w, src_h)
        };
        let cs = CGColorSpace::new_device_rgb()?;
        let bitmap_info =
            CGImageByteOrderInfo::Order32Little.0 | CGImageAlphaInfo::PremultipliedFirst.0;
        // SAFETY: Passing null data lets CoreGraphics allocate and own the bitmap backing buffer.
        let ctx = unsafe {
            CGBitmapContextCreate(
                std::ptr::null_mut(),
                dst_w,
                dst_h,
                8,
                dst_w.saturating_mul(4),
                Some(&cs),
                bitmap_info,
            )
        }?;
        let rect = CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(dst_w as f64, dst_h as f64),
        );
        CGContext::draw_image(Some(&ctx), rect, Some(&src));
        let out = CGBitmapContextCreateImage(Some(&ctx))?;
        Some(SendCgImage(out))
    })
}

fn decode_worker_loop() {
    let q = DecodeQueue::global();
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
        let Some((generation, path, max_side_px)) = job else {
            continue;
        };
        let decoded = decode_scaled_cgimage(&path, max_side_px);
        dispatch_main(move || on_decode_complete(generation, path, decoded));
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "live OS debounce timer coalescing Lock-Screen NSWorkspace sync"
)]
fn native_sync_worker_loop() {
    let q = NativeSyncQueue::global();
    loop {
        let due_job = {
            let guard = q.pending.lock();
            let Ok(mut slot) = guard else {
                return;
            };
            loop {
                let Some((_, _, due)) = slot.as_ref() else {
                    slot = match q.cv.wait(slot) {
                        Ok(s) => s,
                        Err(_) => return,
                    };
                    continue;
                };
                let now = Instant::now();
                if now >= *due {
                    break slot.take();
                }
                let wait_for = *due - now;
                slot = match q.cv.wait_timeout(slot, wait_for) {
                    Ok((s, _)) => s,
                    Err(_) => return,
                };
            }
        };
        let Some((generation, path, _)) = due_job else {
            continue;
        };
        dispatch_main(move || {
            if let Err(err) = crate::wallpaper::set_wallpaper_native_on_main(&path) {
                eprintln!("gary-macos: native Lock-Screen wallpaper sync failed: {err}");
            }
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let effects = {
                let guard = MACHINE.lock();
                guard
                    .ok()
                    .map(|mut m| m.step(WallpaperEvent::NativeSyncFinished { generation }))
                    .unwrap_or_default()
            };
            apply_effects_on_main(mtm, effects, None);
        });
    }
}

struct ReleaseQueue {
    pending: Mutex<Option<(u64, Instant)>>,
    cv: Condvar,
}

impl ReleaseQueue {
    fn global() -> &'static Self {
        RELEASE_QUEUE.get_or_init(|| {
            let q = Self {
                pending: Mutex::new(None),
                cv: Condvar::new(),
            };
            drop(
                thread::Builder::new()
                    .name("gary-wallpaper-release".to_owned())
                    .spawn(release_worker_loop),
            );
            q
        })
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "live OS timer delaying virtual wallpaper release for WallpaperAgent crossfade"
    )]
    fn schedule(&self, token: u64) {
        let due = Instant::now() + VIRTUAL_RELEASE_GRACE;
        let guard = self.pending.lock();
        if let Ok(mut slot) = guard {
            *slot = Some((token, due));
            self.cv.notify_one();
        }
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "live OS timer delaying virtual wallpaper release for WallpaperAgent crossfade"
)]
fn release_worker_loop() {
    let q = ReleaseQueue::global();
    loop {
        let fired = {
            let guard = q.pending.lock();
            let Ok(mut slot) = guard else {
                return;
            };
            loop {
                let Some((_, due)) = slot.as_ref() else {
                    slot = match q.cv.wait(slot) {
                        Ok(s) => s,
                        Err(_) => return,
                    };
                    continue;
                };
                let now = Instant::now();
                if now >= *due {
                    break slot.take().map(|(tok, _)| tok);
                }
                let wait_for = *due - now;
                slot = match q.cv.wait_timeout(slot, wait_for) {
                    Ok((s, _)) => s,
                    Err(_) => return,
                };
            }
        };
        let Some(token) = fired else {
            continue;
        };
        dispatch_main(move || {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let intro_idle = intro_player::is_intro_idle();
            let effects = {
                let guard = MACHINE.lock();
                guard
                    .ok()
                    .map(|mut m| m.step(WallpaperEvent::ReleaseTimerFired { token, intro_idle }))
                    .unwrap_or_default()
            };
            apply_effects_on_main(mtm, effects, None);
        });
    }
}

fn screen_cg_id(screen: &NSScreen) -> Option<u32> {
    let desc = screen.deviceDescription();
    let key = NSString::from_str("NSScreenNumber");
    let obj = desc.objectForKey(&key)?;
    let num: &NSNumber = obj.downcast_ref::<NSNumber>()?;
    Some(num.unsignedIntValue())
}

fn snapshot_screens(
    mtm: MainThreadMarker,
) -> (Vec<ScreenFrame>, BTreeMap<u32, Retained<NSScreen>>) {
    let mut frames = Vec::new();
    let mut by_id = BTreeMap::new();
    for screen in NSScreen::screens(mtm).iter() {
        let Some(id) = screen_cg_id(&screen) else {
            continue;
        };
        let f = screen.frame();
        frames.push(ScreenFrame {
            id,
            x: f.origin.x,
            y: f.origin.y,
            w: f.size.width,
            h: f.size.height,
        });
        by_id.insert(id, screen.clone());
    }
    (frames, by_id)
}

fn configure_layer_for_image(layer: *mut AnyObject, cg_image: &CGImage, animate: bool) {
    if layer.is_null() {
        return;
    }
    let gravity = NSString::from_str("resizeAspectFill");
    // SAFETY: `layer` is the non-null `CALayer` owned by our `NSView`.
    unsafe {
        let _: () = msg_send![layer, setContentsGravity: &*gravity];
        let _: () = msg_send![layer, setMasksToBounds: true];
    }
    if animate
        && let Some(trans_cls) = AnyClass::get(c"CATransition")
        && let Some(timing_cls) = AnyClass::get(c"CAMediaTimingFunction")
    {
        let fade = NSString::from_str("fade");
        let ease = NSString::from_str("easeInEaseOut");
        let anim_key = NSString::from_str("contents");
        // SAFETY: `CATransition` and `CAMediaTimingFunction` are standard QuartzCore classes
        // linked with AppKit; selectors match documented ObjC signatures.
        unsafe {
            let transition: *mut AnyObject = msg_send![trans_cls, animation];
            if !transition.is_null() {
                let _: () = msg_send![transition, setType: &*fade];
                let _: () = msg_send![transition, setDuration: CROSSFADE_SECS];
                let timing: *mut AnyObject = msg_send![timing_cls, functionWithName: &*ease];
                if !timing.is_null() {
                    let _: () = msg_send![transition, setTimingFunction: timing];
                }
                let _: () = msg_send![layer, addAnimation: transition, forKey: &*anim_key];
            }
        }
    }
    let cg_ptr: *const AnyObject = std::ptr::from_ref(cg_image).cast();
    // SAFETY: `CGImageRef` is toll-free bridged for `CALayer.contents`; `CALayer` retains it.
    unsafe {
        let _: () = msg_send![layer, setContents: cg_ptr];
    }
}

fn create_desktop_window(mtm: MainThreadMarker, screen: &NSScreen) -> Retained<NSWindow> {
    let frame = screen.frame();
    let local = CGRect::new(CGPoint::new(0.0, 0.0), frame.size);
    // SAFETY: Called on main thread (`mtm`) with valid borderless buffered parameters.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer_screen(
            NSWindow::alloc(mtm),
            local,
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
            Some(screen),
        )
    };
    let level = i64::from(CGWindowLevelForKey(CGWindowLevelKey::DesktopWindowLevelKey)) + 1;
    // SAFETY: `setReleasedWhenClosed(false)` prevents double-free since `Retained<NSWindow>` owns it.
    unsafe {
        window.setReleasedWhenClosed(false);
    }
    window.setOpaque(true);
    window.setHasShadow(false);
    window.setIgnoresMouseEvents(true);
    window.setBackgroundColor(Some(&NSColor::blackColor()));
    window.setLevel(level as isize);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    if let Some(view) = window.contentView() {
        view.setWantsLayer(true);
    }
    window.setFrame_display(frame, true);
    window
}

pub(crate) fn with_desktop_host_layers(f: impl FnOnce(&[*mut AnyObject])) {
    CONTROLLER.with(|cell| {
        let opt = cell.borrow();
        let Some(ctrl) = opt.as_ref() else {
            f(&[]);
            return;
        };
        let layers: Vec<*mut AnyObject> = ctrl
            .windows
            .values()
            .filter_map(|win| {
                let view = win.contentView()?;
                // SAFETY: `view` is a valid layer-backed `NSView` owned by our `NSWindow`.
                let layer: *mut AnyObject = unsafe { msg_send![&*view, layer] };
                (!layer.is_null()).then_some(layer)
            })
            .collect();
        f(&layers);
    });
}

fn apply_effects_on_main(
    mtm: MainThreadMarker,
    effects: Vec<WallpaperEffect>,
    img: Option<CFRetained<CGImage>>,
) {
    for fx in effects {
        match fx {
            WallpaperEffect::StartDecode {
                generation,
                path,
                max_side_px,
            } => DecodeQueue::global().enqueue(generation, path, max_side_px),
            WallpaperEffect::ApplyLayerAllScreens { path } => {
                let guard = ACTIVE_PATH.lock();
                if let Ok(mut slot) = guard {
                    *slot = Some(path.clone());
                }
                let (frames, by_id) = snapshot_screens(mtm);
                let _ = {
                    let guard = MACHINE.lock();
                    guard.ok().map(|mut m| {
                        m.step(WallpaperEvent::ScreensChanged {
                            screens: frames.clone(),
                        })
                    })
                };
                CONTROLLER.with(|cell| {
                    let mut opt = cell.borrow_mut();
                    let ctrl = opt.get_or_insert_with(|| DesktopController {
                        windows: BTreeMap::new(),
                        last_image: None,
                    });
                    if let Some(ref cg) = img {
                        ctrl.last_image = Some(cg.clone());
                    }
                    let created = reconcile_controller_windows(mtm, ctrl, &frames, &by_id);
                    if let Some(ref cg) = ctrl.last_image {
                        for (id, win) in &ctrl.windows {
                            if created.contains(id) {
                                continue;
                            }
                            if let Some(view) = win.contentView() {
                                // SAFETY: `view` is a valid layer-backed `NSView`.
                                let layer: *mut AnyObject = unsafe { msg_send![&*view, layer] };
                                configure_layer_for_image(layer, cg, true);
                            }
                            win.orderFrontRegardless();
                        }
                    }
                });
                intro_player::ensure_system_observers(mtm);
                intro_player::trigger_intro(&path);
            }
            WallpaperEffect::ScheduleNativeSync { generation, path } => {
                NativeSyncQueue::global().schedule(generation, path);
            }
            WallpaperEffect::ScheduleRelease { token } => {
                ReleaseQueue::global().schedule(token);
            }
            WallpaperEffect::EnsureVirtualLayer { path } => {
                let (frames, by_id) = snapshot_screens(mtm);
                CONTROLLER.with(|cell| {
                    let mut opt = cell.borrow_mut();
                    let ctrl = opt.get_or_insert_with(|| DesktopController {
                        windows: BTreeMap::new(),
                        last_image: None,
                    });
                    let _ = reconcile_controller_windows(mtm, ctrl, &frames, &by_id);
                    for win in ctrl.windows.values() {
                        win.orderFrontRegardless();
                    }
                });
                DecodeQueue::global().enqueue(0, path, MAX_BACKDROP_DECODE_SIDE_PX);
            }
            WallpaperEffect::ReleaseVirtualLayer => {
                CONTROLLER.with(|cell| {
                    let mut opt = cell.borrow_mut();
                    if let Some(mut ctrl) = opt.take() {
                        for win in ctrl.windows.into_values() {
                            win.orderOut(None);
                            win.close();
                        }
                        ctrl.last_image = None;
                    }
                });
                crate::trim_malloc_memory();
            }
            WallpaperEffect::ReconcileWindows { screens } => {
                let (_, by_id) = snapshot_screens(mtm);
                CONTROLLER.with(|cell| {
                    let mut opt = cell.borrow_mut();
                    let Some(ctrl) = opt.as_mut() else {
                        return;
                    };
                    reconcile_controller_windows(mtm, ctrl, &screens, &by_id);
                });
            }
        }
    }
}

fn reconcile_controller_windows(
    mtm: MainThreadMarker,
    ctrl: &mut DesktopController,
    screens: &[ScreenFrame],
    by_id: &BTreeMap<u32, Retained<NSScreen>>,
) -> Vec<u32> {
    let active_ids: Vec<u32> = screens.iter().map(|s| s.id).collect();
    let stale: Vec<u32> = ctrl
        .windows
        .keys()
        .filter(|id| !active_ids.contains(id))
        .copied()
        .collect();
    if !stale.is_empty() {
        intro_player::cancel_intro();
    }
    for id in stale {
        if let Some(win) = ctrl.windows.remove(&id) {
            win.orderOut(None);
            win.close();
        }
    }
    let mut created = Vec::new();
    for sf in screens {
        let Some(screen) = by_id.get(&sf.id) else {
            continue;
        };
        if let Some(win) = ctrl.windows.get(&sf.id) {
            win.setFrame_display(screen.frame(), true);
        } else {
            let win = create_desktop_window(mtm, screen);
            if let Some(ref cg) = ctrl.last_image
                && let Some(view) = win.contentView()
            {
                // SAFETY: `view` is a valid layer-backed `NSView`.
                let layer: *mut AnyObject = unsafe { msg_send![&*view, layer] };
                configure_layer_for_image(layer, cg, false);
                win.orderFrontRegardless();
            }
            ctrl.windows.insert(sf.id, win);
            created.push(sf.id);
        }
    }
    created
}

pub(crate) fn notify_intro_started(mtm: MainThreadMarker) {
    let effects = {
        let guard = MACHINE.lock();
        guard
            .ok()
            .map(|mut m| m.step(WallpaperEvent::IntroStarted))
            .unwrap_or_default()
    };
    apply_effects_on_main(mtm, effects, None);
}

pub(crate) fn notify_intro_ended() {
    let effects = {
        let guard = MACHINE.lock();
        guard
            .ok()
            .map(|mut m| m.step(WallpaperEvent::IntroEnded))
            .unwrap_or_default()
    };
    if let Some(mtm) = MainThreadMarker::new() {
        apply_effects_on_main(mtm, effects, None);
    } else {
        dispatch_main(move || {
            if let Some(mtm) = MainThreadMarker::new() {
                apply_effects_on_main(mtm, effects, None);
            }
        });
    }
}

pub(crate) fn sync_active_space_wallpaper() {
    if let Some(path) = active_wallpaper_path()
        && let Err(err) = crate::wallpaper::set_wallpaper_native_on_main(&path)
    {
        eprintln!("gary-macos: active-Space wallpaper sync failed: {err}");
    }
}

fn on_decode_complete(generation: u64, path: String, decoded: Option<SendCgImage>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    if generation == 0 {
        let matches_active = {
            let guard = MACHINE.lock();
            guard.ok().is_some_and(|m| {
                matches!(
                    m.phase(),
                    WallpaperPhase::Transitioning { path: cur, .. }
                        | WallpaperPhase::Releasing { path: cur, .. }
                        if cur == &path
                )
            })
        };
        if matches_active && let Some(SendCgImage(cg)) = decoded {
            CONTROLLER.with(|cell| {
                let mut opt = cell.borrow_mut();
                let Some(ctrl) = opt.as_mut() else {
                    return;
                };
                ctrl.last_image = Some(cg.clone());
                for win in ctrl.windows.values() {
                    if let Some(view) = win.contentView() {
                        // SAFETY: `view` is a valid layer-backed `NSView`.
                        let layer: *mut AnyObject = unsafe { msg_send![&*view, layer] };
                        configure_layer_for_image(layer, &cg, false);
                    }
                }
            });
        }
        return;
    }
    let (effects, img) = match decoded {
        Some(SendCgImage(cg)) => {
            let effects = {
                let guard = MACHINE.lock();
                guard
                    .ok()
                    .map(|mut m| m.step(WallpaperEvent::DecodeFinished { generation, path }))
                    .unwrap_or_default()
            };
            (effects, Some(cg))
        }
        None => {
            let effects = {
                let guard = MACHINE.lock();
                guard
                    .ok()
                    .map(|mut m| m.step(WallpaperEvent::DecodeFailed { generation }))
                    .unwrap_or_default()
            };
            (effects, None)
        }
    };
    apply_effects_on_main(mtm, effects, img);
}

/// Validates `image_path` and enqueues a virtual desktop wallpaper crossfade across all screens.
pub fn request_set_wallpaper(image_path: &str) -> Result<(), String> {
    if image_path.is_empty() {
        return Err("wallpaper path is empty".to_owned());
    }
    let meta = fs::metadata(image_path).map_err(|e| format!("wallpaper {image_path}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("wallpaper path is not a file: {image_path}"));
    }
    let effects = {
        let guard = MACHINE
            .lock()
            .map_err(|_| "wallpaper state lock poisoned".to_owned())?;
        let mut m = guard;
        m.step(WallpaperEvent::RequestSet {
            path: image_path.to_owned(),
        })
    };
    if let Some(mtm) = MainThreadMarker::new() {
        apply_effects_on_main(mtm, effects, None);
    } else {
        for fx in effects {
            if let WallpaperEffect::StartDecode {
                generation,
                path,
                max_side_px,
            } = fx
            {
                DecodeQueue::global().enqueue(generation, path, max_side_px);
            }
        }
    }
    Ok(())
}

/// Reconciles per-screen virtual desktop wallpaper windows after display hotplug or resize.
pub fn sync_wallpaper_displays() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let (frames, _) = snapshot_screens(mtm);
    let effects = {
        let guard = MACHINE.lock();
        guard
            .ok()
            .map(|mut m| m.step(WallpaperEvent::ScreensChanged { screens: frames }))
            .unwrap_or_default()
    };
    apply_effects_on_main(mtm, effects, None);
}
