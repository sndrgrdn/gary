#![allow(unsafe_code)]

//! NowPlaying adapter using Gary's bundled `mediaremote-adapter.pl` (`stream --no-diff`) in a
//! dedicated background thread for sub-100ms play/pause/track/artwork updates, plus non-blocking
//! bounded command/seek dispatch.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gary_types::{MediaCommand, NowPlayingSnapshot};
use objc2::msg_send;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::{NSData, NSDictionary, NSString};

const CMD_QUEUE_CAPACITY: usize = 16;
const NS_BITMAP_IMAGE_FILE_TYPE_PNG: usize = 4;
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
const JPEG_MAGIC: [u8; 3] = [0xFF, 0xD8, 0xFF];

#[derive(Debug, Clone)]
struct CachedSnapshot {
    snapshot: NowPlayingSnapshot,
    timestamp_epoch: Option<f64>,
    playback_rate: Option<f64>,
}

impl CachedSnapshot {
    const EMPTY: Self = Self {
        snapshot: NowPlayingSnapshot {
            title: None,
            artist: None,
            album: None,
            is_playing: false,
            duration: None,
            elapsed: None,
            artwork: None,
        },
        timestamp_epoch: None,
        playback_rate: None,
    };

    fn materialize(&self, now_epoch: f64) -> NowPlayingSnapshot {
        let mut out = self.snapshot.clone();
        if let Some(elapsed) = out.elapsed {
            out.elapsed = Some(compute_live_elapsed(
                elapsed,
                self.timestamp_epoch,
                self.playback_rate,
                out.is_playing,
                out.duration,
                now_epoch,
            ));
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CommandRequest {
    Send(&'static str),
    Seek(u64),
}

struct CommandQueue {
    items: VecDeque<CommandRequest>,
    closed: bool,
    capacity: usize,
}

impl CommandQueue {
    fn new(capacity: usize) -> Self {
        Self {
            items: VecDeque::with_capacity(capacity),
            closed: false,
            capacity,
        }
    }

    fn enqueue(&mut self, request: CommandRequest) -> bool {
        if self.closed {
            return false;
        }
        if let CommandRequest::Seek(micros) = request
            && let Some(CommandRequest::Seek(prev)) = self.items.back_mut()
        {
            *prev = micros;
            return true;
        }
        if self.items.len() >= self.capacity {
            return false;
        }
        self.items.push_back(request);
        true
    }

    fn pop(&mut self) -> Option<CommandRequest> {
        self.items.pop_front()
    }

    fn close(&mut self) {
        self.closed = true;
    }
}

fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

struct CommandWorker {
    queue: Mutex<CommandQueue>,
    ready: Condvar,
}

impl CommandWorker {
    fn spawn() -> Option<Arc<Self>> {
        let worker = Arc::new(Self {
            queue: Mutex::new(CommandQueue::new(CMD_QUEUE_CAPACITY)),
            ready: Condvar::new(),
        });
        let bg = Arc::clone(&worker);
        std::thread::Builder::new()
            .name("gary-nowplaying-cmd".to_owned())
            .spawn(move || {
                struct CloseOnDrop(Arc<CommandWorker>);
                impl Drop for CloseOnDrop {
                    fn drop(&mut self) {
                        lock_or_recover(&self.0.queue).close();
                    }
                }
                let _guard = CloseOnDrop(Arc::clone(&bg));
                loop {
                    let req = {
                        let mut q = lock_or_recover(&bg.queue);
                        while q.items.is_empty() && !q.closed {
                            q = match bg.ready.wait(q) {
                                Ok(g) => g,
                                Err(p) => p.into_inner(),
                            };
                        }
                        match q.pop() {
                            Some(req) => req,
                            None => return,
                        }
                    };
                    match req {
                        CommandRequest::Send(code) => {
                            if let Err(err) =
                                run_adapter(&["send", code], Duration::from_millis(1500))
                            {
                                eprintln!("gary-macos nowplaying: send {code} failed: {err}");
                            }
                        }
                        CommandRequest::Seek(micros) => {
                            let micros_str = micros.to_string();
                            if let Err(err) =
                                run_adapter(&["seek", &micros_str], Duration::from_millis(1500))
                            {
                                eprintln!(
                                    "gary-macos nowplaying: seek {micros_str}us failed: {err}"
                                );
                            }
                        }
                    }
                }
            })
            .ok()?;
        Some(worker)
    }

    fn enqueue(&self, request: CommandRequest) -> bool {
        let mut q = lock_or_recover(&self.queue);
        let accepted = q.enqueue(request);
        if accepted {
            self.ready.notify_one();
        }
        accepted
    }
}

static ADAPTER_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
static FRAMEWORK_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
static LATEST: Mutex<CachedSnapshot> = Mutex::new(CachedSnapshot::EMPTY);
static STREAM_STARTED: OnceLock<()> = OnceLock::new();
static CMD_WORKER: OnceLock<Option<Arc<CommandWorker>>> = OnceLock::new();

fn lock_latest() -> MutexGuard<'static, CachedSnapshot> {
    lock_or_recover(&LATEST)
}

fn now_unix_epoch_secs() -> f64 {
    #[expect(
        clippy::disallowed_methods,
        reason = "macOS now-playing adapter compares MediaRemote UTC timestamps against live wall clock"
    )]
    let now = SystemTime::now();
    now.duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn adapter_script() -> Option<&'static PathBuf> {
    ADAPTER_PATH
        .get_or_init(|| {
            let mut candidates = Vec::new();
            if let Ok(exe) = std::env::current_exe()
                && let Some(macos_dir) = exe.parent()
                && let Some(contents_dir) = macos_dir.parent()
            {
                candidates.push(
                    contents_dir
                        .join("Resources")
                        .join("mediaremote-adapter")
                        .join("mediaremote-adapter.pl"),
                );
            }
            if let Ok(cwd) = std::env::current_dir() {
                candidates.push(
                    cwd.join("Vendor")
                        .join("mediaremote-adapter")
                        .join("bin")
                        .join("mediaremote-adapter.pl"),
                );
            }
            candidates.into_iter().find(|p| p.is_file())
        })
        .as_ref()
}

fn adapter_framework() -> Option<&'static PathBuf> {
    FRAMEWORK_PATH
        .get_or_init(|| {
            let mut candidates = Vec::new();
            if let Ok(exe) = std::env::current_exe()
                && let Some(macos_dir) = exe.parent()
                && let Some(contents_dir) = macos_dir.parent()
            {
                candidates.push(
                    contents_dir
                        .join("Frameworks")
                        .join("MediaRemoteAdapter.framework"),
                );
            }
            candidates.into_iter().find(|p| p.is_dir())
        })
        .as_ref()
}

