use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use gary_types::platform::fake::FakePlatform;
use gary_types::{
    AwakeMode, CapabilityName, ClockSnapshot, DisplayId, DisplayInfo, NotchRange, Platform, Rect,
    Topic, TopicCapability,
};
use gary_wasm::wit::ui;
use gary_wasm::{WasmEngine, WasmError, WasmPluginSlot};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

const PROBE_SURFACES: [&str; 3] = ["bar", "main", "osd"];

static NEXT_CACHE_DIR: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheProfile {
    Empty,
    Full,
}

impl CacheProfile {
    const fn holder_id(self) -> &'static str {
        match self {
            Self::Empty => "tear.aot.empty",
            Self::Full => "tear.aot.full",
        }
    }

    fn allowed_uses(self) -> BTreeSet<CapabilityName> {
        match self {
            Self::Empty => BTreeSet::new(),
            Self::Full => [
                CapabilityName::Audio,
                CapabilityName::Brightness,
                CapabilityName::Bluetooth,
                CapabilityName::NowPlaying,
                CapabilityName::WiFi,
                CapabilityName::Power,
            ]
            .into_iter()
            .collect(),
        }
    }

    fn subscribed_topics() -> BTreeSet<Topic> {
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
        .filter_map(|cap| TopicCapability::new(cap).ok().map(Topic::Capability))
        .collect()
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorruptWasmKind {
    Empty,
    Garbage,
    CoreModuleHeader,
    TruncatedHalf,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheDiskOp {
    CorruptGarbage,
    TruncatePrefix,
    TruncateEmpty,
    DeleteFirst,
    DeleteAll,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum AotCacheAction {
    LoadValid { profile: CacheProfile },
    LoadCorrupt { kind: CorruptWasmKind },
    MutateCache { disk_op: CacheDiskOp },
    ReopenEngine,
    RenderAndVerify { profile: CacheProfile },
    ProbeCapabilityIsolation { profile: CacheProfile },
}

struct UncachedReference {
    probe_bytes: Vec<u8>,
    trees_by_profile: BTreeMap<CacheProfile, BTreeMap<String, String>>,
}

static UNCACHED_REF: OnceLock<Result<UncachedReference, String>> = OnceLock::new();

fn probe_wasm_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/wasm-probe/probe.wasm")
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

fn make_fake_platform() -> Result<Arc<FakePlatform>, Failure> {
    let fake = Arc::new(FakePlatform::new());
    let display_id =
        DisplayId::parse("builtin-display").map_err(|e| Failure::assert("disp", e.to_string()))?;
    let notch =
        NotchRange::new(656.0, 856.0).ok_or_else(|| Failure::assert("notch", "bad notch"))?;
    fake.set_displays(vec![DisplayInfo {
        id: display_id,
        index: 0,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 38.0,
        notch: Some(notch),
        refresh_rate: 120,
    }]);
    Ok(fake)
}

fn render_all_surfaces(slot: &mut WasmPluginSlot) -> Result<BTreeMap<String, String>, Failure> {
    slot.check_invariants()
        .map_err(|v| Failure::assert("slot-invariants-pre-render", v.to_string()))?;
    let mut rendered = BTreeMap::new();
    for surface in PROBE_SURFACES {
        let tree = slot
            .render(surface)
            .map_err(|e| Failure::assert("render-surface", format!("{surface}: {e}")))?
            .ok_or_else(|| Failure::assert("missing-tree", format!("{surface} returned None")))?;
        tree.check_invariants()
            .map_err(|v| Failure::assert("tree-invariants", format!("{surface}: {v}")))?;
        if tree.nodes.is_empty() {
            return Err(Failure::assert(
                "empty-tree",
                format!("{surface} rendered zero nodes"),
            ));
        }
        rendered.insert(surface.to_owned(), format!("{tree:?}"));
    }
    if slot
        .render("unknown-surface")
        .map_err(|e| Failure::assert("render-unknown", e.to_string()))?
        .is_some()
    {
        return Err(Failure::assert(
            "unknown-surface-non-none",
            "probe plugin rendered a tree for unknown-surface",
        ));
    }
    slot.check_invariants()
        .map_err(|v| Failure::assert("slot-invariants-post-render", v.to_string()))?;
    Ok(rendered)
}

fn build_uncached_reference() -> Result<UncachedReference, String> {
    let path = probe_wasm_path();
    let probe_bytes = fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let engine = WasmEngine::new().map_err(|e| format!("uncached engine: {e}"))?;
    let mut trees_by_profile = BTreeMap::new();
    for profile in [CacheProfile::Empty, CacheProfile::Full] {
        let fake = make_fake_platform().map_err(|e| format!("{e:?}"))?;
        let platform: Arc<dyn Platform> = fake;
        let mut slot = WasmPluginSlot::load_bytes(
            &engine,
            &probe_bytes,
            profile.holder_id(),
            platform,
            profile.allowed_uses(),
            CacheProfile::subscribed_topics(),
        )
        .map_err(|e| format!("uncached load {profile:?}: {e}"))?;
        slot.seed_platform_topics(Some(&fixed_clock()))
            .map_err(|e| format!("uncached seed {profile:?}: {e}"))?;
        let trees = render_all_surfaces(&mut slot).map_err(|e| format!("{e:?}"))?;
        trees_by_profile.insert(profile, trees);
    }
    Ok(UncachedReference {
        probe_bytes,
        trees_by_profile,
    })
}

fn uncached_reference() -> Result<&'static UncachedReference, Failure> {
    let res = UNCACHED_REF.get_or_init(build_uncached_reference);
    res.as_ref()
        .map_err(|msg| Failure::assert("uncached-reference", msg.clone()))
}

fn collect_module_artifacts(cache_dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.is_file()
                && path.extension().is_none()
                && let Ok(bytes) = fs::read(&path)
            {
                out.insert(path, bytes);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(&cache_dir.join("modules"), &mut out);
    out
}

struct LiveSlot {
    slot: WasmPluginSlot,
    fake: Arc<FakePlatform>,
    pristine: bool,
}

struct TempCacheDir {
    path: PathBuf,
}

impl TempCacheDir {
    fn new() -> Self {
        let id = NEXT_CACHE_DIR.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("gary-tear-aot-cache-{}-{id}", std::process::id()));
        drop(fs::remove_dir_all(&path));
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempCacheDir {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.path));
    }
}

pub struct AotCacheApp {
    slots: BTreeMap<CacheProfile, LiveSlot>,
    engine: WasmEngine,
    cache_dir: TempCacheDir,
    has_ever_compiled_valid: bool,
    cache_dirty: bool,
    last_clean_artifacts: BTreeMap<PathBuf, Vec<u8>>,
    steps: u64,
}

impl AotCacheApp {
    fn open() -> Result<Self, Failure> {
        let _ = uncached_reference()?;
        let cache_dir = TempCacheDir::new();
        let engine = WasmEngine::with_cache_dir(Some(cache_dir.path()))
            .map_err(|e| Failure::assert("open-cache-engine", e.to_string()))?;
        Ok(Self {
            slots: BTreeMap::new(),
            engine,
            cache_dir,
            has_ever_compiled_valid: false,
            cache_dirty: false,
            last_clean_artifacts: BTreeMap::new(),
            steps: 0,
        })
    }

    fn load_valid_slot(&mut self, profile: CacheProfile) -> Result<Value, Failure> {
        let reference = uncached_reference()?;
        let fake = make_fake_platform()?;
        let platform: Arc<dyn Platform> = Arc::clone(&fake) as Arc<dyn Platform>;
        let mut slot = WasmPluginSlot::load_bytes(
            &self.engine,
            &reference.probe_bytes,
            profile.holder_id(),
            platform,
            profile.allowed_uses(),
            CacheProfile::subscribed_topics(),
        )
        .map_err(|e| Failure::assert("load-valid-cached", format!("{profile:?}: {e}")))?;
        slot.seed_platform_topics(Some(&fixed_clock()))
            .map_err(|e| Failure::assert("seed-valid-cached", format!("{profile:?}: {e}")))?;
        let rendered = render_all_surfaces(&mut slot)?;
        let expected = reference
            .trees_by_profile
            .get(&profile)
            .ok_or_else(|| Failure::assert("missing-ref-profile", format!("{profile:?}")))?;
        if &rendered != expected {
            return Err(Failure::assert(
                "cached-trees-diverged-from-uncached",
                format!("{profile:?}: rendered trees differed from uncached reference"),
            ));
        }

        let artifacts = collect_module_artifacts(self.cache_dir.path());
        if artifacts.is_empty() || artifacts.values().any(Vec::is_empty) {
            return Err(Failure::assert(
                "missing-cache-artifacts",
                format!(
                    "valid compile did not populate non-empty module artifacts under {}",
                    self.cache_dir.path().display()
                ),
            ));
        }
        if self.has_ever_compiled_valid
            && !self.cache_dirty
            && artifacts != self.last_clean_artifacts
        {
            return Err(Failure::assert(
                "warm-cache-rewrote-artifacts",
                "warm load mutated or added cached module artifacts unexpectedly",
            ));
        }
        self.has_ever_compiled_valid = true;
        self.cache_dirty = false;
        self.last_clean_artifacts = artifacts;
        self.slots.insert(
            profile,
            LiveSlot {
                slot,
                fake,
                pristine: true,
            },
        );
        Ok(json!({
            "op": "load_valid",
            "profile": profile,
            "artifacts": self.last_clean_artifacts.len(),
        }))
    }

    fn load_corrupt_wasm(&mut self, kind: CorruptWasmKind) -> Result<Value, Failure> {
        let reference = uncached_reference()?;
        let before = collect_module_artifacts(self.cache_dir.path());
        let bad_bytes: &[u8] = match kind {
            CorruptWasmKind::Empty => b"",
            CorruptWasmKind::Garbage => b"corrupt-gary-wasm-component-payload",
            CorruptWasmKind::CoreModuleHeader => b"\0asm\x01\x00\x00\x00",
            CorruptWasmKind::TruncatedHalf => {
                let half = reference.probe_bytes.len() / 2;
                reference.probe_bytes.get(..half).unwrap_or(b"")
            }
        };
        let fake = make_fake_platform()?;
        let platform: Arc<dyn Platform> = fake;
        let res = WasmPluginSlot::load_bytes(
            &self.engine,
            bad_bytes,
            "tear.aot.corrupt",
            platform,
            BTreeSet::new(),
            BTreeSet::new(),
        );
        match res {
            Err(WasmError::Compile(_)) => {}
            Ok(_) => {
                return Err(Failure::assert(
                    "corrupt-wasm-compiled",
                    format!("corrupt input {kind:?} unexpectedly compiled"),
                ));
            }
            Err(other) => {
                return Err(Failure::assert(
                    "corrupt-wasm-wrong-error",
                    format!("corrupt input {kind:?} expected Compile error, got {other}"),
                ));
            }
        }
        let after = collect_module_artifacts(self.cache_dir.path());
        if after != before {
            return Err(Failure::assert(
                "corrupt-wasm-poisoned-cache",
                format!(
                    "failed compilation {kind:?} altered on-disk cache artifacts (before={}, after={})",
                    before.len(),
                    after.len()
                ),
            ));
        }
        Ok(json!({ "op": "load_corrupt", "kind": kind }))
    }

    fn mutate_disk_cache(&mut self, disk_op: CacheDiskOp) -> Result<Value, Failure> {
        let artifacts = collect_module_artifacts(self.cache_dir.path());
        if artifacts.is_empty() {
            return Ok(json!({ "op": "mutate_cache", "disk_op": disk_op, "touched": 0 }));
        }
        let mut touched = 0usize;
        match disk_op {
            CacheDiskOp::CorruptGarbage => {
                for path in artifacts.keys() {
                    fs::write(path, b"CORRUPT-AOT-CACHE-ARTIFACT")
                        .map_err(|e| Failure::assert("corrupt-artifact", e.to_string()))?;
                    touched += 1;
                }
            }
            CacheDiskOp::TruncatePrefix => {
                for (path, orig) in &artifacts {
                    let prefix_len = orig.len().min(16);
                    let prefix = orig.get(..prefix_len).unwrap_or(b"");
                    fs::write(path, prefix)
                        .map_err(|e| Failure::assert("truncate-prefix", e.to_string()))?;
                    touched += 1;
                }
            }
            CacheDiskOp::TruncateEmpty => {
                for path in artifacts.keys() {
                    fs::write(path, b"")
                        .map_err(|e| Failure::assert("truncate-empty", e.to_string()))?;
                    touched += 1;
                }
            }
            CacheDiskOp::DeleteFirst => {
                if let Some(path) = artifacts.keys().next() {
                    match fs::remove_file(path) {
                        Ok(()) => touched = 1,
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                        Err(err) => {
                            return Err(Failure::assert("delete-artifact", err.to_string()));
                        }
                    }
                }
            }
            CacheDiskOp::DeleteAll => {
                for path in artifacts.keys() {
                    match fs::remove_file(path) {
                        Ok(()) => touched += 1,
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                        Err(err) => {
                            return Err(Failure::assert("delete-all-artifacts", err.to_string()));
                        }
                    }
                }
            }
        }
        if touched > 0 {
            self.cache_dirty = true;
        }
        Ok(json!({ "op": "mutate_cache", "disk_op": disk_op, "touched": touched }))
    }

    fn reopen_engine(&mut self) -> Result<Value, Failure> {
        self.engine = WasmEngine::with_cache_dir(Some(self.cache_dir.path()))
            .map_err(|e| Failure::assert("reopen-engine", e.to_string()))?;
        Ok(json!({ "op": "reopen_engine" }))
    }

    fn render_and_verify(&mut self, profile: CacheProfile) -> Result<Value, Failure> {
        let reference = uncached_reference()?;
        if !self.slots.contains_key(&profile) {
            return self.load_valid_slot(profile);
        }
        let Some(live) = self.slots.get_mut(&profile) else {
            return Err(Failure::assert("missing-slot", format!("{profile:?}")));
        };
        let rendered = render_all_surfaces(&mut live.slot)?;
        if live.pristine {
            let expected = reference
                .trees_by_profile
                .get(&profile)
                .ok_or_else(|| Failure::assert("missing-ref", format!("{profile:?}")))?;
            if &rendered != expected {
                return Err(Failure::assert(
                    "pristine-render-diverged",
                    format!("{profile:?}: pristine cached slot diverged from uncached reference"),
                ));
            }
        }
        Ok(json!({
            "op": "render_and_verify",
            "profile": profile,
            "pristine": live.pristine,
        }))
    }

    fn probe_capability_isolation(&mut self, profile: CacheProfile) -> Result<Value, Failure> {
        if !self.slots.contains_key(&profile) {
            self.load_valid_slot(profile)?;
        }
        let Some(live) = self.slots.get_mut(&profile) else {
            return Err(Failure::assert("missing-slot", format!("{profile:?}")));
        };
        let main_tree = live
            .slot
            .render("main")
            .map_err(|e| Failure::assert("render-main", e.to_string()))?
            .ok_or_else(|| Failure::assert("main-none", "main returned None"))?;
        let select_id = main_tree.nodes.iter().find_map(|node| match node {
            ui::Node::Segmented(seg) => seg.on_select,
            _ => None,
        });
        let Some(action_id) = select_id else {
            return Err(Failure::assert(
                "missing-segmented-action",
                "probe main surface missing Segmented on_select",
            ));
        };
        drop(live.fake.take_mutations());
        live.slot
            .on_ui_event(ui::UiEvent::Select(ui::SelectEvent {
                action: action_id,
                index: 2,
            }))
            .map_err(|e| Failure::assert("select-awake", e.to_string()))?;
        live.pristine = false;
        let _cmds = live.slot.drain_commands();
        let mode = live.fake.stay_awake_mode();
        match profile {
            CacheProfile::Empty => {
                if mode != AwakeMode::Off {
                    return Err(Failure::assert(
                        "cached-empty-profile-mutated-awake",
                        format!("Empty-capability cached slot changed stay_awake to {mode:?}"),
                    ));
                }
                let mutations = live.fake.take_mutations();
                if !mutations.is_empty() {
                    return Err(Failure::assert(
                        "cached-empty-profile-mutated-platform",
                        format!("Empty-capability cached slot executed mutations: {mutations:?}"),
                    ));
                }
            }
            CacheProfile::Full => {
                if mode != AwakeMode::Display {
                    return Err(Failure::mismatch(
                        "cached-full-profile-awake",
                        format!("{:?}", AwakeMode::Display),
                        format!("{mode:?}"),
                    ));
                }
                drop(live.fake.take_mutations());
            }
        }
        live.slot
            .check_invariants()
            .map_err(|v| Failure::assert("slot-invariants-after-cap-probe", v.to_string()))?;
        Ok(json!({
            "op": "probe_cap_isolation",
            "profile": profile,
            "awake": format!("{mode:?}"),
        }))
    }

    fn apply(&mut self, action: AotCacheAction) -> Result<Value, Failure> {
        self.steps = self.steps.saturating_add(1);
        match action {
            AotCacheAction::LoadValid { profile } => self.load_valid_slot(profile),
            AotCacheAction::LoadCorrupt { kind } => self.load_corrupt_wasm(kind),
            AotCacheAction::MutateCache { disk_op } => self.mutate_disk_cache(disk_op),
            AotCacheAction::ReopenEngine => self.reopen_engine(),
            AotCacheAction::RenderAndVerify { profile } => self.render_and_verify(profile),
            AotCacheAction::ProbeCapabilityIsolation { profile } => {
                self.probe_capability_isolation(profile)
            }
        }
    }

    fn check_all(&self) -> Result<(), Failure> {
        if !self.cache_dir.path().is_dir() {
            return Err(Failure::assert(
                "cache-dir-vanished",
                format!(
                    "cache dir {} no longer exists",
                    self.cache_dir.path().display()
                ),
            ));
        }
        for (profile, live) in &self.slots {
            live.slot
                .check_invariants()
                .map_err(|v| Failure::assert("slot-invariants", format!("{profile:?}: {v}")))?;
            live.fake
                .check_invariants()
                .map_err(|v| Failure::assert("fake-invariants", format!("{profile:?}: {v}")))?;
        }
        Ok(())
    }
}

struct AotCacheHost;

impl Host for AotCacheHost {
    type App = AotCacheApp;
    type Action = AotCacheAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<AotCacheApp, Failure> {
        AotCacheApp::open()
    }

    fn act(
        &self,
        app: &mut AotCacheApp,
        action: AotCacheAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &AotCacheApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "steps": app.steps,
            "loaded_profiles": app.slots.len(),
            "cache_dirty": app.cache_dirty,
            "artifacts": app.last_clean_artifacts.len(),
        }))
    }
}

