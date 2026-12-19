#![allow(unsafe_code)]

//! Interactive multi-display borderless `NSPanel` crosshair region/window/display selector.

use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use block2::RcBlock;
use gary_types::{DisplayInfo, ScreenArea};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel};
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_app_kit::{NSColor, NSEvent, NSEventMask, NSEventType, NSGraphicsContext, NSScreen};
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGContext, CGDisplayBounds, CGMainDisplayID, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGNullWindowID,
};
use objc2_foundation::{NSDate, NSPoint, NSRect, NSString};

const DRAG_THRESHOLD_PT: f64 = 4.0;
const ESCAPE_KEY_CODE: u16 = 53;
const OVERLAY_LEVEL: isize = 1000;
const PANEL_STYLE: usize = 1 << 7; // borderless | nonactivatingPanel
const PANEL_BEHAVIOR: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);

type OverlayPanel = (Retained<AnyObject>, Retained<AnyObject>);

static SELECTING: AtomicBool = AtomicBool::new(false);
static DRAW_STATE: Mutex<Option<(Option<CGRect>, f64)>> = Mutex::new(None);
static VIEW_CLASS: OnceLock<Option<&'static AnyClass>> = OnceLock::new();

#[derive(Debug, Clone, PartialEq)]
pub(super) struct WindowCandidate {
    pub(super) id: u32,
    pub(super) bounds: CGRect,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum SelectionEvent {
    Move(CGPoint),
    LeftDown(CGPoint),
    LeftUp(CGPoint),
    Cancel,
}

#[derive(Debug, Clone, PartialEq)]
enum SelectionPhase {
    Hovering(Option<CGRect>),
    Dragging(CGPoint, CGPoint, bool),
    Finished(Option<ScreenArea>),
}

#[derive(Debug, Clone)]
pub(super) struct SelectionMachine {
    windows: Vec<WindowCandidate>,
    displays: Vec<DisplayInfo>,
    phase: SelectionPhase,
}

impl SelectionMachine {
    pub(super) fn new(
        windows: Vec<WindowCandidate>,
        displays: Vec<DisplayInfo>,
        pt: CGPoint,
    ) -> Self {
        let mut m = Self {
            windows,
            displays,
            phase: SelectionPhase::Hovering(None),
        };
        m.phase = SelectionPhase::Hovering(m.hover_rect(pt));
        m
    }

    fn hover_rect(&self, pt: CGPoint) -> Option<CGRect> {
        if let Some(w) = self.windows.iter().find(|w| rect_contains(w.bounds, pt)) {
            return Some(w.bounds);
        }
        self.displays
            .iter()
            .map(display_cg_rect)
            .find(|&r| rect_contains(r, pt))
    }

    fn click_target(&self, pt: CGPoint) -> Option<ScreenArea> {
        if let Some(w) = self.windows.iter().find(|w| rect_contains(w.bounds, pt)) {
            return Some(ScreenArea::Window { window: w.id });
        }
        if let Some(d) = self
            .displays
            .iter()
            .find(|d| rect_contains(display_cg_rect(d), pt))
        {
            return Some(ScreenArea::Display {
                display: Some(d.id.as_str().to_owned()),
            });
        }
        (!self.displays.is_empty()).then_some(ScreenArea::Display { display: None })
    }

    pub(super) fn step(&mut self, event: SelectionEvent) {
        if matches!(self.phase, SelectionPhase::Finished(_)) {
            return;
        }
        match (self.phase.clone(), event) {
            (_, SelectionEvent::Cancel) => self.phase = SelectionPhase::Finished(None),
            (SelectionPhase::Hovering(_), SelectionEvent::Move(pt)) => {
                self.phase = SelectionPhase::Hovering(self.hover_rect(pt));
            }
            (SelectionPhase::Hovering(_), SelectionEvent::LeftDown(pt)) => {
                self.phase = SelectionPhase::Dragging(pt, pt, false);
            }
            (SelectionPhase::Dragging(a, _, over), SelectionEvent::Move(pt)) => {
                let dragged = over
                    || (pt.x - a.x).abs() >= DRAG_THRESHOLD_PT
                    || (pt.y - a.y).abs() >= DRAG_THRESHOLD_PT;
                self.phase = SelectionPhase::Dragging(a, pt, dragged);
            }
            (SelectionPhase::Dragging(a, _, over), SelectionEvent::LeftUp(pt)) => {
                let r = rect_from_points(a, pt);
                let dragged = over
                    || (pt.x - a.x).abs() >= DRAG_THRESHOLD_PT
                    || (pt.y - a.y).abs() >= DRAG_THRESHOLD_PT;
                let chosen = if dragged && r.size.width >= 1.0 && r.size.height >= 1.0 {
                    Some(ScreenArea::Region {
                        x: r.origin.x,
                        y: r.origin.y,
                        width: r.size.width,
                        height: r.size.height,
                    })
                } else {
                    self.click_target(pt)
                };
                self.phase = SelectionPhase::Finished(chosen);
            }
            (SelectionPhase::Hovering(_), SelectionEvent::LeftUp(_))
            | (SelectionPhase::Dragging(..), SelectionEvent::LeftDown(_))
            | (SelectionPhase::Finished(_), _) => {}
        }
    }