fn adapter_available() -> bool {
    adapter_script().is_some() && adapter_framework().is_some()
}

const fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

const fn days_in_month(year: i64, month: u32) -> Option<u32> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => Some(if is_leap_year(year) { 29 } else { 28 }),
        _ => None,
    }
}

const fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let m = month as u64;
    let d = day as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

fn parse_ascii_u32(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() {
        return None;
    }
    let mut acc: u32 = 0;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add(u32::from(b - b'0'))?;
    }
    Some(acc)
}

fn parse_rfc3339_epoch(raw: &str) -> Option<f64> {
    let bytes = raw.trim().as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || !matches!(bytes.get(10), Some(b'T' | b't' | b' '))
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
    {
        return None;
    }
    let year = i64::from(parse_ascii_u32(bytes.get(0..4)?)?);
    let month = parse_ascii_u32(bytes.get(5..7)?)?;
    let day = parse_ascii_u32(bytes.get(8..10)?)?;
    let hour = parse_ascii_u32(bytes.get(11..13)?)?;
    let minute = parse_ascii_u32(bytes.get(14..16)?)?;
    let second = parse_ascii_u32(bytes.get(17..19)?)?;

    let max_day = days_in_month(year, month)?;
    if day == 0 || day > max_day || hour > 23 || minute > 59 || second > 59 {
        return None;
    }

    let mut rest = bytes.get(19..)?;
    let mut frac_secs = 0.0_f64;
    if let Some(after_dot) = rest.strip_prefix(b".") {
        let mut digit_count = 0usize;
        let mut scale = 0.1_f64;
        for &b in after_dot {
            if !b.is_ascii_digit() {
                break;
            }
            if digit_count < 9 {
                frac_secs += f64::from(b - b'0') * scale;
                scale *= 0.1;
            }
            digit_count += 1;
        }
        if digit_count == 0 {
            return None;
        }
        rest = after_dot.get(digit_count..)?;
    }

    let offset_secs: i64 = match rest {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), h0, h1, b':', m0, m1] => {
            let tz_h = parse_ascii_u32(&[*h0, *h1])?;
            let tz_m = parse_ascii_u32(&[*m0, *m1])?;
            if tz_h > 23 || tz_m > 59 {
                return None;
            }
            let total = i64::from(tz_h) * 3_600 + i64::from(tz_m) * 60;
            if *sign == b'-' { -total } else { total }
        }
        _ => return None,
    };

    let days = days_from_civil(year, month, day);
    let whole_secs =
        days * 86_400 + i64::from(hour) * 3_600 + i64::from(minute) * 60 + i64::from(second)
            - offset_secs;
    Some(whole_secs as f64 + frac_secs)
}

