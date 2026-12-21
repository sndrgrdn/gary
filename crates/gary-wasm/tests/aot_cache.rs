#![forbid(unsafe_code)]
#![allow(clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;

use gary_types::platform::fake::FakePlatform;
use gary_types::{CapabilityName, ClockSnapshot, Platform, Topic, TopicCapability};
use gary_wasm::{WasmEngine, WasmError, WasmPluginSlot};

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

const PROBE_SURFACES: [&str; 3] = ["bar", "osd", "main"];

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

fn probe_wasm_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/wasm-probe/probe.wasm")
}

fn probe_wasm_bytes() -> Vec<u8> {
    let path = probe_wasm_path();
    fs::read(&path).expect("hermetic probe.wasm fixture must exist and be readable")
}

fn probe_subscribed_topics() -> BTreeSet<Topic> {
    [
        CapabilityName::Clock,
        CapabilityName::Audio,
        CapabilityName::Brightness,
        CapabilityName::Bluetooth,
        CapabilityName::NowPlaying,
        CapabilityName::WiFi,
        CapabilityName::Battery,
        CapabilityName::Focus,
    ]
    .into_iter()
    .map(|cap| Topic::Capability(TopicCapability::new(cap).expect("topic capability")))
    .collect()
}

fn fixed_clock() -> ClockSnapshot {
    ClockSnapshot {
        unix: 1_700_000_000,
        hour: 9,
        minute: 41,
        second: 0,
        text: Arc::from("09:41"),
        formatted: Arc::from("09:41"),
    }
}

fn render_probe_trees(slot: &mut WasmPluginSlot) -> BTreeMap<&'static str, String> {
    slot.seed_platform_topics(Some(&fixed_clock()))
        .expect("seed deterministic platform topics");
    slot.check_invariants()
        .expect("slot invariants hold after seeding");

    let mut rendered = BTreeMap::new();
    for surface in PROBE_SURFACES {
        let tree = slot
            .render(surface)
            .expect("render surface succeeds")
            .expect("probe surface must render a tree");
        tree.check_invariants()
            .expect("rendered tree invariants hold");
        assert!(
            !tree.nodes.is_empty(),
            "probe surface {surface} must produce non-empty tree"
        );
        rendered.insert(surface, format!("{tree:?}"));
    }

    assert!(
        slot.render("unknown-surface")
            .expect("unknown surface render succeeds")
            .is_none(),
        "probe plugin must return None for unknown surface"
    );
    slot.check_invariants()
        .expect("slot invariants hold after rendering");
    rendered
}

fn uncached_reference_trees(bytes: &[u8]) -> BTreeMap<&'static str, String> {
    let engine = WasmEngine::new().expect("create uncached engine");
    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
    let mut slot = WasmPluginSlot::load_bytes(
        &engine,
        bytes,
        "test.probe.uncached",
        platform,
        BTreeSet::new(),
        probe_subscribed_topics(),
    )
    .expect("uncached compile succeeds");
    render_probe_trees(&mut slot)
}

fn collect_files_recursive(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files_recursive(&path, out);
        } else if path.is_file() && path.extension().is_none() {
            let bytes = fs::read(&path).expect("read cached artifact file");
            out.insert(path, bytes);
        }
    }
}

fn collect_module_artifacts(cache_dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    collect_files_recursive(&cache_dir.join("modules"), &mut out);
    out
}

#[cfg(unix)]
fn artifact_inodes(artifacts: &BTreeMap<PathBuf, Vec<u8>>) -> BTreeMap<PathBuf, u64> {
    use std::os::unix::fs::MetadataExt;
    artifacts
        .keys()
        .map(|path| {
            let ino = fs::symlink_metadata(path)
                .expect("stat cached artifact")
                .ino();
            (path.clone(), ino)
        })
        .collect()
}