    pub(super) fn highlight_rect(&self) -> Option<CGRect> {
        match self.phase {
            SelectionPhase::Hovering(hl) => hl,
            SelectionPhase::Dragging(a, cur, true) => Some(rect_from_points(a, cur)),
            SelectionPhase::Dragging(a, _, false) => self.hover_rect(a),
            SelectionPhase::Finished(_) => None,
        }
    }

    pub(super) fn finished(&self) -> Option<Option<ScreenArea>> {
        match &self.phase {
            SelectionPhase::Finished(area) => Some(area.clone()),
            SelectionPhase::Hovering(_) | SelectionPhase::Dragging(..) => None,
        }
    }
}

pub(super) fn display_cg_rect(d: &DisplayInfo) -> CGRect {
    CGRect::new(
        CGPoint::new(d.frame.origin.x, d.frame.origin.y),
        CGSize::new(d.frame.size.width, d.frame.size.height),
    )
}

pub(super) fn rect_from_points(a: CGPoint, b: CGPoint) -> CGRect {
    CGRect::new(
        CGPoint::new(a.x.min(b.x), a.y.min(b.y)),
        CGSize::new((a.x - b.x).abs(), (a.y - b.y).abs()),
    )
}

fn rect_contains(r: CGRect, pt: CGPoint) -> bool {
    pt.x >= r.origin.x
        && pt.x <= r.origin.x + r.size.width
        && pt.y >= r.origin.y
        && pt.y <= r.origin.y + r.size.height
}

pub(super) fn appkit_to_quartz(pt: NSPoint, primary_h: f64) -> CGPoint {
    CGPoint::new(pt.x, primary_h - pt.y)
}

pub(super) fn quartz_to_view_rect(r: CGRect, primary_h: f64, panel: NSRect) -> CGRect {
    let vy = primary_h - (r.origin.y + r.size.height) - panel.origin.y;
    CGRect::new(CGPoint::new(r.origin.x - panel.origin.x, vy), r.size)
}

fn rects_intersect(a: CGRect, b: CGRect) -> bool {
    let x = a.origin.x.max(b.origin.x) < (a.origin.x + a.size.width).min(b.origin.x + b.size.width);
    let y =
        a.origin.y.max(b.origin.y) < (a.origin.y + a.size.height).min(b.origin.y + b.size.height);
    x && y
}

fn dict_num(dict: &CFDictionary<CFString, CFType>, key: &str) -> Option<CFRetained<CFNumber>> {
    dict.get(&CFString::from_str(key))?
        .downcast::<CFNumber>()
        .ok()
}

fn enumerate_layer0_windows() -> Vec<WindowCandidate> {
    let opts = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(list_raw) = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) else {
        return Vec::new();
    };
    let own_pid = i64::from(std::process::id());
    let mut out = Vec::new();
    for i in 0..list_raw.count() {
        // SAFETY: `i < count` within valid `CFArray` returned by `CGWindowListCopyWindowInfo`.
        let Some(nn) = NonNull::new(unsafe { list_raw.value_at_index(i) }.cast_mut()) else {
            continue;
        };
        // SAFETY: Borrowed `CFArray` element is a `CFDictionary<CFString, CFType>`.
        let d: &CFDictionary<CFString, CFType> = unsafe { nn.cast().as_ref() };
        if dict_num(d, "kCGWindowLayer").and_then(|n| n.as_i64()) != Some(0)
            || dict_num(d, "kCGWindowOwnerPID").and_then(|n| n.as_i64()) == Some(own_pid)
        {
            continue;
        }
        let Some(rb) = d
            .get(&CFString::from_str("kCGWindowBounds"))
            .and_then(|v| v.downcast::<CFDictionary>().ok())
        else {
            continue;
        };
        // SAFETY: `kCGWindowBounds` maps `CFString` keys ("X","Y","Width","Height") to `CFNumber`.
        let bd: &CFDictionary<CFString, CFType> =
            unsafe { &*(&*rb as *const CFDictionary as *const CFDictionary<CFString, CFType>) };
        let f =
            |k| dict_num(bd, k).and_then(|n| n.as_f64().or_else(|| n.as_i64().map(|v| v as f64)));
        let (Some(x), Some(y), Some(w), Some(h)) = (f("X"), f("Y"), f("Width"), f("Height")) else {
            continue;
        };
        let win_id = dict_num(d, "kCGWindowNumber")
            .and_then(|n| n.as_i64())
            .and_then(|v| u32::try_from(v).ok());
        if w > 1.0
            && h > 1.0
            && let Some(id) = win_id.filter(|&id| id != 0)
        {
            out.push(WindowCandidate {
                id,
                bounds: CGRect::new(CGPoint::new(x, y), CGSize::new(w, h)),
            });
        }
    }
    let _keep: CFRetained<CFArray> = list_raw;
    out
}