fn parse_timestamp_epoch(value: &serde_json::Value) -> Option<f64> {
    match value {
        serde_json::Value::Number(n) => n.as_f64().filter(|v| v.is_finite()),
        serde_json::Value::String(s) => parse_rfc3339_epoch(s),
        _ => None,
    }
}

fn compute_live_elapsed(
    elapsed: f64,
    timestamp_epoch: Option<f64>,
    playback_rate: Option<f64>,
    playing: bool,
    duration: Option<f64>,
    now_epoch: f64,
) -> f64 {
    let base = if elapsed.is_finite() {
        elapsed.max(0.0)
    } else {
        0.0
    };
    let live = if playing
        && now_epoch.is_finite()
        && let Some(ts) = timestamp_epoch.filter(|t| t.is_finite())
    {
        let rate = match playback_rate {
            Some(r) if r.is_finite() && r >= 0.0 => r,
            Some(_) => 0.0,
            None => 1.0,
        };
        let dt = (now_epoch - ts).max(0.0);
        let advanced = base + dt * rate;
        if advanced.is_finite() { advanced } else { base }
    } else {
        base
    };
    let clamped = live.max(0.0);
    match duration {
        Some(dur) if dur.is_finite() && dur > 0.0 => clamped.min(dur),
        _ => clamped,
    }
}

const fn b64_encode_sextet(v: u8) -> u8 {
    let idx = v & 0x3f;
    match idx {
        0..=25 => b'A' + idx,
        26..=51 => b'a' + (idx - 26),
        52..=61 => b'0' + (idx - 52),
        62 => b'+',
        _ => b'/',
    }
}

const fn b64_decode_byte(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn encode_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let (chunks, rem) = bytes.as_chunks::<3>();
    for &[b0, b1, b2] in chunks {
        out.push(char::from(b64_encode_sextet(b0 >> 2)));
        out.push(char::from(b64_encode_sextet(
            ((b0 & 0x03) << 4) | (b1 >> 4),
        )));
        out.push(char::from(b64_encode_sextet(
            ((b1 & 0x0f) << 2) | (b2 >> 6),
        )));
        out.push(char::from(b64_encode_sextet(b2 & 0x3f)));
    }
    match *rem {
        [b0] => {
            out.push(char::from(b64_encode_sextet(b0 >> 2)));
            out.push(char::from(b64_encode_sextet((b0 & 0x03) << 4)));
            out.push('=');
            out.push('=');
        }
        [b0, b1] => {
            out.push(char::from(b64_encode_sextet(b0 >> 2)));
            out.push(char::from(b64_encode_sextet(
                ((b0 & 0x03) << 4) | (b1 >> 4),
            )));
            out.push(char::from(b64_encode_sextet((b1 & 0x0f) << 2)));
            out.push('=');
        }
        _ => {}
    }
    out
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let filtered: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if filtered.is_empty() || filtered.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity((filtered.len() / 4) * 3 + 2);
    let mut iter = filtered.chunks(4).peekable();
    while let Some(chunk) = iter.next() {
        let is_last = iter.peek().is_none();
        match *chunk {
            [a, b, b'=', b'='] | [a, b] if is_last => {
                let (v0, v1) = (b64_decode_byte(a)?, b64_decode_byte(b)?);
                out.push((v0 << 2) | (v1 >> 4));
            }
            [a, b, c, b'='] | [a, b, c] if is_last => {
                let (v0, v1, v2) = (
                    b64_decode_byte(a)?,
                    b64_decode_byte(b)?,
                    b64_decode_byte(c)?,
                );
                out.push((v0 << 2) | (v1 >> 4));
                out.push((v1 << 4) | (v2 >> 2));
            }
            [a, b, c, d] => {
                let (v0, v1, v2, v3) = (
                    b64_decode_byte(a)?,
                    b64_decode_byte(b)?,
                    b64_decode_byte(c)?,
                    b64_decode_byte(d)?,
                );
                out.push((v0 << 2) | (v1 >> 4));
                out.push((v1 << 4) | (v2 >> 2));
                out.push((v2 << 6) | v3);
            }
            _ => return None,
        }
    }
    Some(out)
}

