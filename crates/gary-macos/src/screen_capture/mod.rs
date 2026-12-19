#![allow(unsafe_code)]

//! macOS screen capture, screen recording, and interactive region/window/display selection.

mod overlay;

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gary_types::{DisplayInfo, ScreenArea, ScreenCaptureOptions, ScreenRecordOptions};
use objc2_core_foundation::{CFRetained, CFString};

use crate::spi::{dlopen_framework, dlsym_fn};

pub use overlay::screen_select;

const SCREENCAPTURE_BIN: &str = "/usr/sbin/screencapture";
const STOP_TIMEOUT_MS: u64 = 5_000;
const STOP_POLL_MS: u64 = 25;

type FnDisplayUuid = unsafe extern "C" fn(u32) -> *const c_void;
type FnUuidStr = unsafe extern "C" fn(*const c_void, *const c_void) -> *const c_void;
type FnCfRelease = unsafe extern "C" fn(*const c_void);

static LAST_CAPTURE_MS: AtomicU64 = AtomicU64::new(0);
static RECORDINGS: Mutex<BTreeMap<String, (Child, String)>> = Mutex::new(BTreeMap::new());
static UUID_SYMS: OnceLock<Option<(FnDisplayUuid, FnUuidStr, FnCfRelease)>> = OnceLock::new();

fn display_cg_id(d: &DisplayInfo) -> Option<u32> {
    d.id.as_str().strip_prefix("cg-")?.parse::<u32>().ok()
}

fn resolve_display_index<F>(
    display: Option<&str>,
    displays: &[DisplayInfo],
    uuid_lookup: F,
) -> Result<usize, String>
where
    F: Fn(u32) -> Option<String>,
{
    let Some(raw) = display.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(displays.first().map_or(1, |d| d.index + 1));
    };
    if let Some(d) = displays.iter().find(|d| d.id.as_str() == raw) {
        return Ok(d.index + 1);
    }
    if let Ok(num) = raw.parse::<u32>() {
        let found = displays
            .iter()
            .find(|d| display_cg_id(d) == Some(num))
            .or_else(|| displays.iter().find(|d| d.index + 1 == num as usize));
        if let Some(d) = found {
            return Ok(d.index + 1);
        }
    }
    for d in displays {
        if let Some(cg_id) = display_cg_id(d)
            && uuid_lookup(cg_id).is_some_and(|u| u.eq_ignore_ascii_case(raw))
        {
            return Ok(d.index + 1);
        }
    }
    Err(format!("unknown display: {raw}"))
}

fn build_screencapture_args<F>(
    area: &ScreenArea,
    dest: &str,
    displays: &[DisplayInfo],
    record_audio: Option<bool>,
    uuid_lookup: F,
) -> Result<Vec<String>, String>
where
    F: Fn(u32) -> Option<String>,
{
    area.validate()?;
    let flag = match area {
        ScreenArea::Region {
            x,
            y,
            width,
            height,
        } => {
            let (rx, ry) = (x.round() as i64, y.round() as i64);
            let (rw, rh) = if record_audio.is_some() {
                (
                    ((width.round().max(2.0) as i64) & !1).max(2),
                    ((height.round().max(2.0) as i64) & !1).max(2),
                )
            } else {
                (
                    width.round().max(1.0) as i64,
                    height.round().max(1.0) as i64,
                )
            };
            format!("-R{rx},{ry},{rw},{rh}")
        }
        ScreenArea::Window { window } if *window != 0 => format!("-l{window}"),
        ScreenArea::Window { .. } => return Err("screen window id must be non-zero".to_owned()),
        ScreenArea::Display { display } => {
            format!(
                "-D{}",
                resolve_display_index(display.as_deref(), displays, uuid_lookup)?
            )
        }
    };
    let mut args: Vec<String> = match record_audio {
        None => ["-x", "-t", "png"].into_iter().map(str::to_owned).collect(),
        Some(false) => ["-v", "-x"].into_iter().map(str::to_owned).collect(),
        Some(true) => ["-v", "-x", "-g"].into_iter().map(str::to_owned).collect(),
    };
    args.push(flag);
    args.push(dest.to_owned());
    Ok(args)
}

fn expand_tilde(raw: &str, home: Option<&Path>) -> PathBuf {
    if raw == "~" {
        return home.map_or_else(|| PathBuf::from(raw), Path::to_path_buf);
    }
    match (raw.strip_prefix("~/"), home) {
        (Some(rest), Some(h)) => h.join(rest),
        _ => PathBuf::from(raw),
    }
}