#[test]
fn cache_dir_rejects_symlinks_and_files_and_sets_private_permissions() {
    let root = TempDir::new("security");
    fs::create_dir_all(root.path()).expect("create temp root");

    let file_path = root.path().join("not-a-dir");
    fs::write(&file_path, b"hello").expect("write regular file");
    assert!(matches!(
        WasmEngine::with_cache_dir(Some(&file_path)),
        Err(WasmError::Io(_))
    ));

    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let target = root.path().join("real-target");
        fs::create_dir_all(&target).expect("create target dir");
        let link = root.path().join("cache-link");
        symlink(&target, &link).expect("create symlink");
        assert!(matches!(
            WasmEngine::with_cache_dir(Some(&link)),
            Err(WasmError::Io(_))
        ));
        assert!(
            fs::read_dir(&target)
                .expect("read target dir")
                .next()
                .is_none(),
            "rejected symlink target must remain untouched"
        );

        let missing_target = root.path().join("missing-target");
        let dangling_link = root.path().join("dangling-link");
        symlink(&missing_target, &dangling_link).expect("create dangling symlink");
        assert!(matches!(
            WasmEngine::with_cache_dir(Some(&dangling_link)),
            Err(WasmError::Io(_))
        ));
        assert!(
            !missing_target.exists(),
            "rejected dangling symlink target must not be created"
        );

        let cache_dir = root.path().join("nested").join("private-cache");
        let _engine = WasmEngine::with_cache_dir(Some(&cache_dir)).expect("create private cache");
        let mode = fs::symlink_metadata(&cache_dir)
            .expect("stat cache dir")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o700,
            "newly created wasm cache dir must have 0700 mode"
        );

        let loose_dir = root.path().join("loose-cache");
        fs::create_dir_all(&loose_dir).expect("create loose dir");
        fs::set_permissions(&loose_dir, fs::Permissions::from_mode(0o755))
            .expect("set loose permissions");
        let _loose_engine =
            WasmEngine::with_cache_dir(Some(&loose_dir)).expect("tighten existing cache dir");
        let tightened = fs::symlink_metadata(&loose_dir)
            .expect("stat tightened cache dir")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            tightened, 0o700,
            "existing wasm cache dir must be tightened to 0700 mode"
        );
    }
}

#[test]
fn cold_compile_populates_cache_and_warm_engine_reuses_it() {
    let bytes = probe_wasm_bytes();
    let uncached_trees = uncached_reference_trees(&bytes);
    let cache = TempDir::new("roundtrip");
    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());

    let cold_engine =
        WasmEngine::with_cache_dir(Some(cache.path())).expect("create cold cached engine");
    assert!(
        cache.path().is_dir(),
        "with_cache_dir must create the cache directory"
    );

    let mut cold_slot = WasmPluginSlot::load_bytes(
        &cold_engine,
        &bytes,
        "test.probe.cold",
        Arc::clone(&platform),
        BTreeSet::new(),
        probe_subscribed_topics(),
    )
    .expect("cold compile succeeds");
    let cold_trees = render_probe_trees(&mut cold_slot);
    drop(cold_slot);
    drop(cold_engine);

    assert_eq!(
        cold_trees, uncached_trees,
        "cold cached compile must render bit-identical trees to uncached engine"
    );

    let cold_artifacts = collect_module_artifacts(cache.path());
    assert!(
        !cold_artifacts.is_empty(),
        "cold compile must populate cached module artifacts under {}",
        cache.path().display()
    );
    assert!(
        cold_artifacts.values().all(|buf| !buf.is_empty()),
        "cached module artifacts must be non-empty"
    );
    #[cfg(unix)]
    let cold_inodes = artifact_inodes(&cold_artifacts);

    let warm_engine =
        WasmEngine::with_cache_dir(Some(cache.path())).expect("create warm cached engine");
    let mut warm_slot = WasmPluginSlot::load_file(
        &warm_engine,
        &probe_wasm_path(),
        "test.probe.warm",
        platform,
        BTreeSet::new(),
        probe_subscribed_topics(),
    )
    .expect("warm compile succeeds");
    let warm_trees = render_probe_trees(&mut warm_slot);
    drop(warm_slot);
    drop(warm_engine);

    assert_eq!(
        warm_trees, uncached_trees,
        "warm cached engine must render bit-identical trees to uncached engine"
    );

    let warm_artifacts = collect_module_artifacts(cache.path());
    assert_eq!(
        warm_artifacts, cold_artifacts,
        "warm load must reuse cached artifacts without rewriting or adding entries"
    );
    #[cfg(unix)]
    assert_eq!(
        artifact_inodes(&warm_artifacts),
        cold_inodes,
        "warm load must reuse existing artifact files in-place"
    );
}

