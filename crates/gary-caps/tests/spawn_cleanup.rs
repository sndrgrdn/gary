#![forbid(unsafe_code)]
#![expect(
    clippy::disallowed_methods,
    reason = "integration test measures prompt polling and polls grandchild termination"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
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

#[test]
fn spawn_poll_returns_promptly_with_grandchild_and_drop_kills_process_group() {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let sandbox = std::env::temp_dir().join(format!(
        "gary-caps-spawn-grandchild-{}-{id}",
        std::process::id()
    ));
    fs::create_dir_all(&sandbox).expect("create sandbox");
    let pidfile = sandbox.join("grandchild.pid");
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

    let fake = Arc::new(FakePlatform::new());
    let platform: Arc<dyn Platform> = fake;
    let reg = Arc::new(CapabilityRegistry::new(platform, &sandbox));
    let slot = SlotKey::new(
        PluginId::parse("user.spawner").expect("id"),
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
    let sources =
        precompile_sources("spawn.ts", &[("spawn.ts", code.as_str())]).expect("precompile sources");
    let vm = PluginVm::start(slot, sources, binder, None, PluginVmConfig::default());
    assert!(vm.error().is_none(), "boot error: {:?}", vm.error());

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
}
