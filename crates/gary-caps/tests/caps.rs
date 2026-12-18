#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_caps::{CapCommand, CapabilityRegistry, ToastLevel};
use gary_config::{Palette, Theme};
use gary_script::{HostBinder, PluginVm, PluginVmConfig, precompile_sources};
use gary_types::platform::fake::{FakeMutation, FakePlatform};
use gary_types::{
    CapabilityName, DockEdge, Permission, PermissionState, Platform, PluginId, PluginKind, SlotKey,
};

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

#[test]
fn catalog_lists_all_32_capabilities_and_routes_through_platform_mapper() {
    let cat = CapabilityRegistry::catalog();
    assert_eq!(cat.len(), 32);

    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let sandbox = std::env::temp_dir().join(format!("gary-caps-test-{}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&sandbox).is_ok());

    let fake = Arc::new(FakePlatform::new());
    let platform: Arc<dyn Platform> = fake.clone();
    let reg = Arc::new(CapabilityRegistry::new(platform, &sandbox));
    let slot = SlotKey::new(
        PluginId::parse("user.captest").expect("id"),
        PluginKind::Service,
    );
    let mut allowed = BTreeSet::new();
    for cap in [
        CapabilityName::MenuBar,
        CapabilityName::Dock,
        CapabilityName::Toast,
        CapabilityName::Clipboard,
        CapabilityName::Brightness,
        CapabilityName::Files,
        CapabilityName::Permissions,
    ] {
        allowed.insert(cap);
    }

    let bridge = HostBinder::new_bridge(&Theme::from_palette(&Palette::default()), BTreeMap::new());
    let binder = HostBinder {
        slot: slot.clone(),
        allowed_uses: allowed,
        subscribed_topics: BTreeSet::new(),
        bridge,
        capabilities: Some(reg.clone()),
    };

    let code = r#"
const menubar = require("@gary/menubar");
const dock = require("@gary/dock");
const toast = require("@gary/toast");
const clipboard = require("@gary/clipboard");
const brightness = require("@gary/brightness");
const files = require("@gary/files");
const perms = require("@gary/permissions");

export function run() {
  menubar.hide();
  dock.reserve("bottom", 52);
  let badEdge = false;
  try { dock.reserve("top", 52); } catch (e) { badEdge = true; }
  toast.show("Saved", "Config updated", "success", 2500);
  clipboard.writeText("hello-gary");
  const clip = clipboard.readText();
  brightness.set(0.42);
  const bright = brightness.get();
  files.writeText("notes/a.txt", "safe");
  const content = files.readText("notes/a.txt");
  let blocked = false;
  try { files.readText("../escape.txt"); } catch (e) { blocked = true; }
  const before = perms.check("accessibility");
  const afterOne = perms.request("accessibility");
  const all = perms.requestAll();
  return { clip, bright, content, blocked, badEdge, before, afterOne, allCount: Object.keys(all.statuses).length };
}
"#;

    let sources = precompile_sources("svc.ts", &[("svc.ts", code)]).expect("precompile");
    let vm = PluginVm::start(
        slot.clone(),
        sources,
        binder,
        None,
        PluginVmConfig::default(),
    );
    assert!(vm.error().is_none(), "boot error: {:?}", vm.error());

    let out = vm.call_json("run", &[]).expect("run");
    assert_eq!(out["clip"], "hello-gary");
    assert_eq!(out["content"], "safe");
    assert_eq!(out["blocked"], true);
    assert_eq!(out["badEdge"], true);
    assert_eq!(out["before"], "notDetermined");
    assert_eq!(out["afterOne"], "granted");
    assert_eq!(out["allCount"], 9);

    // Every single permission is now granted on FakePlatform!
    assert!(fake.permissions().check_all().all_granted());
    assert_eq!(
        fake.permissions().check(Permission::ScreenRecording),
        PermissionState::Granted
    );

    let mutations = fake.take_mutations();
    assert!(mutations.contains(&FakeMutation::WriteClipboard("hello-gary".to_owned())));
    assert!(mutations.contains(&FakeMutation::RequestPermission(Permission::Accessibility)));

    let cmds = reg.drain_commands();
    assert!(cmds.contains(&CapCommand::ClaimMenuBarHide {
        owner: slot.clone()
    }));
    assert!(cmds.contains(&CapCommand::ClaimDockReserve {
        owner: slot.clone(),
        edge: DockEdge::Bottom,
        size: 52.0,
    }));
    assert!(cmds.contains(&CapCommand::ShowToast {
        owner: slot.clone(),
        title: "Saved".to_owned(),
        body: Some("Config updated".to_owned()),
        level: ToastLevel::Success,
        duration_ms: 2500,
    }));

    drop(fs::remove_dir_all(sandbox));
}