extern "C" fn view_is_opaque(_this: *const AnyObject, _cmd: Sel) -> Bool {
    Bool::NO
}

extern "C" fn view_accepts_first_mouse(
    _this: *const AnyObject,
    _cmd: Sel,
    _ev: *const AnyObject,
) -> Bool {
    Bool::YES
}

extern "C" fn view_draw_rect(this: *const AnyObject, _cmd: Sel, _dirty: NSRect) {
    if this.is_null() {
        return;
    }
    let Some(ns_ctx) = NSGraphicsContext::currentContext() else {
        return;
    };
    let cg = ns_ctx.CGContext();
    // SAFETY: Non-null `NSView *` receiver during AppKit `drawRect:`.
    let bounds: NSRect = unsafe { msg_send![this, bounds] };
    CGContext::clear_rect(Some(&cg), bounds);
    CGContext::set_rgb_fill_color(Some(&cg), 0.0, 0.0, 0.0, 0.15);
    CGContext::fill_rect(Some(&cg), bounds);

    let Some((Some(hl), primary_h)) = DRAW_STATE.lock().ok().and_then(|g| *g) else {
        return;
    };
    // SAFETY: Standard `NSView.window` getter on non-null view receiver.
    let win: *const AnyObject = unsafe { msg_send![this, window] };
    if win.is_null() {
        return;
    }
    // SAFETY: Non-null `NSWindow *` returned by `[self window]` during `drawRect:`.
    let local = quartz_to_view_rect(hl, primary_h, unsafe { msg_send![win, frame] });
    if !rects_intersect(local, bounds) {
        return;
    }
    CGContext::clear_rect(Some(&cg), local);
    let accent = NSColor::controlAccentColor().CGColor();
    CGContext::set_stroke_color_with_color(Some(&cg), Some(&accent));
    let stroke = if local.size.width > 2.0 && local.size.height > 2.0 {
        CGRect::new(
            CGPoint::new(local.origin.x + 1.0, local.origin.y + 1.0),
            CGSize::new(local.size.width - 2.0, local.size.height - 2.0),
        )
    } else {
        local
    };
    CGContext::stroke_rect_with_width(Some(&cg), stroke, 2.0);
}

fn overlay_view_class() -> Option<&'static AnyClass> {
    *VIEW_CLASS.get_or_init(|| {
        if let Some(existing) = AnyClass::get(c"GaryScreenSelectionView") {
            return Some(existing);
        }
        let mut b = ClassBuilder::new(c"GaryScreenSelectionView", AnyClass::get(c"NSView")?)?;
        type FnOpaque = extern "C" fn(*const AnyObject, Sel) -> Bool;
        type FnFirstMouse = extern "C" fn(*const AnyObject, Sel, *const AnyObject) -> Bool;
        type FnDrawRect = extern "C" fn(*const AnyObject, Sel, NSRect);
        // SAFETY: Method signatures match `NSView`'s `isOpaque`, `acceptsFirstMouse:`, `drawRect:`.
        unsafe {
            b.add_method(sel!(isOpaque), view_is_opaque as FnOpaque);
            b.add_method(
                sel!(acceptsFirstMouse:),
                view_accepts_first_mouse as FnFirstMouse,
            );
            b.add_method(sel!(drawRect:), view_draw_rect as FnDrawRect);
        }
        Some(b.register())
    })
}

struct OverlayGuard {
    panels: Vec<OverlayPanel>,
    global_monitor: Option<Retained<AnyObject>>,
    cursor_pushed: bool,
}