#[test]
fn corrupt_on_disk_cache_artifact_recovers_transparently() {
    let bytes = probe_wasm_bytes();
    let uncached_trees = uncached_reference_trees(&bytes);
    let cache = TempDir::new("corrupt-artifact");
    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());

    let cold_engine =
        WasmEngine::with_cache_dir(Some(cache.path())).expect("create cold cached engine");
    let cold_slot = WasmPluginSlot::load_bytes(
        &cold_engine,
        &bytes,
        "test.probe.seed",
        Arc::clone(&platform),
        BTreeSet::new(),
        probe_subscribed_topics(),
    )
    .expect("initial cold compile succeeds");
    drop(cold_slot);
    drop(cold_engine);

    let original_artifacts = collect_module_artifacts(cache.path());
    assert!(
        !original_artifacts.is_empty(),
        "initial compile must create cache artifacts to corrupt"
    );

    type ArtifactMutator = fn(&[u8]) -> Vec<u8>;
    let corruptions: [(&str, ArtifactMutator); 3] = [
        ("truncated-prefix", |orig| {
            orig[..orig.len().min(16)].to_vec()
        }),
        ("truncated-empty", |_| Vec::new()),
        ("corrupt-garbage", |_| {
            b"CORRUPT-GARY-AOT-CACHE-ARTIFACT-BYTES".to_vec()
        }),
    ];

    for (label, mutate) in corruptions {
        let mut written_corrupt = BTreeMap::new();
        for (path, orig) in &original_artifacts {
            let bad = mutate(orig);
            fs::write(path, &bad).expect("corrupt cached artifact on disk");
            written_corrupt.insert(path.clone(), bad);
        }

        let recovery_engine =
            WasmEngine::with_cache_dir(Some(cache.path())).expect("reopen cached engine");
        let mut recovered_slot = WasmPluginSlot::load_bytes(
            &recovery_engine,
            &bytes,
            format!("test.probe.recover.{label}"),
            Arc::clone(&platform),
            BTreeSet::new(),
            probe_subscribed_topics(),
        )
        .unwrap_or_else(|err| panic!("recovery must succeed after {label}: {err}"));
        let recovered_trees = render_probe_trees(&mut recovered_slot);
        drop(recovered_slot);
        drop(recovery_engine);

        assert_eq!(
            recovered_trees, uncached_trees,
            "recovered slot after {label} must render bit-identical trees"
        );

        let healed_artifacts = collect_module_artifacts(cache.path());
        assert_eq!(
            healed_artifacts.len(),
            original_artifacts.len(),
            "healed cache after {label} must keep module artifact set"
        );
        for (path, bad) in &written_corrupt {
            let current = healed_artifacts
                .get(path)
                .unwrap_or_else(|| panic!("artifact {} must exist after {label}", path.display()));
            assert!(
                !current.is_empty() && current != bad,
                "artifact {} must be recompiled and healed after {label}",
                path.display()
            );
        }
    }

    let warm_after_heal =
        WasmEngine::with_cache_dir(Some(cache.path())).expect("reopen healed cache");
    let mut warm_slot = WasmPluginSlot::load_bytes(
        &warm_after_heal,
        &bytes,
        "test.probe.healed.warm",
        platform,
        BTreeSet::new(),
        probe_subscribed_topics(),
    )
    .expect("warm load succeeds from healed cache");
    assert_eq!(render_probe_trees(&mut warm_slot), uncached_trees);
}

#[test]
fn corrupt_wasm_returns_compile_error_and_does_not_poison_cache() {
    let valid_bytes = probe_wasm_bytes();
    let uncached_trees = uncached_reference_trees(&valid_bytes);
    let truncated_valid = &valid_bytes[..valid_bytes.len() / 2];

    let cache = TempDir::new("corrupt-input");
    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
    let engine = WasmEngine::with_cache_dir(Some(cache.path())).expect("create cached engine");

    for bad in [
        b"".as_slice(),
        b"not a wasm component".as_slice(),
        b"\0asm\x01\x00\x00\x00".as_slice(),
        truncated_valid,
    ] {
        let res = WasmPluginSlot::load_bytes(
            &engine,
            bad,
            "test.corrupt",
            Arc::clone(&platform),
            BTreeSet::new(),
            BTreeSet::new(),
        );
        assert!(
            matches!(res, Err(WasmError::Compile(_))),
            "expected Compile error for corrupt wasm ({} bytes)",
            bad.len()
        );
    }

    assert!(
        collect_module_artifacts(cache.path()).is_empty(),
        "failed compilations must not leave module artifacts in cache"
    );

    let mut slot = WasmPluginSlot::load_bytes(
        &engine,
        &valid_bytes,
        "test.probe.same",
        Arc::clone(&platform),
        BTreeSet::new(),
        probe_subscribed_topics(),
    )
    .expect("valid compile succeeds on same engine after corrupt inputs");
    assert_eq!(render_probe_trees(&mut slot), uncached_trees);

    let fresh_engine =
        WasmEngine::with_cache_dir(Some(cache.path())).expect("reopen cached engine");
    let mut fresh_slot = WasmPluginSlot::load_bytes(
        &fresh_engine,
        &valid_bytes,
        "test.probe.fresh",
        platform,
        BTreeSet::new(),
        probe_subscribed_topics(),
    )
    .expect("valid compile succeeds on fresh engine sharing cache dir");
    assert_eq!(render_probe_trees(&mut fresh_slot), uncached_trees);
}