fn resolve_capture_path(
    explicit: Option<&str>,
    home: Option<&Path>,
    tmp: &Path,
    ms: u64,
) -> PathBuf {
    match explicit.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => expand_tilde(raw, home),
        None => tmp.join("gary-screen").join(format!("capture-{ms}.png")),
    }
}

fn validate_recording_path(raw: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("recording path must not be empty".to_owned());
    }
    let path = expand_tilde(trimmed, home);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    if matches!(ext.as_deref(), Some("mov" | "mp4")) {
        Ok(path)
    } else {
        Err("recording path must end in .mov or .mp4".to_owned())
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "screen capture reads real HOME/TMPDIR paths on macOS"
)]
fn host_home_and_tmp() -> (Option<PathBuf>, PathBuf) {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let tmp = std::env::var_os("TMPDIR")
        .filter(|v| !v.is_empty())
        .map_or_else(std::env::temp_dir, PathBuf::from);
    (home, tmp)
}

#[expect(
    clippy::disallowed_methods,
    reason = "default capture filename uses real wall-clock epoch milliseconds"
)]
fn next_capture_ms() -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let mut prev = LAST_CAPTURE_MS.load(Ordering::Relaxed);
    loop {
        let next = now.max(prev.saturating_add(1));
        match LAST_CAPTURE_MS.compare_exchange_weak(prev, next, Ordering::AcqRel, Ordering::Relaxed)
        {
            Ok(_) => return next,
            Err(obs) => prev = obs,
        }
    }
}

fn ensure_permission() -> Result<(), String> {
    if crate::spi::cg_preflight_screen_capture() == Some(true) {
        Ok(())
    } else {
        Err("Screen Recording permission required".to_owned())
    }
}

fn display_uuid(cg_id: u32) -> Option<String> {
    let (create_uuid, uuid_str, release) = (*UUID_SYMS.get_or_init(|| {
        let cg = dlopen_framework("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics");
        let cf =
            dlopen_framework("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation");
        if cg.is_null() || cf.is_null() {
            return None;
        }
        // SAFETY: Resolved CoreGraphics/CoreFoundation symbols match their documented C ABIs.
        unsafe {
            Some((
                dlsym_fn::<FnDisplayUuid>(cg, "CGDisplayCreateUUIDFromDisplayID")?,
                dlsym_fn::<FnUuidStr>(cf, "CFUUIDCreateString")?,
                dlsym_fn::<FnCfRelease>(cf, "CFRelease")?,
            ))
        }
    }))?;
    // SAFETY: `create_uuid` returns `+1` CFUUIDRef; converted to `+1` CFStringRef then released.
    let raw = unsafe {
        let u = create_uuid(cg_id);
        if u.is_null() {
            return None;
        }
        let s = uuid_str(std::ptr::null(), u);
        release(u);
        s
    };
    let nn = NonNull::new(raw.cast_mut())?;
    // SAFETY: Non-null `+1` CFStringRef wrapped immediately in `CFRetained`.
    Some(unsafe { CFRetained::<CFString>::from_raw(nn.cast()) }.to_string())
}

/// Captures a screenshot of `area` as PNG via `/usr/sbin/screencapture`, optionally copying to the
/// system clipboard, and returns the saved file path.
pub fn screen_capture(area: ScreenArea, opts: ScreenCaptureOptions) -> Result<String, String> {
    ensure_permission()?;
    area.validate()?;
    let (home, tmp) = host_home_and_tmp();
    let dest = resolve_capture_path(
        opts.path.as_deref(),
        home.as_deref(),
        &tmp,
        next_capture_ms(),
    );
    if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| format!("failed to create capture dir: {e}"))?;
    }
    let dest_str = dest.to_string_lossy().into_owned();
    let displays = crate::display::snapshot_displays();
    let args = build_screencapture_args(&area, &dest_str, &displays, None, display_uuid)?;
    let out = Command::new(SCREENCAPTURE_BIN)
        .args(&args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("failed to execute screencapture: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("screencapture failed with status {}", out.status)
        } else {
            format!("screencapture failed: {stderr}")
        });
    }
    if !dest.is_file() {
        return Err(format!("screencapture did not create file at {dest_str}"));
    }
    if opts.clipboard {
        let _ = crate::clipboard::write_image(&dest)?;
    }
    Ok(dest_str)
}