pub struct WasmAotCacheTest;

impl Test for WasmAotCacheTest {
    type State = ();
    type Action = AotCacheAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "wasm-aot-cache".to_owned(),
            description: Some(
                "Hermetic WasmEngine AOT disk cache model: Empty/Full capability profiles, corrupt .wasm rejection without cache poisoning, on-disk artifact corruption/truncation/deletion healing, engine reopen, and bit-identical tree checks against uncached engine"
                    .to_owned(),
            ),
            max_steps: Some(16),
            bug: None,
            services: None,
            hosts: vec!["aot".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("aot", AotCacheHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<AotCacheAction>> {
        vec![
            Choice::exact(AotCacheAction::LoadValid {
                profile: CacheProfile::Empty,
            })
            .weight(3),
            Choice::exact(AotCacheAction::LoadValid {
                profile: CacheProfile::Full,
            })
            .weight(3),
            Choice::exact(AotCacheAction::LoadCorrupt {
                kind: CorruptWasmKind::Empty,
            })
            .weight(2),
            Choice::exact(AotCacheAction::LoadCorrupt {
                kind: CorruptWasmKind::Garbage,
            })
            .weight(2),
            Choice::exact(AotCacheAction::LoadCorrupt {
                kind: CorruptWasmKind::CoreModuleHeader,
            })
            .weight(2),
            Choice::exact(AotCacheAction::LoadCorrupt {
                kind: CorruptWasmKind::TruncatedHalf,
            })
            .weight(2),
            Choice::exact(AotCacheAction::MutateCache {
                disk_op: CacheDiskOp::CorruptGarbage,
            })
            .weight(2),
            Choice::exact(AotCacheAction::MutateCache {
                disk_op: CacheDiskOp::TruncatePrefix,
            })
            .weight(2),
            Choice::exact(AotCacheAction::MutateCache {
                disk_op: CacheDiskOp::TruncateEmpty,
            })
            .weight(2),
            Choice::exact(AotCacheAction::MutateCache {
                disk_op: CacheDiskOp::DeleteFirst,
            })
            .weight(2),
            Choice::exact(AotCacheAction::MutateCache {
                disk_op: CacheDiskOp::DeleteAll,
            })
            .weight(1),
            Choice::exact(AotCacheAction::ReopenEngine).weight(3),
            Choice::exact(AotCacheAction::RenderAndVerify {
                profile: CacheProfile::Empty,
            })
            .weight(2),
            Choice::exact(AotCacheAction::RenderAndVerify {
                profile: CacheProfile::Full,
            })
            .weight(2),
            Choice::exact(AotCacheAction::ProbeCapabilityIsolation {
                profile: CacheProfile::Empty,
            })
            .weight(2),
            Choice::exact(AotCacheAction::ProbeCapabilityIsolation {
                profile: CacheProfile::Full,
            })
            .weight(2),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: AotCacheAction) -> Result<(), Failure> {
        w.send("aot", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        w.app::<AotCacheApp>("aot").check_all()
    }
}