impl OverlayGuard {
    fn refresh(&self, highlight: Option<CGRect>, primary_h: f64) {
        if let Ok(mut g) = DRAW_STATE.lock() {
            *g = Some((highlight, primary_h));
        }
        for (_, view) in &self.panels {
            // SAFETY: Valid retained `NSView` subclass updated on main thread.
            let _: () = unsafe { msg_send![&**view, setNeedsDisplay: Bool::YES] };
        }
    }
}

impl Drop for OverlayGuard {
    fn drop(&mut self) {
        if let Some(mon) = self.global_monitor.take() {
            // SAFETY: `mon` was returned by `addGlobalMonitorForEventsMatchingMask_handler`.
            unsafe { NSEvent::removeMonitor(&mon) };
        }
        if self.cursor_pushed
            && let Some(cls) = AnyClass::get(c"NSCursor")
        {
            // SAFETY: Balances matching `[crosshairCursor push]` called on main thread.
            let _: () = unsafe { msg_send![cls, pop] };
        }
        for (panel, _) in &self.panels {
            // SAFETY: Tears down each owned `NSPanel` on main thread.
            unsafe {
                let _: () = msg_send![&**panel, orderOut: std::ptr::null::<AnyObject>()];
                let _: () = msg_send![&**panel, close];
            }
        }
        if let Ok(mut g) = DRAW_STATE.lock() {
            *g = None;
        }
        SELECTING.store(false, Ordering::Release);
    }
}

fn create_overlay_panels(mtm: MainThreadMarker) -> Result<Vec<OverlayPanel>, String> {
    let p_cls = AnyClass::get(c"NSPanel").ok_or_else(|| "NSPanel unavailable".to_owned())?;
    let v_cls = overlay_view_class().ok_or_else(|| "selection view class failed".to_owned())?;
    let clear = NSColor::clearColor();
    let screens = NSScreen::screens(mtm);
    let mut panels = Vec::with_capacity(screens.count());
    for screen in screens.iter() {
        let frame = screen.frame();
        let local = NSRect::new(NSPoint::new(0.0, 0.0), frame.size);
        // SAFETY: Standard `NSPanel` and `NSView` subclass alloc+init on main thread.
        let (panel, view): (Option<Retained<AnyObject>>, Option<Retained<AnyObject>>) = unsafe {
            let pa: Allocated<AnyObject> = msg_send![p_cls, alloc];
            let p = msg_send![pa, initWithContentRect: frame, styleMask: PANEL_STYLE, backing: 2usize, defer: Bool::NO];
            let va: Allocated<AnyObject> = msg_send![v_cls, alloc];
            let v = msg_send![va, initWithFrame: local];
            (p, v)
        };
        let (Some(panel), Some(view)) = (panel, view) else {
            return Err("failed to allocate selection overlay panel".to_owned());
        };
        // SAFETY: Standard `NSPanel` configuration methods called on main thread.
        unsafe {
            let _: () = msg_send![&*panel, setLevel: OVERLAY_LEVEL];
            let _: () = msg_send![&*panel, setOpaque: Bool::NO];
            let _: () = msg_send![&*panel, setBackgroundColor: &*clear];
            let _: () = msg_send![&*panel, setHasShadow: Bool::NO];
            let _: () = msg_send![&*panel, setIgnoresMouseEvents: Bool::NO];
            let _: () = msg_send![&*panel, setHidesOnDeactivate: Bool::NO];
            let _: () = msg_send![&*panel, setReleasedWhenClosed: Bool::NO];
            let _: () = msg_send![&*panel, setAcceptsMouseMovedEvents: Bool::YES];
            let _: () = msg_send![&*panel, setCollectionBehavior: PANEL_BEHAVIOR];
            let _: () = msg_send![&*panel, setContentView: &*view];
            let _: () = msg_send![&*panel, orderFrontRegardless];
        }
        panels.push((panel, view));
    }
    Ok(panels)
}

fn crosshair_cursor(push: bool) -> bool {
    let Some(cls) = AnyClass::get(c"NSCursor") else {
        return false;
    };
    // SAFETY: Standard AppKit `NSCursor.crosshairCursor` accessed on main thread.
    unsafe {
        let cur: *const AnyObject = msg_send![cls, crosshairCursor];
        if cur.is_null() {
            return false;
        }
        if push {
            let _: () = msg_send![cur, push];
        }
        let _: () = msg_send![cur, set];
    }
    true
}