fn decode_base64_prefix(input: &str) -> Option<Vec<u8>> {
    let prefix: String = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .take(16)
        .map(char::from)
        .collect();
    let aligned_len = (prefix.len() / 4) * 4;
    if aligned_len < 4 {
        return None;
    }
    decode_base64(prefix.get(..aligned_len)?)
}

fn canonical_supported_mime(mime: &str) -> Option<&'static str> {
    let base = mime.split(';').next()?.trim();
    if base.eq_ignore_ascii_case("image/png") {
        Some("image/png")
    } else if base.eq_ignore_ascii_case("image/jpeg") || base.eq_ignore_ascii_case("image/jpg") {
        Some("image/jpeg")
    } else if base.eq_ignore_ascii_case("image/webp") {
        Some("image/webp")
    } else {
        None
    }
}

fn sniff_supported_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&PNG_MAGIC) {
        Some("image/png")
    } else if bytes.starts_with(&JPEG_MAGIC) {
        Some("image/jpeg")
    } else if bytes.get(..4) == Some(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

fn is_tiff_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(b"II*\x00") || bytes.starts_with(b"MM\x00*")
}

fn convert_image_bytes_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.is_empty() {
        return None;
    }
    autoreleasepool(|_| {
        let data = NSData::with_bytes(bytes);
        let cls = AnyClass::get(c"NSBitmapImageRep")?;
        // SAFETY: `[NSBitmapImageRep imageRepWithData:]` is a standard AppKit class method
        // returning an autoreleased `NSBitmapImageRep` or nil for valid `NSData`.
        let rep: Option<Retained<AnyObject>> = unsafe { msg_send![cls, imageRepWithData: &*data] };
        let rep = rep?;
        let empty_props: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::new();
        // SAFETY: `representationUsingType:properties:` takes `NSBitmapImageFileTypePNG` (4)
        // and an immutable empty `NSDictionary`, returning an autoreleased `NSData` or nil.
        let png: Option<Retained<NSData>> = unsafe {
            msg_send![
                &*rep,
                representationUsingType: NS_BITMAP_IMAGE_FILE_TYPE_PNG,
                properties: &*empty_props
            ]
        };
        let png = png?;
        let out = png.to_vec();
        (!out.is_empty()).then_some(out)
    })
}

fn normalize_artwork(raw_b64: &str, declared_mime: Option<&str>) -> Option<String> {
    if raw_b64.is_empty() {
        return None;
    }
    let prefix = decode_base64_prefix(raw_b64);
    if let Some(mime) = prefix.as_deref().and_then(sniff_supported_mime) {
        return Some(format!("data:{mime};base64,{raw_b64}"));
    }
    if let Some(decoded) = decode_base64(raw_b64)
        && let Some(png_bytes) = convert_image_bytes_to_png(&decoded)
    {
        let png_b64 = encode_base64(&png_bytes);
        return Some(format!("data:image/png;base64,{png_b64}"));
    }
    let is_tiff = prefix.as_deref().is_some_and(is_tiff_magic);
    if !is_tiff && let Some(mime) = declared_mime.and_then(canonical_supported_mime) {
        return Some(format!("data:{mime};base64,{raw_b64}"));
    }
    None
}

fn non_empty_str<'a>(obj: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    obj.get(key)
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
}

