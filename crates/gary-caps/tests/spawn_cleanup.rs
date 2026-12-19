#![forbid(unsafe_code)]
#![expect(
    clippy::disallowed_methods,
    reason = "integration test measures prompt polling and polls grandchild termination"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gary_caps::CapabilityRegistry;
use gary_config::{Palette, Theme};
use gary_script::{HostBinder, PluginVm, PluginVmConfig, precompile_sources};
use gary_types::platform::fake::FakePlatform;
use gary_types::{CapabilityName, Platform, PluginId, PluginKind, SlotKey};

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

fn process_alive(pid: i32) -> bool {
    Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[expect(
    clippy::expect_used,
    reason = "test helper panics on fixture setup failure"
)]
fn start_spawn_vm(tag: &str, code: &str) -> (PluginVm, PathBuf, Arc<AtomicU64>) {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let sandbox = std::env::temp_dir().join(format!("gary-caps-{tag}-{}-{id}", std::process::id()));
    fs::create_dir_all(&sandbox).expect("create sandbox");

    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
    let reg = Arc::new(CapabilityRegistry::new(platform, &sandbox));
    let wake_count = Arc::new(AtomicU64::new(0));
    let wake_counter = Arc::clone(&wake_count);
    reg.set_on_command(Arc::new(move || {
        wake_counter.fetch_add(1, Ordering::Relaxed);
    }));

    let slot = SlotKey::new(
        PluginId::parse(&format!("user.{tag}")).expect("id"),
        PluginKind::Service,
    );
    let allowed: BTreeSet<CapabilityName> = [CapabilityName::Exec].into_iter().collect();
    let bridge = HostBinder::new_bridge(&Theme::from_palette(&Palette::default()), BTreeMap::new());
    let binder = HostBinder {
        slot: slot.clone(),
        allowed_uses: allowed,
        subscribed_topics: BTreeSet::new(),
        bridge,
        capabilities: Some(reg),
    };
    let entry = format!("{tag}.ts");
    let sources = precompile_sources(&entry, &[(&entry, code)]).expect("precompile sources");
    let vm = PluginVm::start(slot, sources, binder, None, PluginVmConfig::default());
    assert!(vm.error().is_none(), "boot error: {:?}", vm.error());
    (vm, sandbox, wake_count)
}

#[test]
fn spawn_poll_returns_promptly_with_grandchild_and_drop_kills_process_group() {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let pid_dir = std::env::temp_dir().join(format!(
        "gary-caps-spawn-grandchild-pid-{}-{id}",
        std::process::id()
    ));
    fs::create_dir_all(&pid_dir).expect("create pid dir");
    let pidfile = pid_dir.join("grandchild.pid");
    let script = format!("sleep 30 & echo $! > '{}'; echo ready", pidfile.display());
    let script_js = serde_json::to_string(&script).expect("encode script");
    let code = format!(
        r#"
import * as execMod from "@gary/exec";

export function run() {{
  const proc = execMod.spawn(["/bin/sh", "-c", {script_js}]);
  const waited = proc.wait(5000);
  const polled = proc.poll();
  return {{ waitedExited: waited.exited, polledExited: polled.exited, status: polled.status }};
}}
"#
    );

    let (vm, sandbox, _) = start_spawn_vm("spawner", &code);

    let started = Instant::now();
    let out = vm.call_json("run", &[]).expect("run");
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(2500),
        "spawn poll/wait took {:?} with a grandchild holding stdout open",
        elapsed
    );
    assert_eq!(out["waitedExited"], true);
    assert_eq!(out["polledExited"], true);
    assert_eq!(out["status"], 0);

    let pid_text = fs::read_to_string(&pidfile).expect("read grandchild pid");
    let pid: i32 = pid_text.trim().parse().expect("parse pid");
    assert!(
        process_alive(pid),
        "grandchild {pid} should be alive before drop"
    );

    drop(vm);

    let mut dead = false;
    for _ in 0..100 {
        if !process_alive(pid) {
            dead = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if !dead {
        drop(
            Command::new("/bin/kill")
                .args(["-9", &pid.to_string()])
                .status(),
        );
    }
    assert!(dead, "grandchild {pid} survived VM drop");

    drop(fs::remove_dir_all(&sandbox));
    drop(fs::remove_dir_all(&pid_dir));
}

#[test]
fn spawn_next_pushes_lines_exit_and_invokes_wake_callback() {
    let code = r#"
import * as execMod from "@gary/exec";

const received: string[] = [];
let done = false;
let exitStatus: number | null = null;
let dupRejected = false;

const proc = execMod.spawn([
  "/bin/sh",
  "-c",
  "echo first; sleep 0.05; echo second; sleep 0.05; exit 0",
]);

(async () => {
  while (true) {
    const batch = await proc.next();
    for (const line of batch.stdout) {
      received.push(line);
    }
    if (batch.exited) {
      exitStatus = batch.status;
      done = true;
      break;
    }
  }
})();

const dupProc = execMod.spawn(["/bin/sh", "-c", "sleep 2"]);
const firstPending = dupProc.next();
dupProc.next().catch(() => {
  dupRejected = true;
  dupProc.kill();
});
void firstPending;

export function snapshot() {
  return { received, done, exitStatus, dupRejected };
}
"#;

    let (vm, sandbox, wake_count) = start_spawn_vm("next-stream", code);

    let mut tx = gary_script::Tx::default();
    let start = Instant::now();
    let mut final_snap = serde_json::Value::Null;
    while start.elapsed() < Duration::from_secs(3) {
        vm.poll(start.elapsed().as_secs_f64(), &mut tx);
        let snap = vm.call_json("snapshot", &[]).expect("snapshot");
        if snap["done"] == true {
            final_snap = snap;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    assert_eq!(
        final_snap["done"], true,
        "stream did not finish: {final_snap}"
    );
    assert_eq!(
        final_snap["dupRejected"], true,
        "concurrent next() must reject"
    );
    assert_eq!(final_snap["exitStatus"], 0);
    assert_eq!(
        final_snap["received"],
        serde_json::json!(["first", "second"]),
        "received lines mismatch"
    );
    assert!(
        wake_count.load(Ordering::Relaxed) >= 2,
        "expected wake callback to fire on push events, got {}",
        wake_count.load(Ordering::Relaxed)
    );

    drop(vm);
    drop(fs::remove_dir_all(&sandbox));
}

#[test]
fn spawn_next_resolves_on_kill_and_after_exit() {
    let code = r#"
import * as execMod from "@gary/exec";

let killExited = false;
let postExitImmediate = false;

const sleeper = execMod.spawn(["/bin/sh", "-c", "sleep 30"]);
sleeper.next().then((batch: any) => {
  killExited = batch.exited === true;
});

const fast = execMod.spawn(["/bin/sh", "-c", "exit 0"]);
fast.wait(2000);
fast.next().then((batch: any) => {
  postExitImmediate = batch.exited === true && batch.status === 0;
});

export function triggerKill() {
  sleeper.kill();
}

export function snapshot() {
  return { killExited, postExitImmediate };
}
"#;

    let (vm, sandbox, wake_count) = start_spawn_vm("next-edge", code);
    vm.call_json("triggerKill", &[]).expect("triggerKill");

    let mut tx = gary_script::Tx::default();
    let start = Instant::now();
    let mut snap = serde_json::Value::Null;
    while start.elapsed() < Duration::from_secs(2) {
        vm.poll(start.elapsed().as_secs_f64(), &mut tx);
        snap = vm.call_json("snapshot", &[]).expect("snapshot");
        if snap["killExited"] == true && snap["postExitImmediate"] == true {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    assert_eq!(
        snap["killExited"], true,
        "kill() must resolve pending next(): {snap}"
    );
    assert_eq!(
        snap["postExitImmediate"], true,
        "next() after exit must resolve immediately: {snap}"
    );
    assert!(
        wake_count.load(Ordering::Relaxed) >= 1,
        "wake callback must fire"
    );

    drop(vm);
    drop(fs::remove_dir_all(&sandbox));
}

#[test]
fn spawn_augments_default_path_and_respects_explicit_path_override() {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let bin_dir =
        std::env::temp_dir().join(format!("gary-caps-spawn-path-{}-{id}", std::process::id()));
    fs::create_dir_all(&bin_dir).expect("create bin dir");
    let tool = bin_dir.join("gary-path-fixture");
    fs::write(&tool, "#!/bin/sh\nprintf '%s\\n' \"$PATH\"\n").expect("write fixture tool");
    let mut perms = fs::metadata(&tool).expect("tool metadata").permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&tool, perms).expect("chmod fixture tool");

    let bin_dir_js = serde_json::to_string(&bin_dir.to_string_lossy()).expect("encode bin dir");
    let code = format!(
        r#"
import * as execMod from "@gary/exec";

export function run() {{
  const defaultProc = execMod.spawn(["/bin/sh", "-c", "printf '%s' \"$PATH\""]);
  const defaultOut = defaultProc.wait(2000);
  const overrideProc = execMod.spawn(["gary-path-fixture"], {{ env: {{ PATH: {bin_dir_js} }} }});
  const overrideOut = overrideProc.wait(2000);
  const relProc = execMod.spawn(["gary-path-fixture"], {{ cwd: {bin_dir_js}, env: {{ PATH: "." }} }});
  const relOut = relProc.wait(2000);
  let missingRejected = false;
  try {{
    execMod.spawn(["sh", "-c", "echo should-not-run"], {{ env: {{ PATH: {bin_dir_js} }} }});
  }} catch (_err) {{
    missingRejected = true;
  }}
  const execOut = execMod.exec(["/bin/sh", "-c", "printf '%s' \"$PATH\""]);
  return {{
    defaultPath: defaultOut.stdout.join(""),
    overrideStatus: overrideOut.status,
    overridePath: overrideOut.stdout.join(""),
    relStatus: relOut.status,
    relPath: relOut.stdout.join(""),
    missingRejected,
    execStatus: execOut.status,
    execPath: execOut.stdout,
  }};
}}
"#
    );

    let (vm, sandbox, _) = start_spawn_vm("path-env", &code);
    let out = vm.call_json("run", &[]).expect("run");

    let exe_dir = std::env::current_exe()
        .expect("current_exe")
        .parent()
        .expect("exe parent")
        .to_string_lossy()
        .into_owned();
    for field in ["defaultPath", "execPath"] {
        let path_val = out[field].as_str().expect("path string");
        let parts: Vec<&str> = path_val.split(':').collect();
        assert!(
            parts.contains(&"/opt/homebrew/bin"),
            "expected /opt/homebrew/bin in {field}={path_val}"
        );
        assert!(
            parts.contains(&"/usr/local/bin"),
            "expected /usr/local/bin in {field}={path_val}"
        );
        assert_eq!(
            parts.first().copied(),
            Some(exe_dir.as_str()),
            "expected exe dir first in {field}={path_val}"
        );
        let unique: BTreeSet<&str> = parts.iter().copied().collect();
        assert_eq!(
            unique.len(),
            parts.len(),
            "{field} should have no duplicates: {path_val}"
        );
    }
    assert_eq!(out["execStatus"], 0);

    assert_eq!(out["overrideStatus"], 0);
    assert_eq!(
        out["overridePath"].as_str(),
        Some(bin_dir.to_string_lossy().as_ref()),
        "explicit PATH override must be preserved verbatim"
    );
    assert_eq!(
        out["relStatus"], 0,
        "relative PATH entry '.' must resolve against opts.cwd"
    );
    assert_eq!(out["relPath"].as_str(), Some("."));
    assert_eq!(
        out["missingRejected"], true,
        "explicit PATH override must not fall back to parent PATH for missing bare command"
    );

    drop(vm);
    drop(fs::remove_dir_all(&sandbox));
    drop(fs::remove_dir_all(&bin_dir));
}