#[test]
fn concurrent_compilation_valid_and_corrupt_bytes_no_contamination() {
    const THREADS: usize = 4;
    const ROUNDS: usize = 4;

    let valid_bytes = Arc::new(probe_wasm_bytes());
    let expected_trees = Arc::new(uncached_reference_trees(&valid_bytes));
    let cache = TempDir::new("concurrent");
    let cache_dir = Arc::new(cache.path().to_path_buf());
    let open_barrier = Arc::new(Barrier::new(THREADS));
    let compile_barrier = Arc::new(Barrier::new(THREADS));

    let handles: Vec<_> = (0..THREADS)
        .map(|tid| {
            let valid_bytes = Arc::clone(&valid_bytes);
            let expected_trees = Arc::clone(&expected_trees);
            let cache_dir = Arc::clone(&cache_dir);
            let open_barrier = Arc::clone(&open_barrier);
            let compile_barrier = Arc::clone(&compile_barrier);

            thread::spawn(move || {
                open_barrier.wait();
                let engine = WasmEngine::with_cache_dir(Some(cache_dir.as_path()))
                    .expect("concurrent with_cache_dir succeeds");
                let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
                let truncated = &valid_bytes[..valid_bytes.len() / 2];
                let bad_inputs: [&[u8]; 4] = [
                    b"",
                    b"corrupt component bytes",
                    b"\0asm\x01\x00\x00\x00",
                    truncated,
                ];

                compile_barrier.wait();

                for round in 0..ROUNDS {
                    let bad = bad_inputs[(tid + round) % bad_inputs.len()];
                    if (tid + round).is_multiple_of(2) {
                        let err = WasmPluginSlot::load_bytes(
                            &engine,
                            bad,
                            format!("test.concurrent.bad.{tid}.{round}"),
                            Arc::clone(&platform),
                            BTreeSet::new(),
                            BTreeSet::new(),
                        );
                        assert!(
                            matches!(err, Err(WasmError::Compile(_))),
                            "thread {tid} round {round}: corrupt input must fail compilation"
                        );
                    }

                    let mut slot = WasmPluginSlot::load_bytes(
                        &engine,
                        &valid_bytes,
                        format!("test.concurrent.valid.{tid}.{round}"),
                        Arc::clone(&platform),
                        BTreeSet::new(),
                        probe_subscribed_topics(),
                    )
                    .unwrap_or_else(|err| {
                        panic!("thread {tid} round {round}: valid compile failed: {err}")
                    });
                    slot.check_invariants()
                        .expect("concurrent loaded slot invariants hold");
                    let rendered = render_probe_trees(&mut slot);
                    assert_eq!(
                        rendered, *expected_trees,
                        "thread {tid} round {round}: rendered trees must match uncached reference"
                    );

                    if !(tid + round).is_multiple_of(2) {
                        let err = WasmPluginSlot::load_bytes(
                            &engine,
                            bad,
                            format!("test.concurrent.bad-after.{tid}.{round}"),
                            Arc::clone(&platform),
                            BTreeSet::new(),
                            BTreeSet::new(),
                        );
                        assert!(
                            matches!(err, Err(WasmError::Compile(_))),
                            "thread {tid} round {round}: corrupt input must still fail after valid compile"
                        );
                    }
                }
            })
        })
        .collect();

    for handle in handles {
        handle.join().expect("worker thread must not panic");
    }

    let artifacts = collect_module_artifacts(cache.path());
    assert!(
        !artifacts.is_empty() && artifacts.values().all(|buf| !buf.is_empty()),
        "shared cache dir must hold valid non-empty artifacts after concurrent compilation"
    );

    let post_engine =
        WasmEngine::with_cache_dir(Some(cache.path())).expect("open cache after concurrent test");
    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
    let mut post_slot = WasmPluginSlot::load_bytes(
        &post_engine,
        &valid_bytes,
        "test.concurrent.post",
        platform,
        BTreeSet::new(),
        probe_subscribed_topics(),
    )
    .expect("post-concurrency load succeeds");
    assert_eq!(render_probe_trees(&mut post_slot), *expected_trees);
}