fn non_negative_f64(obj: &serde_json::Value, key: &str) -> Option<f64> {
    obj.get(key)
        .and_then(serde_json::Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn parse_cached_snapshot(raw: &str) -> Option<CachedSnapshot> {
    let v = serde_json::from_str::<serde_json::Value>(raw).ok()?;
    let payload = v.get("payload").unwrap_or(&v);
    if payload.is_null() {
        return Some(CachedSnapshot::EMPTY);
    }
    let declared_mime = non_empty_str(payload, "artworkMimeType");
    let artwork = non_empty_str(payload, "artworkData")
        .and_then(|data| normalize_artwork(data, declared_mime));
    let snapshot = NowPlayingSnapshot {
        title: non_empty_str(payload, "title").map(ToOwned::to_owned),
        artist: non_empty_str(payload, "artist").map(ToOwned::to_owned),
        album: non_empty_str(payload, "album").map(ToOwned::to_owned),
        is_playing: payload
            .get("playing")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        duration: non_negative_f64(payload, "duration"),
        elapsed: non_negative_f64(payload, "elapsedTime"),
        artwork,
    };
    Some(CachedSnapshot {
        snapshot,
        timestamp_epoch: payload.get("timestamp").and_then(parse_timestamp_epoch),
        playback_rate: non_negative_f64(payload, "playbackRate"),
    })
}

fn validate_seek_micros(seconds: f64) -> Option<u64> {
    if !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    let micros = (seconds * 1_000_000.0).round();
    if !micros.is_finite() || micros < 0.0 || micros >= i64::MAX as f64 {
        return None;
    }
    Some(micros as u64)
}

fn ensure_stream_started() {
    STREAM_STARTED.get_or_init(|| {
        drop(
            std::thread::Builder::new()
                .name("gary-nowplaying-stream".to_owned())
                .spawn(stream_loop),
        );
    });
}

fn stream_loop() {
    loop {
        let (Some(script), Some(framework)) = (adapter_script(), adapter_framework()) else {
            return;
        };
        let mut cmd = Command::new("/usr/bin/perl");
        cmd.arg(script)
            .arg(framework)
            .args(["stream", "--no-diff"])
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Ok(mut child) = cmd.spawn() {
            if let Some(stdout) = child.stdout.take() {
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    let Ok(text) = line else { break };
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Some(cached) = parse_cached_snapshot(trimmed) {
                        *lock_latest() = cached;
                    }
                }
            }
            let pgid = child.id() as libc::pid_t;
            // SAFETY: `child` was spawned in its own process group (`process_group(0)`).
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
            drop(child.kill());
            drop(child.wait());
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "macOS stream worker waits briefly before reconnecting after EOF"
        )]
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn run_adapter(args: &[&str], timeout: Duration) -> Result<(), String> {
    let script = adapter_script().ok_or_else(|| "adapter script unavailable".to_owned())?;
    let framework =
        adapter_framework().ok_or_else(|| "adapter framework unavailable".to_owned())?;
    let mut cmd = Command::new("/usr/bin/perl");
    cmd.arg(script)
        .arg(framework)
        .args(args)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| format!("spawn failed: {e}"))?;

    #[expect(
        clippy::disallowed_methods,
        reason = "macOS adapter enforces bounded subprocess deadline"
    )]
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                if st.success() {
                    return Ok(());
                }
                return Err(format!("exited with {st}"));
            }
            Ok(None) => {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "macOS adapter checks subprocess deadline"
                )]
                let now = Instant::now();
                if now >= deadline {
                    let pgid = child.id() as libc::pid_t;
                    // SAFETY: `child` was spawned in its own process group (`process_group(0)`).
                    unsafe {
                        libc::kill(-pgid, libc::SIGKILL);
                    }
                    drop(child.kill());
                    drop(child.wait());
                    return Err("timed out".to_owned());
                }
                #[expect(
                    clippy::disallowed_methods,
                    reason = "macOS adapter polls subprocess without busy spinning"
                )]
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(format!("wait failed: {e}")),
        }
    }
}

fn cmd_worker() -> Option<&'static Arc<CommandWorker>> {
    CMD_WORKER.get_or_init(CommandWorker::spawn).as_ref()
}

/// Returns the latest live Now Playing snapshot from the streaming MediaRemote adapter,
/// advancing `elapsed` from the cached `timestamp` and `playbackRate` while playing.
#[must_use]
pub fn now_playing_snapshot() -> NowPlayingSnapshot {
    ensure_stream_started();
    lock_latest().materialize(now_unix_epoch_secs())
}

/// Enqueues a media playback command via `mediaremote-adapter.pl send <code>` without blocking
/// the caller thread. Returns `false` synchronously if the adapter is unavailable, the worker
/// is disconnected, or the bounded queue is full.
#[must_use]
pub fn send_media_command(cmd: MediaCommand) -> bool {
    if !adapter_available() {
        return false;
    }
    let code = match cmd {
        MediaCommand::Play => "0",
        MediaCommand::Pause => "1",
        MediaCommand::Toggle => "2",
        MediaCommand::Next => "4",
        MediaCommand::Previous => "5",
    };
    let Some(worker) = cmd_worker() else {
        return false;
    };
    worker.enqueue(CommandRequest::Send(code))
}

