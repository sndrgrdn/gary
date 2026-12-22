#![allow(unsafe_code)]

//! NowPlaying adapter using Gary's bundled `mediaremote-adapter.pl` (`stream --no-diff`) in a
//! dedicated background thread for sub-100ms play/pause/track/artwork updates, plus non-blocking
//! bounded command/seek dispatch.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gary_types::{MediaCommand, NowPlayingSnapshot};
use objc2::msg_send;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::{NSData, NSDictionary, NSString};
use serde::Deserialize;

use crate::cache::{lock_unpoisoned, wait_unpoisoned};

const CMD_QUEUE_CAPACITY: usize = 16;
const CMD_TIMEOUT: Duration = Duration::from_millis(1500);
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
                        lock_unpoisoned(&self.0.queue).close();
                    }
                }
                let _guard = CloseOnDrop(Arc::clone(&bg));
                loop {
                    let req = {
                        let mut q = lock_unpoisoned(&bg.queue);
                        while q.items.is_empty() && !q.closed {
                            q = wait_unpoisoned(&bg.ready, q);
                        }
                        let Some(req) = q.pop() else { return };
                        req
                    };
                    match req {
                        CommandRequest::Send(code) => {
                            if let Err(err) = run_adapter(&["send", code], CMD_TIMEOUT) {
                                eprintln!("gary-macos nowplaying: send {code} failed: {err}");
                            }
                        }
                        CommandRequest::Seek(micros) => {
                            let micros_str = micros.to_string();
                            if let Err(err) = run_adapter(&["seek", &micros_str], CMD_TIMEOUT) {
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
        let mut q = lock_unpoisoned(&self.queue);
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

fn now_unix_epoch_secs() -> f64 {
    #[expect(
        clippy::disallowed_methods,
        reason = "macOS now-playing adapter compares MediaRemote UTC timestamps against live wall clock"
    )]
    let now = SystemTime::now();
    now.duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn bundle_contents_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()?
        .parent()?
        .parent()
        .map(Path::to_path_buf)
}

fn adapter_script() -> Option<&'static PathBuf> {
    ADAPTER_PATH
        .get_or_init(|| {
            let bundled = bundle_contents_dir()
                .map(|c| c.join("Resources/mediaremote-adapter/mediaremote-adapter.pl"));
            let dev = std::env::current_dir()
                .ok()
                .map(|cwd| cwd.join("Vendor/mediaremote-adapter/bin/mediaremote-adapter.pl"));
            [bundled, dev].into_iter().flatten().find(|p| p.is_file())
        })
        .as_ref()
}

fn adapter_framework() -> Option<&'static PathBuf> {
    FRAMEWORK_PATH
        .get_or_init(|| {
            let path = bundle_contents_dir()?.join("Frameworks/MediaRemoteAdapter.framework");
            path.is_dir().then_some(path)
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
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(bytes).ok()?.parse().ok()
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

#[derive(Deserialize)]
#[serde(untagged)]
enum RawTimestamp<'a> {
    Number(f64),
    String(#[serde(borrow)] Cow<'a, str>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPayload<'a> {
    #[serde(borrow)]
    title: Option<Cow<'a, str>>,
    #[serde(borrow)]
    artist: Option<Cow<'a, str>>,
    #[serde(borrow)]
    album: Option<Cow<'a, str>>,
    playing: Option<bool>,
    duration: Option<f64>,
    elapsed_time: Option<f64>,
    #[serde(borrow)]
    timestamp: Option<RawTimestamp<'a>>,
    playback_rate: Option<f64>,
    #[serde(borrow)]
    artwork_mime_type: Option<Cow<'a, str>>,
    #[serde(borrow)]
    artwork_data: Option<Cow<'a, str>>,
}

fn some_option<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
struct RawEnvelope<'a> {
    #[serde(borrow, default, deserialize_with = "some_option")]
    payload: Option<Option<RawPayload<'a>>>,
}

fn parse_timestamp_epoch(value: RawTimestamp<'_>) -> Option<f64> {
    match value {
        RawTimestamp::Number(n) => n.is_finite().then_some(n),
        RawTimestamp::String(s) => parse_rfc3339_epoch(&s),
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

fn decode_base64_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.is_empty() || bytes.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3 + 2);
    let mut iter = bytes.chunks(4).peekable();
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

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let filtered: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    decode_base64_bytes(&filtered)
}

fn decode_base64_prefix(input: &str) -> Option<Vec<u8>> {
    let prefix: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .take(16)
        .collect();
    let aligned_len = (prefix.len() / 4) * 4;
    (aligned_len >= 4).then(|| decode_base64_bytes(prefix.get(..aligned_len)?))?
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

fn normalize_artwork(raw_b64: &str, declared_mime: Option<&str>) -> Option<Arc<str>> {
    if raw_b64.is_empty() {
        return None;
    }
    let prefix = decode_base64_prefix(raw_b64);
    if let Some(mime) = prefix.as_deref().and_then(sniff_supported_mime) {
        return Some(Arc::from(format!("data:{mime};base64,{raw_b64}")));
    }
    if let Some(decoded) = decode_base64(raw_b64)
        && let Some(png_bytes) = convert_image_bytes_to_png(&decoded)
    {
        let png_b64 = encode_base64(&png_bytes);
        return Some(Arc::from(format!("data:image/png;base64,{png_b64}")));
    }
    let is_tiff = prefix.as_deref().is_some_and(is_tiff_magic);
    if !is_tiff && let Some(mime) = declared_mime.and_then(canonical_supported_mime) {
        return Some(Arc::from(format!("data:{mime};base64,{raw_b64}")));
    }
    None
}

fn non_empty_owned(value: Option<Cow<'_, str>>) -> Option<String> {
    value.filter(|s| !s.is_empty()).map(Cow::into_owned)
}

fn non_negative_f64(value: Option<f64>) -> Option<f64> {
    value.filter(|v| v.is_finite() && *v >= 0.0)
}

fn parse_cached_snapshot(raw: &str) -> Option<CachedSnapshot> {
    let envelope = serde_json::from_str::<RawEnvelope<'_>>(raw).ok()?;
    let payload = match envelope.payload {
        Some(Some(payload)) => payload,
        Some(None) => return Some(CachedSnapshot::EMPTY),
        None => serde_json::from_str::<RawPayload<'_>>(raw).ok()?,
    };
    let declared_mime = payload
        .artwork_mime_type
        .as_deref()
        .filter(|s| !s.is_empty());
    let artwork = payload
        .artwork_data
        .as_deref()
        .filter(|s| !s.is_empty())
        .and_then(|data| normalize_artwork(data, declared_mime));
    let snapshot = NowPlayingSnapshot {
        title: non_empty_owned(payload.title),
        artist: non_empty_owned(payload.artist),
        album: non_empty_owned(payload.album),
        is_playing: payload.playing.unwrap_or(false),
        duration: non_negative_f64(payload.duration),
        elapsed: non_negative_f64(payload.elapsed_time),
        artwork,
    };
    Some(CachedSnapshot {
        snapshot,
        timestamp_epoch: payload.timestamp.and_then(parse_timestamp_epoch),
        playback_rate: non_negative_f64(payload.playback_rate),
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

fn adapter_command(args: &[&str], stdout: Stdio) -> Result<Command, String> {
    let script = adapter_script().ok_or_else(|| "adapter script unavailable".to_owned())?;
    let framework =
        adapter_framework().ok_or_else(|| "adapter framework unavailable".to_owned())?;
    let mut cmd = Command::new("/usr/bin/perl");
    cmd.arg(script)
        .arg(framework)
        .args(args)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(Stdio::null());
    Ok(cmd)
}

fn kill_child_group(child: &mut Child) {
    let pgid = child.id() as libc::pid_t;
    // SAFETY: `child` was spawned in its own process group (`process_group(0)`).
    unsafe {
        libc::kill(-pgid, libc::SIGKILL);
    }
    drop(child.kill());
    drop(child.wait());
}

fn stream_loop() {
    loop {
        let Ok(mut cmd) = adapter_command(&["stream", "--no-diff"], Stdio::piped()) else {
            return;
        };
        if let Ok(mut child) = cmd.spawn() {
            if let Some(stdout) = child.stdout.take() {
                for line in BufReader::new(stdout).lines() {
                    let Ok(text) = line else { break };
                    let trimmed = text.trim();
                    if !trimmed.is_empty()
                        && let Some(cached) = parse_cached_snapshot(trimmed)
                    {
                        let (prev, changed) = {
                            let mut guard = lock_unpoisoned(&LATEST);
                            let diff = cached.snapshot != guard.snapshot
                                || cached.timestamp_epoch != guard.timestamp_epoch
                                || cached.playback_rate != guard.playback_rate;
                            (std::mem::replace(&mut *guard, cached), diff)
                        };
                        drop(prev);
                        if changed {
                            crate::feed_wake::notify(gary_types::CapabilityName::NowPlaying);
                        }
                    }
                }
            }
            kill_child_group(&mut child);
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "macOS stream worker waits briefly before reconnecting after EOF"
        )]
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn run_adapter(args: &[&str], timeout: Duration) -> Result<(), String> {
    let mut child = adapter_command(args, Stdio::null())?
        .spawn()
        .map_err(|e| format!("spawn failed: {e}"))?;

    #[expect(
        clippy::disallowed_methods,
        reason = "macOS adapter enforces bounded subprocess deadline"
    )]
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => return Ok(()),
            Ok(Some(st)) => return Err(format!("exited with {st}")),
            Ok(None) => {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "macOS adapter checks subprocess deadline"
                )]
                let now = Instant::now();
                if now >= deadline {
                    kill_child_group(&mut child);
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

fn dispatch_command(request: CommandRequest) -> bool {
    adapter_available()
        && CMD_WORKER
            .get_or_init(CommandWorker::spawn)
            .as_ref()
            .is_some_and(|worker| worker.enqueue(request))
}

/// Returns the latest live Now Playing snapshot from the streaming MediaRemote adapter,
/// advancing `elapsed` from the cached `timestamp` and `playbackRate` while playing.
#[must_use]
pub fn now_playing_snapshot() -> NowPlayingSnapshot {
    ensure_stream_started();
    lock_unpoisoned(&LATEST).materialize(now_unix_epoch_secs())
}

/// Enqueues a media playback command via `mediaremote-adapter.pl send <code>` without blocking
/// the caller thread. Returns `false` synchronously if the adapter is unavailable, the worker
/// is disconnected, or the bounded queue is full.
#[must_use]
pub fn send_media_command(cmd: MediaCommand) -> bool {
    let code = match cmd {
        MediaCommand::Play => "0",
        MediaCommand::Pause => "1",
        MediaCommand::Toggle => "2",
        MediaCommand::Next => "4",
        MediaCommand::Previous => "5",
    };
    dispatch_command(CommandRequest::Send(code))
}

/// Validates `seconds` synchronously and enqueues a seek via `mediaremote-adapter.pl seek
/// <microseconds>` without blocking the caller thread.
#[must_use]
pub fn seek_media(seconds: f64) -> bool {
    validate_seek_micros(seconds)
        .is_some_and(|micros| dispatch_command(CommandRequest::Seek(micros)))
}