/// Starts a screen recording of `area` to `path` owned by `holder`, returning the resolved path.
pub fn screen_record(
    holder: &str,
    area: ScreenArea,
    path: String,
    opts: ScreenRecordOptions,
) -> Result<String, String> {
    ensure_permission()?;
    area.validate()?;
    let (home, _) = host_home_and_tmp();
    let dest = validate_recording_path(&path, home.as_deref())?;
    let dest_str = dest.to_string_lossy().into_owned();
    let displays = crate::display::snapshot_displays();
    let args =
        build_screencapture_args(&area, &dest_str, &displays, Some(opts.audio), display_uuid)?;

    let mut map = RECORDINGS
        .lock()
        .map_err(|_| "screen recordings lock poisoned".to_owned())?;
    if let Some((child, _)) = map.get_mut(holder) {
        if matches!(child.try_wait(), Ok(None)) {
            return Err(format!("screen recording already active for {holder}"));
        }
        let _ = map.remove(holder);
    }
    if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| format!("failed to create recording dir: {e}"))?;
    }
    if let Err(e) = fs::remove_file(&dest)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(format!("failed to remove existing recording file: {e}"));
    }
    let child = Command::new(SCREENCAPTURE_BIN)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to start screencapture recording: {e}"))?;
    map.insert(holder.to_owned(), (child, dest_str.clone()));
    Ok(dest_str)
}

#[expect(
    clippy::disallowed_methods,
    reason = "finalizing screencapture recording polls child exit with a bounded 5s deadline"
)]
fn terminate_recording_child(child: &mut Child) -> Result<(), String> {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return Ok(());
    }
    if let Ok(pid) = i32::try_from(child.id())
        && pid > 0
    {
        // SAFETY: `pid > 0` is the live OS PID of our spawned `screencapture` child process.
        let _ = unsafe { libc::kill(pid, libc::SIGINT) };
    }
    let deadline = Instant::now() + Duration::from_millis(STOP_TIMEOUT_MS);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return Ok(()),
            Ok(None) if Instant::now() >= deadline => {
                if child.kill().is_ok() {
                    drop(child.wait());
                }
                return Err("timed out waiting for screen recording to finalize".to_owned());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(STOP_POLL_MS)),
            Err(e) => return Err(format!("failed waiting for screen recording process: {e}")),
        }
    }
}

/// Stops the active screen recording for `holder` cleanly via `SIGINT`, waiting up to 5 seconds,
/// and returns the saved file path (or `None` if no recording was active).
pub fn screen_stop_recording(holder: &str) -> Result<Option<String>, String> {
    let slot = RECORDINGS
        .lock()
        .map_err(|_| "screen recordings lock poisoned".to_owned())?
        .remove(holder);
    let Some((mut child, path)) = slot else {
        return Ok(None);
    };
    terminate_recording_child(&mut child)?;
    Ok(Some(path))
}