/// Interactive region, window, or display selection overlay across all connected displays.
pub fn screen_select() -> Result<Option<ScreenArea>, String> {
    let Some(mtm) = MainThreadMarker::new() else {
        return Err("screen.select must run on the main UI thread".to_owned());
    };
    if SELECTING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err("screen selection already in progress".to_owned());
    }
    let mut guard = OverlayGuard {
        panels: Vec::new(),
        global_monitor: None,
        cursor_pushed: false,
    };
    let app_cls =
        AnyClass::get(c"NSApplication").ok_or_else(|| "NSApplication unavailable".to_owned())?;
    // SAFETY: `NSApplication.sharedApplication` on main thread.
    let app: *const AnyObject = unsafe { msg_send![app_cls, sharedApplication] };
    if app.is_null() {
        return Err("NSApplication sharedApplication returned null".to_owned());
    }
    let primary_h = NSScreen::screens(mtm)
        .iter()
        .next()
        .map(|s| s.frame().size.height)
        .filter(|h| h.is_finite() && *h > 0.0)
        .unwrap_or_else(|| CGDisplayBounds(CGMainDisplayID()).size.height.max(1.0));
    let mut last_pt = appkit_to_quartz(NSEvent::mouseLocation(), primary_h);
    let mut machine = SelectionMachine::new(
        enumerate_layer0_windows(),
        crate::display::snapshot_displays(),
        last_pt,
    );

    guard.panels = create_overlay_panels(mtm)?;
    guard.cursor_pushed = crosshair_cursor(true);
    guard.refresh(machine.highlight_rect(), primary_h);

    let cancelled = Arc::new(AtomicBool::new(false));
    let cancel_cb = Arc::clone(&cancelled);
    let mon_block = RcBlock::new(move |ev_ptr: NonNull<NSEvent>| {
        // SAFETY: Non-null `NSEvent` passed by AppKit global event monitor callback.
        let ev = unsafe { ev_ptr.as_ref() };
        let is_esc = ev.r#type() == NSEventType::KeyDown && ev.keyCode() == ESCAPE_KEY_CODE;
        if ev.r#type() == NSEventType::RightMouseDown || is_esc {
            cancel_cb.store(true, Ordering::Release);
        }
    });
    let mask = NSEventMask::KeyDown | NSEventMask::RightMouseDown;
    guard.global_monitor = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &mon_block);

    let mode = NSString::from_str("kCFRunLoopDefaultMode");
    loop {
        if cancelled.load(Ordering::Acquire) {
            machine.step(SelectionEvent::Cancel);
        }
        if let Some(result) = machine.finished() {
            return Ok(result);
        }
        let until = NSDate::dateWithTimeIntervalSinceNow(0.016);
        // SAFETY: Standard AppKit modal event dequeue on main thread with valid `NSDate`/`NSString`.
        let next_ev: Option<Retained<NSEvent>> = unsafe {
            msg_send![app, nextEventMatchingMask: u64::MAX, untilDate: &*until, inMode: &*mode, dequeue: Bool::YES]
        };
        let pt = appkit_to_quartz(NSEvent::mouseLocation(), primary_h);
        let mapped = match next_ev {
            Some(ev) => match ev.r#type() {
                NSEventType::LeftMouseDown => Some(SelectionEvent::LeftDown(pt)),
                NSEventType::LeftMouseDragged | NSEventType::MouseMoved => {
                    let _ = crosshair_cursor(false);
                    Some(SelectionEvent::Move(pt))
                }
                NSEventType::LeftMouseUp => Some(SelectionEvent::LeftUp(pt)),
                NSEventType::RightMouseDown | NSEventType::RightMouseUp => {
                    Some(SelectionEvent::Cancel)
                }
                NSEventType::KeyDown if ev.keyCode() == ESCAPE_KEY_CODE => {
                    Some(SelectionEvent::Cancel)
                }
                NSEventType::KeyDown => None,
                _ => {
                    // SAFETY: Forwards unrelated AppKit events (e.g. redraw/update) to `NSApp`.
                    let _: () = unsafe { msg_send![app, sendEvent: &*ev] };
                    None
                }
            },
            None if (pt.x - last_pt.x).abs() > 0.25 || (pt.y - last_pt.y).abs() > 0.25 => {
                let _ = crosshair_cursor(false);
                Some(SelectionEvent::Move(pt))
            }
            None => None,
        };
        if let Some(ev) = mapped {
            machine.step(ev);
            last_pt = pt;
            guard.refresh(machine.highlight_rect(), primary_h);
        }
    }
}
