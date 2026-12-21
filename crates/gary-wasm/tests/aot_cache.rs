#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_types::Platform;
use gary_types::platform::fake::FakePlatform;
use gary_wasm::{WasmEngine, WasmError, WasmPluginSlot};

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("gary-wasm-cache-{}-{tag}-{id}", std::process::id()));
        drop(fs::remove_dir_all(&path));
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

fn fixture_audio_wasm() -> Option<PathBuf> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tmp/gary-rust-sdk/target/wasm32-wasip2/release/gary_plugin_audio.wasm");
    path.is_file().then_some(path)
}

fn has_files(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() || (path.is_dir() && has_files(&path)) {
            return true;
        }
    }
    false
}

#[expect(
    clippy::disallowed_methods,
    reason = "measure cold vs warm wasm compile duration in integration test"
)]
fn elapsed_ms<T>(f: impl FnOnce() -> T) -> (T, f64) {
    let start = std::time::Instant::now();
    let out = f();
    (out, start.elapsed().as_secs_f64() * 1_000.0)
}

#[test]
fn cold_compile_populates_cache_and_warm_engine_reuses_it() {
    let Some(wasm_path) = fixture_audio_wasm() else {
        eprintln!("skipping aot_cache roundtrip test: gary_plugin_audio.wasm not found");
        return;
    };
    let bytes = fs::read(&wasm_path).expect("read audio wasm fixture");
    let cache = TempDir::new("roundtrip");
    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());

    let cold_engine =
        WasmEngine::with_cache_dir(Some(cache.path())).expect("create cold cached engine");
    assert!(
        cache.path().is_dir(),
        "with_cache_dir must create the cache directory"
    );

    let (cold_slot, cold_ms) = elapsed_ms(|| {
        WasmPluginSlot::load_bytes(
            &cold_engine,
            &bytes,
            "test.audio",
            Arc::clone(&platform),
            BTreeSet::new(),
        )
        .expect("cold compile succeeds")
    });
    drop(cold_slot);
    drop(cold_engine);

    assert!(
        has_files(cache.path()),
        "cold compile must populate cache dir {}",
        cache.path().display()
    );

    let warm_engine =
        WasmEngine::with_cache_dir(Some(cache.path())).expect("create warm cached engine");
    let (warm_slot, warm_ms) = elapsed_ms(|| {
        WasmPluginSlot::load_bytes(
            &warm_engine,
            &bytes,
            "test.audio",
            platform,
            BTreeSet::new(),
        )
        .expect("warm compile succeeds")
    });
    warm_slot
        .check_invariants()
        .expect("warm slot invariants hold");

    println!("aot_cache audio compile: cold={cold_ms:.2}ms warm={warm_ms:.2}ms");
}

#[test]
fn corrupt_wasm_returns_compile_error_and_does_not_poison_cache() {
    let cache = TempDir::new("corrupt");
    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
    let engine = WasmEngine::with_cache_dir(Some(cache.path())).expect("create cached engine");

    for bad in [
        b"".as_slice(),
        b"not a wasm component".as_slice(),
        b"\0asm\x01\x00\x00\x00".as_slice(),
    ] {
        let res = WasmPluginSlot::load_bytes(
            &engine,
            bad,
            "test.corrupt",
            Arc::clone(&platform),
            BTreeSet::new(),
        );
        assert!(
            matches!(res, Err(WasmError::Compile(_))),
            "expected Compile error for corrupt wasm ({} bytes)",
            bad.len()
        );
    }

    if let Some(wasm_path) = fixture_audio_wasm() {
        let bytes = fs::read(&wasm_path).expect("read audio wasm fixture");
        let slot = WasmPluginSlot::load_bytes(
            &engine,
            &bytes,
            "test.audio.same",
            Arc::clone(&platform),
            BTreeSet::new(),
        )
        .expect("valid compile succeeds on same engine after corrupt inputs");
        slot.check_invariants()
            .expect("slot invariants hold after recovery");

        let fresh_engine =
            WasmEngine::with_cache_dir(Some(cache.path())).expect("reopen cached engine");
        let fresh_slot = WasmPluginSlot::load_bytes(
            &fresh_engine,
            &bytes,
            "test.audio.fresh",
            platform,
            BTreeSet::new(),
        )
        .expect("valid compile succeeds on fresh engine sharing cache dir");
        fresh_slot
            .check_invariants()
            .expect("fresh slot invariants hold");
    }
}