/// Best-effort cleanup stopping any active screen recording held by `holder`.
pub fn stop_recording(holder: &str) {
    if screen_stop_recording(holder).is_err() {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use gary_types::{DisplayId, Rect};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_foundation::{NSPoint, NSRect};
    use overlay::{
        SelectionEvent, SelectionMachine, WindowCandidate, appkit_to_quartz, display_cg_rect,
        quartz_to_view_rect, rect_from_points,
    };

    fn pt(x: f64, y: f64) -> CGPoint {
        CGPoint::new(x, y)
    }

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(pt(x, y), CGSize::new(w, h))
    }

    fn sample_displays() -> Vec<DisplayInfo> {
        vec![
            DisplayInfo {
                id: DisplayId::parse("cg-1").expect("id"),
                index: 0,
                frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
                band: 32.0,
                notch: None,
                refresh_rate: 120,
            },
            DisplayInfo {
                id: DisplayId::parse("cg-69733382").expect("id"),
                index: 1,
                frame: Rect::new(1512.0, 0.0, 1920.0, 1080.0),
                band: 32.0,
                notch: None,
                refresh_rate: 60,
            },
        ]
    }

    fn fake_uuid(cg_id: u32) -> Option<String> {
        match cg_id {
            1 => Some("37D8832A-2D66-02CA-B9F7-8F30A301B230".to_owned()),
            69_733_382 => Some("AAAA1111-2222-3333-4444-555566667777".to_owned()),
            _ => None,
        }
    }

    fn sample_windows() -> Vec<WindowCandidate> {
        vec![
            WindowCandidate {
                id: 101,
                bounds: rect(100.0, 100.0, 400.0, 300.0),
            },
            WindowCandidate {
                id: 102,
                bounds: rect(50.0, 50.0, 600.0, 500.0),
            },
        ]
    }

    #[test]
    fn rect_from_points_normalizes_all_drag_directions() {
        let expected = rect(20.0, 30.0, 80.0, 70.0);
        assert_eq!(rect_from_points(pt(20.0, 30.0), pt(100.0, 100.0)), expected);
        assert_eq!(rect_from_points(pt(100.0, 100.0), pt(20.0, 30.0)), expected);
        assert_eq!(rect_from_points(pt(100.0, 30.0), pt(20.0, 100.0)), expected);
        assert_eq!(rect_from_points(pt(20.0, 100.0), pt(100.0, 30.0)), expected);
    }

    #[test]
    fn coordinate_conversion_matches_primary_and_secondary_displays() {
        let primary_h = 982.0;
        assert_eq!(
            appkit_to_quartz(NSPoint::new(0.0, 982.0), primary_h),
            pt(0.0, 0.0)
        );
        assert_eq!(
            appkit_to_quartz(NSPoint::new(150.0, 882.0), primary_h),
            pt(150.0, 100.0)
        );
        let secondary = NSRect::new(NSPoint::new(1512.0, -98.0), CGSize::new(1920.0, 1080.0));
        let local = quartz_to_view_rect(rect(1600.0, 100.0, 300.0, 200.0), primary_h, secondary);
        assert_eq!(local, rect(88.0, 780.0, 300.0, 200.0));
    }

    #[test]
    fn selection_machine_hover_and_click_respect_z_order_and_display_fallback() {
        let mut m = SelectionMachine::new(sample_windows(), sample_displays(), pt(150.0, 150.0));
        assert_eq!(m.highlight_rect(), Some(sample_windows()[0].bounds));
        m.step(SelectionEvent::LeftDown(pt(150.0, 150.0)));
        m.step(SelectionEvent::Move(pt(152.0, 151.0)));
        m.step(SelectionEvent::LeftUp(pt(152.0, 151.0)));
        assert_eq!(m.finished(), Some(Some(ScreenArea::Window { window: 101 })));

        let mut m2 = SelectionMachine::new(sample_windows(), sample_displays(), pt(75.0, 75.0));
        m2.step(SelectionEvent::LeftDown(pt(75.0, 75.0)));
        m2.step(SelectionEvent::LeftUp(pt(75.0, 75.0)));
        assert_eq!(
            m2.finished(),
            Some(Some(ScreenArea::Window { window: 102 }))
        );

        let displays = sample_displays();
        let mut m3 = SelectionMachine::new(sample_windows(), displays.clone(), pt(2000.0, 500.0));
        assert_eq!(m3.highlight_rect(), Some(display_cg_rect(&displays[1])));
        m3.step(SelectionEvent::LeftDown(pt(2000.0, 500.0)));
        m3.step(SelectionEvent::LeftUp(pt(2001.0, 501.0)));
        assert_eq!(
            m3.finished(),
            Some(Some(ScreenArea::Display {
                display: Some("cg-69733382".to_owned()),
            }))
        );
    }

    #[test]
    fn selection_machine_drag_at_or_above_threshold_produces_region() {
        let mut m = SelectionMachine::new(sample_windows(), sample_displays(), pt(200.0, 200.0));
        m.step(SelectionEvent::LeftDown(pt(200.0, 200.0)));
        m.step(SelectionEvent::Move(pt(203.9, 203.9)));
        assert_eq!(m.highlight_rect(), Some(sample_windows()[0].bounds));
        m.step(SelectionEvent::Move(pt(204.0, 250.0)));
        assert_eq!(m.highlight_rect(), Some(rect(200.0, 200.0, 4.0, 50.0)));
        m.step(SelectionEvent::LeftUp(pt(260.0, 320.0)));
        assert_eq!(
            m.finished(),
            Some(Some(ScreenArea::Region {
                x: 200.0,
                y: 200.0,
                width: 60.0,
                height: 120.0,
            }))
        );
    }

    #[test]
    fn selection_machine_cancel_terminates_with_none() {
        let mut m = SelectionMachine::new(sample_windows(), sample_displays(), pt(200.0, 200.0));
        m.step(SelectionEvent::LeftDown(pt(200.0, 200.0)));
        m.step(SelectionEvent::Move(pt(250.0, 250.0)));
        m.step(SelectionEvent::Cancel);
        assert_eq!(m.finished(), Some(None));
        assert_eq!(m.highlight_rect(), None);
        m.step(SelectionEvent::LeftUp(pt(250.0, 250.0)));
        assert_eq!(m.finished(), Some(None));
    }

    #[test]
    fn resolve_display_index_handles_default_cg_id_uuid_and_unknown() {
        let displays = sample_displays();
        assert_eq!(resolve_display_index(None, &displays, fake_uuid), Ok(1));
        assert_eq!(
            resolve_display_index(Some("  "), &displays, fake_uuid),
            Ok(1)
        );
        assert_eq!(
            resolve_display_index(Some("cg-1"), &displays, fake_uuid),
            Ok(1)
        );
        assert_eq!(
            resolve_display_index(Some("cg-69733382"), &displays, fake_uuid),
            Ok(2)
        );
        assert_eq!(
            resolve_display_index(
                Some("aaaa1111-2222-3333-4444-555566667777"),
                &displays,
                fake_uuid
            ),
            Ok(2)
        );
        assert_eq!(
            resolve_display_index(Some("69733382"), &displays, fake_uuid),
            Ok(2)
        );
        assert_eq!(
            resolve_display_index(Some("2"), &displays, fake_uuid),
            Ok(2)
        );
        assert!(resolve_display_index(Some("cg-9999"), &displays, fake_uuid).is_err());
    }

    #[test]
    fn build_screencapture_args_formats_capture_and_recording_modes() {
        let displays = sample_displays();
        let reg = ScreenArea::Region {
            x: -1440.4,
            y: 10.6,
            width: 301.0,
            height: 201.0,
        };
        assert_eq!(
            build_screencapture_args(&reg, "/tmp/out.png", &displays, None, fake_uuid)
                .expect("cap"),
            vec!["-x", "-t", "png", "-R-1440,11,301,201", "/tmp/out.png"]
        );
        assert_eq!(
            build_screencapture_args(&reg, "/tmp/out.mov", &displays, Some(true), fake_uuid)
                .expect("rec"),
            vec!["-v", "-x", "-g", "-R-1440,11,300,200", "/tmp/out.mov"]
        );
        assert_eq!(
            build_screencapture_args(
                &ScreenArea::Window { window: 42 },
                "/tmp/w.png",
                &displays,
                None,
                fake_uuid,
            )
            .expect("win"),
            vec!["-x", "-t", "png", "-l42", "/tmp/w.png"]
        );
        assert!(
            build_screencapture_args(
                &ScreenArea::Window { window: 0 },
                "/tmp/w.png",
                &displays,
                None,
                fake_uuid,
            )
            .is_err()
        );
        assert_eq!(
            build_screencapture_args(
                &ScreenArea::Display {
                    display: Some("cg-69733382".to_owned()),
                },
                "/tmp/d.mp4",
                &displays,
                Some(false),
                fake_uuid,
            )
            .expect("disp"),
            vec!["-v", "-x", "-D2", "/tmp/d.mp4"]
        );
        assert!(
            build_screencapture_args(
                &ScreenArea::Region {
                    x: f64::NAN,
                    y: 0.0,
                    width: 100.0,
                    height: 100.0,
                },
                "/tmp/x.png",
                &displays,
                None,
                fake_uuid,
            )
            .is_err()
        );
    }

    #[test]
    fn path_resolution_and_recording_extension_validation() {
        let home = Path::new("/Users/example");
        let tmp = Path::new("/var/tmp/run");
        assert_eq!(
            resolve_capture_path(None, Some(home), tmp, 1_700_000_000_123),
            PathBuf::from("/var/tmp/run/gary-screen/capture-1700000000123.png")
        );
        assert_eq!(
            resolve_capture_path(Some("~/Desktop/shot.png"), Some(home), tmp, 123),
            PathBuf::from("/Users/example/Desktop/shot.png")
        );
        assert_eq!(
            validate_recording_path("~/Movies/clip.MOV", Some(home)),
            Ok(PathBuf::from("/Users/example/Movies/clip.MOV"))
        );
        assert_eq!(
            validate_recording_path("/tmp/clip.mp4", Some(home)),
            Ok(PathBuf::from("/tmp/clip.mp4"))
        );
        assert!(validate_recording_path("/tmp/clip.png", Some(home)).is_err());
        assert!(validate_recording_path("   ", Some(home)).is_err());
    }

    #[test]
    fn stop_recording_for_unknown_holder_is_noop() {
        assert_eq!(screen_stop_recording("nonexistent-holder-test"), Ok(None));
        stop_recording("nonexistent-holder-test");
    }
}