/// Validates `seconds` synchronously and enqueues a seek via `mediaremote-adapter.pl seek
/// <microseconds>` without blocking the caller thread.
#[must_use]
pub fn seek_media(seconds: f64) -> bool {
    let Some(micros) = validate_seek_micros(seconds) else {
        return false;
    };
    if !adapter_available() {
        return false;
    }
    let Some(worker) = cmd_worker() else {
        return false;
    };
    worker.enqueue(CommandRequest::Seek(micros))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_snapshot(raw: &str, now_epoch: f64) -> Option<NowPlayingSnapshot> {
        parse_cached_snapshot(raw).map(|cached| cached.materialize(now_epoch))
    }

    fn minimal_1x1_rgb_tiff() -> Vec<u8> {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());

        let entries: &[(u16, u16, u32, u32)] = &[
            (256, 4, 1, 1),
            (257, 4, 1, 1),
            (258, 3, 3, 134),
            (259, 3, 1, 1),
            (262, 3, 1, 2),
            (273, 4, 1, 140),
            (277, 3, 1, 3),
            (278, 4, 1, 1),
            (279, 4, 1, 3),
            (284, 3, 1, 1),
        ];
        tiff.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for &(tag, ty, count, val) in entries {
            tiff.extend_from_slice(&tag.to_le_bytes());
            tiff.extend_from_slice(&ty.to_le_bytes());
            tiff.extend_from_slice(&count.to_le_bytes());
            tiff.extend_from_slice(&val.to_le_bytes());
        }
        tiff.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(tiff.len(), 134);
        tiff.extend_from_slice(&8u16.to_le_bytes());
        tiff.extend_from_slice(&8u16.to_le_bytes());
        tiff.extend_from_slice(&8u16.to_le_bytes());
        assert_eq!(tiff.len(), 140);
        tiff.extend_from_slice(&[0xFF, 0x00, 0x80]);
        tiff
    }

    #[test]
    fn rfc3339_parser_handles_utc_fractional_offsets_and_leap_years() {
        assert_eq!(parse_rfc3339_epoch("1970-01-01T00:00:00Z"), Some(0.0));
        assert_eq!(parse_rfc3339_epoch("1970-01-01T00:00:01.5Z"), Some(1.5));
        assert_eq!(
            parse_rfc3339_epoch("2024-02-29T12:30:45Z"),
            Some(1_709_209_845.0)
        );
        assert_eq!(
            parse_rfc3339_epoch("2024-02-29T14:30:45+02:00"),
            Some(1_709_209_845.0)
        );
        assert_eq!(
            parse_rfc3339_epoch("2024-02-29T07:30:45-05:00"),
            Some(1_709_209_845.0)
        );
        assert_eq!(parse_rfc3339_epoch("2023-02-29T00:00:00Z"), None);
        assert_eq!(parse_rfc3339_epoch("2024-13-01T00:00:00Z"), None);
        assert_eq!(parse_rfc3339_epoch("2024-01-01T25:00:00Z"), None);
        assert_eq!(parse_rfc3339_epoch("2024-01-01T00:00:00"), None);
        assert_eq!(parse_rfc3339_epoch("not-a-timestamp"), None);
    }

    #[test]
    fn parse_snapshot_advances_live_elapsed_when_playing() {
        let raw = r#"{
            "payload": {
                "title": "Song",
                "artist": "Artist",
                "playing": true,
                "duration": 240.0,
                "elapsedTime": 30.0,
                "playbackRate": 1.0,
                "timestamp": "2024-02-29T12:30:00Z"
            }
        }"#;
        let now = parse_rfc3339_epoch("2024-02-29T12:30:45Z").expect("valid timestamp");
        let snap = parse_snapshot(raw, now).expect("valid snapshot");
        assert_eq!(snap.elapsed, Some(75.0));
        assert_eq!(snap.duration, Some(240.0));
        assert!(snap.is_playing);
    }

    #[test]
    fn parse_snapshot_respects_custom_playback_rate_and_default_rate() {
        let fast = r#"{
            "payload": {
                "title": "Podcast",
                "playing": true,
                "duration": 600.0,
                "elapsedTime": 10.0,
                "playbackRate": 1.5,
                "timestamp": 1000.0
            }
        }"#;
        let snap = parse_snapshot(fast, 1020.0).expect("valid snapshot");
        assert_eq!(snap.elapsed, Some(40.0));

        let omitted_rate = r#"{
            "payload": {
                "title": "Track",
                "playing": true,
                "duration": 200.0,
                "elapsedTime": 15.0,
                "timestamp": 1000.0
            }
        }"#;
        let snap = parse_snapshot(omitted_rate, 1025.0).expect("valid snapshot");
        assert_eq!(snap.elapsed, Some(40.0));

        let zero_rate = r#"{
            "payload": {
                "title": "Buffering",
                "playing": true,
                "duration": 200.0,
                "elapsedTime": 15.0,
                "playbackRate": 0.0,
                "timestamp": 1000.0
            }
        }"#;
        let snap = parse_snapshot(zero_rate, 1060.0).expect("valid snapshot");
        assert_eq!(snap.elapsed, Some(15.0));
    }

    #[test]
    fn parse_snapshot_freezes_elapsed_when_paused() {
        let raw = r#"{
            "payload": {
                "title": "Paused Track",
                "playing": false,
                "duration": 200.0,
                "elapsedTime": 42.5,
                "playbackRate": 1.0,
                "timestamp": "2024-02-29T12:30:00Z"
            }
        }"#;
        let now = parse_rfc3339_epoch("2024-02-29T12:35:00Z").expect("valid timestamp");
        let snap = parse_snapshot(raw, now).expect("valid snapshot");
        assert_eq!(snap.elapsed, Some(42.5));
        assert!(!snap.is_playing);
    }

    #[test]
    fn parse_snapshot_handles_negative_clock_skew_duration_clamp_and_missing_timestamp() {
        let skewed = r#"{
            "payload": {
                "title": "Skew",
                "playing": true,
                "duration": 180.0,
                "elapsedTime": 50.0,
                "playbackRate": 1.0,
                "timestamp": "2024-02-29T12:31:00Z"
            }
        }"#;
        let earlier = parse_rfc3339_epoch("2024-02-29T12:30:00Z").expect("valid timestamp");
        assert_eq!(
            parse_snapshot(skewed, earlier).expect("snap").elapsed,
            Some(50.0)
        );

        let past_end = parse_rfc3339_epoch("2024-02-29T12:40:00Z").expect("valid timestamp");
        assert_eq!(
            parse_snapshot(skewed, past_end).expect("snap").elapsed,
            Some(180.0)
        );

        let missing_ts = r#"{
            "payload": {
                "title": "No Timestamp",
                "playing": true,
                "duration": 180.0,
                "elapsedTime": 25.0,
                "playbackRate": 1.0
            }
        }"#;
        assert_eq!(
            parse_snapshot(missing_ts, past_end).expect("snap").elapsed,
            Some(25.0)
        );
    }

    #[test]
    fn cached_snapshot_recomputes_elapsed_on_subsequent_reads() {
        let raw = r#"{
            "payload": {
                "title": "Live Track",
                "playing": true,
                "duration": 300.0,
                "elapsedTime": 10.0,
                "playbackRate": 1.0,
                "timestamp": "2024-02-29T12:00:00Z"
            }
        }"#;
        let cached = parse_cached_snapshot(raw).expect("cached snapshot");
        let t0 = parse_rfc3339_epoch("2024-02-29T12:00:00Z").expect("t0");
        let t1 = parse_rfc3339_epoch("2024-02-29T12:00:35Z").expect("t1");
        let t2 = parse_rfc3339_epoch("2024-02-29T12:06:00Z").expect("t2");

        assert_eq!(cached.materialize(t0).elapsed, Some(10.0));
        assert_eq!(cached.materialize(t1).elapsed, Some(45.0));
        assert_eq!(cached.materialize(t2).elapsed, Some(300.0));
    }

    #[test]
    fn seek_media_rejects_invalid_floats_synchronously() {
        assert!(!seek_media(f64::NAN));
        assert!(!seek_media(f64::INFINITY));
        assert!(!seek_media(f64::NEG_INFINITY));
        assert!(!seek_media(-0.001));
        assert!(!seek_media(-100.0));
        assert!(!seek_media(1e20));

        assert_eq!(validate_seek_micros(0.0), Some(0));
        assert_eq!(validate_seek_micros(12.345_678), Some(12_345_678));
        assert_eq!(validate_seek_micros(-0.0), Some(0));
        assert_eq!(validate_seek_micros(f64::NAN), None);
        assert_eq!(validate_seek_micros(f64::INFINITY), None);
        assert_eq!(validate_seek_micros(-1.0), None);
        assert_eq!(validate_seek_micros(1e20), None);
    }

    #[test]
    fn command_queue_coalesces_seeks_enforces_bound_and_rejects_when_closed() {
        let mut q = CommandQueue::new(3);
        assert!(q.enqueue(CommandRequest::Send("2")));
        assert!(q.enqueue(CommandRequest::Seek(1_000_000)));
        assert!(q.enqueue(CommandRequest::Seek(2_000_000)));
        assert!(q.enqueue(CommandRequest::Seek(3_500_000)));
        assert!(q.enqueue(CommandRequest::Send("4")));
        assert!(!q.enqueue(CommandRequest::Send("5")));

        assert_eq!(q.pop(), Some(CommandRequest::Send("2")));
        assert_eq!(q.pop(), Some(CommandRequest::Seek(3_500_000)));
        assert_eq!(q.pop(), Some(CommandRequest::Send("4")));
        assert_eq!(q.pop(), None);

        q.close();
        assert!(!q.enqueue(CommandRequest::Send("0")));
        assert!(!q.enqueue(CommandRequest::Seek(0)));
    }

    #[test]
    fn artwork_converts_tiff_to_png_and_preserves_png_jpeg_webp() {
        let tiff_b64 = encode_base64(&minimal_1x1_rgb_tiff());
        let raw_tiff = serde_json::json!({
            "payload": {
                "title": "Apple Music",
                "playing": true,
                "artworkMimeType": "image/tiff",
                "artworkData": tiff_b64,
            }
        })
        .to_string();
        let snap = parse_snapshot(&raw_tiff, 0.0).expect("tiff snapshot");
        let data_url = snap.artwork.expect("converted png artwork");
        let png_b64 = data_url
            .strip_prefix("data:image/png;base64,")
            .expect("must convert tiff to data:image/png;base64,");
        let png_bytes = decode_base64(png_b64).expect("valid base64 png");
        assert!(png_bytes.starts_with(&PNG_MAGIC));

        let raw_tiff_mislabeled = serde_json::json!({
            "payload": {
                "title": "Mislabeled TIFF",
                "playing": true,
                "artworkMimeType": "image/jpeg",
                "artworkData": tiff_b64,
            }
        })
        .to_string();
        let snap_mislabeled =
            parse_snapshot(&raw_tiff_mislabeled, 0.0).expect("mislabeled tiff snapshot");
        assert!(
            snap_mislabeled
                .artwork
                .as_deref()
                .is_some_and(|u| u.starts_with("data:image/png;base64,"))
        );

        let jpeg_b64 = encode_base64(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10]);
        assert_eq!(
            normalize_artwork(&jpeg_b64, Some("image/jpeg")).as_deref(),
            Some(format!("data:image/jpeg;base64,{jpeg_b64}").as_str())
        );

        let png_header_b64 = encode_base64(&PNG_MAGIC);
        assert_eq!(
            normalize_artwork(&png_header_b64, None).as_deref(),
            Some(format!("data:image/png;base64,{png_header_b64}").as_str())
        );

        let webp_b64 = encode_base64(b"RIFF\x24\x00\x00\x00WEBP");
        assert_eq!(
            normalize_artwork(&webp_b64, Some("image/webp")).as_deref(),
            Some(format!("data:image/webp;base64,{webp_b64}").as_str())
        );

        let corrupt_tiff_b64 = encode_base64(b"II*\x00not-real-tiff");
        assert_eq!(
            normalize_artwork(&corrupt_tiff_b64, Some("image/tiff")),
            None
        );

        for sample in [b"a".as_slice(), b"ab", b"abc", b"abcd", b"\x00\xff\x80\x7f"] {
            let encoded = encode_base64(sample);
            assert_eq!(decode_base64(&encoded).as_deref(), Some(sample));
        }
    }

    #[test]
    fn parse_snapshot_null_payload_and_missing_adapter_dispatch() {
        assert_eq!(
            parse_snapshot(r#"{"payload": null}"#, 1000.0),
            Some(NowPlayingSnapshot::default())
        );
        if !adapter_available() {
            assert!(!send_media_command(MediaCommand::Toggle));
            assert!(!seek_media(10.0));
        }
    }
}
