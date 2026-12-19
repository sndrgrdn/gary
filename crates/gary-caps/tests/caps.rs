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
    AudioScope, AwakeMode, CapabilityName, DockEdge, MediaCommand, Permission, PermissionState,
    Platform, PluginId, PluginKind, PowerAction, SlotKey,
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
    let allowed: BTreeSet<CapabilityName> = CapabilityName::ALL.into_iter().collect();

    let bridge = HostBinder::new_bridge(&Theme::from_palette(&Palette::default()), BTreeMap::new());
    let binder = HostBinder {
        slot: slot.clone(),
        allowed_uses: allowed,
        subscribed_topics: BTreeSet::new(),
        bridge,
        capabilities: Some(reg.clone()),
    };

    let code = r#"
const apps = require("@gary/apps");
const audio = require("@gary/audio");
const bt = require("@gary/bluetooth");
const brightness = require("@gary/brightness");
const clipboard = require("@gary/clipboard");
const dock = require("@gary/dock");
const exec = require("@gary/exec");
const files = require("@gary/files");
const menubar = require("@gary/menubar");
const network = require("@gary/network");
const notify = require("@gary/notify");
const nowplaying = require("@gary/nowplaying");
const paste = require("@gary/paste");
const perms = require("@gary/permissions");
const power = require("@gary/power");
const toast = require("@gary/toast");
const vision = require("@gary/vision");
const wallpaper = require("@gary/wallpaper");
const wifi = require("@gary/wifi");

export function run() {
  menubar.hide();
  dock.hide();
  dock.show();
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
  const exists = files.exists("notes/a.txt");
  let blocked = false;
  try { files.readText("../escape.txt"); } catch (e) { blocked = true; }

  const before = perms.check("accessibility");
  const afterOne = perms.request("accessibility");
  const all = perms.requestAll();

  apps.launch("com.apple.Safari");
  audio.setVolume(0.7, "output");
  audio.setMuted(true, "output");
  bt.setPower(false);
  nowplaying.command("next");
  power.stayAwake("display");
  power.lock();
  const pasted = paste.paste();
  notify.post({ title: "Hi", body: "Ready", sound: true });
  const ocr = vision.readText("/tmp/sample.png");
  const qr = vision.readCodes("/tmp/sample.png");
  const walls = wallpaper.set("/tmp/wall.png");
  const wifiInfo = wifi.info();
  const echo = exec.exec(["/bin/echo", "fast"]);

  let badUrl = false;
  try { network.fetch("file:///etc/passwd"); } catch (e) { badUrl = true; }

  return {
    clip, bright, content, exists, blocked, badEdge, badUrl,
    before, afterOne, allCount: Object.keys(all.statuses).length,
    pastedName: pasted.name, ocr, qrCount: qr.length,
    wallCount: walls.length, ssid: wifiInfo.ssid,
    echoOut: echo.stdout.trim(), echoStatus: echo.status,
  };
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
    assert_eq!(out["exists"], true);
    assert_eq!(out["blocked"], true);
    assert_eq!(out["badEdge"], true);
    assert_eq!(out["badUrl"], true);
    assert_eq!(out["before"], "notDetermined");
    assert_eq!(out["afterOne"], "granted");
    assert_eq!(out["allCount"], 9);
    assert_eq!(out["pastedName"], "Finder");
    assert_eq!(out["ocr"], "fake-ocr-text");
    assert_eq!(out["qrCount"], 1);
    assert_eq!(out["wallCount"], 1);
    assert_eq!(out["ssid"], "GaryLab");
    assert_eq!(out["echoOut"], "fast");
    assert_eq!(out["echoStatus"], 0);

    assert!(fake.permissions().check_all().all_granted());
    assert_eq!(
        fake.permissions().check(Permission::ScreenRecording),
        PermissionState::Granted
    );

    let mutations = fake.take_mutations();
    assert!(mutations.contains(&FakeMutation::WriteClipboard("hello-gary".to_owned())));
    assert!(mutations.contains(&FakeMutation::RequestPermission(Permission::Accessibility)));
    assert!(mutations.contains(&FakeMutation::LaunchApp("com.apple.Safari".to_owned())));
    assert!(mutations.contains(&FakeMutation::SetAudioVolume(AudioScope::Output, 0.7)));
    assert!(mutations.contains(&FakeMutation::SetAudioMuted(AudioScope::Output, true)));
    assert!(mutations.contains(&FakeMutation::SetBluetoothPower(false)));
    assert!(mutations.contains(&FakeMutation::MediaCommand(MediaCommand::Next)));
    assert!(mutations.contains(&FakeMutation::StayAwake(AwakeMode::Display)));
    assert!(mutations.contains(&FakeMutation::PowerAction(PowerAction::Lock)));
    assert!(mutations.contains(&FakeMutation::Paste));

    let cmds = reg.drain_commands();
    assert!(cmds.contains(&CapCommand::ClaimMenuBarHide {
        owner: slot.clone()
    }));
    assert!(cmds.contains(&CapCommand::ClaimDockReserve {
        owner: slot.clone(),
        edge: DockEdge::Bottom,
        size: 52.0,
    }));
    assert!(cmds.contains(&CapCommand::DockSetAutohide {
        owner: slot.clone(),
        hidden: true,
    }));
    assert!(cmds.contains(&CapCommand::DockSetAutohide {
        owner: slot.clone(),
        hidden: false,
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

#[test]
fn files_rejects_symlink_escape_and_exec_handles_large_stdin_and_timeout() {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let sandbox = std::env::temp_dir().join(format!("gary-caps-sec-{}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&sandbox).is_ok());

    // Place a hostile symlink inside the sandbox pointing outside it.
    let outside =
        std::env::temp_dir().join(format!("gary-outside-{}-{id}.txt", std::process::id()));
    fs::write(&outside, "top-secret").expect("write outside");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, sandbox.join("escape.txt")).expect("symlink");

    let fake = Arc::new(FakePlatform::new());
    let platform: Arc<dyn Platform> = fake;
    let reg = Arc::new(CapabilityRegistry::new(platform, &sandbox));
    let slot = SlotKey::new(
        PluginId::parse("user.sec").expect("id"),
        PluginKind::Service,
    );
    let allowed: BTreeSet<CapabilityName> = [CapabilityName::Files, CapabilityName::Exec]
        .into_iter()
        .collect();
    let bridge = HostBinder::new_bridge(&Theme::from_palette(&Palette::default()), BTreeMap::new());
    let binder = HostBinder {
        slot: slot.clone(),
        allowed_uses: allowed,
        subscribed_topics: BTreeSet::new(),
        bridge,
        capabilities: Some(reg),
    };

    let code = r#"
const files = require("@gary/files");
const exec = require("@gary/exec");

export function run() {
  let symBlocked = false;
  try { files.readText("escape.txt"); } catch (e) { symBlocked = true; }
  const big = "x".repeat(200000);
  const res = exec.exec(["/usr/bin/true"], { stdin: big });
  let timedOut = false;
  try { exec.exec(["/bin/sleep", "5"], { timeoutMs: 80 }); } catch (e) { timedOut = true; }
  return { symBlocked, bigStatus: res.status, timedOut };
}
"#;

    let sources = precompile_sources("sec.ts", &[("sec.ts", code)]).expect("precompile");
    let vm = PluginVm::start(slot, sources, binder, None, PluginVmConfig::default());
    assert!(vm.error().is_none(), "boot error: {:?}", vm.error());
    let out = vm.call_json("run", &[]).expect("run");
    assert_eq!(out["symBlocked"], true);
    assert_eq!(out["bigStatus"], 0);
    assert_eq!(out["timedOut"], true);

    drop(fs::remove_file(outside));
    drop(fs::remove_dir_all(sandbox));
}

#[test]
fn calendar_colorpicker_tray_nowplaying_seek_hotkeys_and_hyperkey_wire_end_to_end() {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let sandbox = std::env::temp_dir().join(format!("gary-caps-all6-{}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&sandbox).is_ok());

    let fake = Arc::new(FakePlatform::new());
    let platform: Arc<dyn Platform> = fake.clone();
    let reg = Arc::new(CapabilityRegistry::new(platform, &sandbox));
    let slot = SlotKey::new(
        PluginId::parse("user.all6").expect("id"),
        PluginKind::Service,
    );
    let allowed: BTreeSet<CapabilityName> = [
        CapabilityName::Calendar,
        CapabilityName::ColorPicker,
        CapabilityName::Tray,
        CapabilityName::NowPlaying,
        CapabilityName::Hotkeys,
        CapabilityName::HyperKey,
    ]
    .into_iter()
    .collect();
    let bridge = HostBinder::new_bridge(&Theme::from_palette(&Palette::default()), BTreeMap::new());
    let binder = HostBinder {
        slot: slot.clone(),
        allowed_uses: allowed,
        subscribed_topics: BTreeSet::new(),
        bridge,
        capabilities: Some(Arc::clone(&reg) as Arc<dyn gary_script::CapabilityBinder>),
    };

    let code = r#"
const cal = require("@gary/calendar");
const cp = require("@gary/colorpicker");
const tray = require("@gary/tray");
const np = require("@gary/nowplaying");
const hk = require("@gary/hotkeys");
const hyper = require("@gary/hyperkey");

export function run() {
  const cals = cal.calendars();
  const evs = cal.events(1000, 10000000);
  const picked = cp.pick();
  const tSnap = tray.snapshot();
  const pressed = tray.press("tray-1", { button: "right", modifiers: ["cmd"] });
  const seekOk = np.seek(42.5);
  const playOk = np.play();
  hk.register("launch", "hyper+m");
  hk.unregister("launch");
  hyper.start({ shift: true, tap: "escape", tapThresholdMs: 180 });
  hyper.stop();
  return {
    calCount: cals.length,
    evCount: evs.length,
    picked,
    trayItems: tSnap.items.length,
    trayOpened: pressed.opened,
    seekOk,
    playOk,
  };
}
"#;

    let sources = precompile_sources("all6.ts", &[("all6.ts", code)]).expect("precompile");
    let vm = PluginVm::start(slot, sources, binder, None, PluginVmConfig::default());
    assert!(vm.error().is_none(), "boot error: {:?}", vm.error());
    let out = vm.call_json("run", &[]).expect("run");
    assert_eq!(out["calCount"], 1);
    assert_eq!(out["evCount"], 1);
    assert_eq!(out["picked"], "#3b82f6");
    assert_eq!(out["trayItems"], 1);
    assert_eq!(out["trayOpened"], true);
    assert_eq!(out["seekOk"], true);
    assert_eq!(out["playOk"], true);

    let cmds = reg.drain_commands();
    assert_eq!(
        cmds.len(),
        4,
        "expected RegisterHotkey, UnregisterHotkey, SetHyperKey, ReleaseHyperKey: {cmds:?}"
    );
    let muts = fake.take_mutations();
    assert!(muts.iter().any(|m| matches!(m, FakeMutation::PickColor)));
    assert!(
        muts.iter()
            .any(|m| matches!(m, FakeMutation::TrayPress(..)))
    );
    assert!(
        muts.iter()
            .any(|m| matches!(m, FakeMutation::SeekMedia(s) if (*s - 42.5).abs() < 1e-6))
    );

    drop(fs::remove_dir_all(sandbox));
}

#[test]
fn api_specs_match_live_vm_exports_with_zero_drift() {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let sandbox = std::env::temp_dir().join(format!("gary-api-drift-{}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&sandbox).is_ok());

    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
    let reg = Arc::new(CapabilityRegistry::new(platform, &sandbox));
    let slot = SlotKey::new(
        PluginId::parse("user.drift").expect("id"),
        PluginKind::Service,
    );
    let allowed: BTreeSet<CapabilityName> = CapabilityName::ALL.into_iter().collect();
    let bridge = HostBinder::new_bridge(&Theme::from_palette(&Palette::default()), BTreeMap::new());
    let binder = HostBinder {
        slot: slot.clone(),
        allowed_uses: allowed,
        subscribed_topics: BTreeSet::new(),
        bridge,
        capabilities: Some(reg),
    };

    let code = r#"
export function inspect(specifiers: string[]) {
  const out: Record<string, string[]> = {};
  for (const spec of specifiers) {
    const mod = require(spec);
    out[spec] = Object.keys(mod).sort();
  }
  return out;
}
"#;
    let sources = precompile_sources("inspect.ts", &[("inspect.ts", code)]).expect("precompile");
    let vm = PluginVm::start(slot, sources, binder, None, PluginVmConfig::default());
    assert!(vm.error().is_none(), "boot error: {:?}", vm.error());

    // Every capability with a host service must appear in MODULE_SPECS.
    let spec_caps: BTreeSet<CapabilityName> = gary_caps::api::module_specs()
        .iter()
        .filter_map(|s| match s.kind {
            gary_caps::api::ModuleKind::Capability(c) => Some(c),
            gary_caps::api::ModuleKind::Core => None,
        })
        .collect();
    let expected_caps: BTreeSet<CapabilityName> = CapabilityName::ALL
        .into_iter()
        .filter(|c| c.has_host_service())
        .collect();
    assert_eq!(
        spec_caps, expected_caps,
        "MODULE_SPECS capability coverage drifted from CapabilityName::has_host_service"
    );

    let specifiers: Vec<serde_json::Value> = gary_caps::api::module_specs()
        .iter()
        .map(|s| serde_json::Value::String(s.specifier.to_owned()))
        .collect();
    let live = vm
        .call_json("inspect", &[serde_json::Value::Array(specifiers)])
        .expect("inspect");

    for spec in gary_caps::api::module_specs() {
        let got: Vec<String> = live[spec.specifier]
            .as_array()
            .expect("array")
            .iter()
            .filter_map(|v| v.as_str().map(ToOwned::to_owned))
            .collect();
        let mut expected: Vec<String> = spec.exports.iter().map(|s| (*s).to_owned()).collect();
        expected.sort();
        assert_eq!(
            got, expected,
            "module {} exports drifted between runtime and gary_caps::api::MODULE_SPECS",
            spec.specifier
        );
    }

    let dts = gary_caps::api::emit_dts(None);
    for spec in gary_caps::api::module_specs() {
        assert!(
            dts.contains(&format!("declare module \"{}\"", spec.specifier)),
            "emit_dts missing {}",
            spec.specifier
        );
    }
    assert!(gary_caps::api::render_api_doc(None).is_ok());
    assert!(gary_caps::api::render_api_doc(Some("audio")).is_ok());
    assert!(gary_caps::api::render_api_doc(Some("exec")).is_ok());
    assert!(gary_caps::api::render_api_doc(Some("storage")).is_ok());
    assert!(gary_caps::api::render_api_doc(Some("manifest")).is_ok());
    assert!(gary_caps::api::render_api_doc(Some("jsx")).is_ok());
    assert!(gary_caps::api::render_api_doc(Some("nope")).is_err());

    drop(fs::remove_dir_all(sandbox));
}

#[test]
fn exec_spawn_streams_cr_lf_stdin_stderr_and_cleans_up_on_kill() {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let sandbox = std::env::temp_dir().join(format!("gary-spawn-test-{}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&sandbox).is_ok());

    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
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

    let code = r#"
import * as execMod from "@gary/exec";

export function runStream() {
  const proc = execMod.spawn([
    "/bin/sh",
    "-c",
    "read line; printf 'got:%s\\rstep2\\n' \"$line\"; printf 'warn1\\n' >&2",
  ]);
  const wrote = proc.write("hello-gary\n");
  proc.closeStdin();
  const res = proc.wait(3000);
  return { wrote, res };
}

export function spawnAndKill() {
  const proc = execMod.spawn(["/bin/sleep", "30"]);
  const before = proc.poll();
  proc.kill();
  const after = proc.poll();
  return { beforeExited: before.exited, afterExited: after.exited };
}
"#;
    let sources = precompile_sources("spawn.ts", &[("spawn.ts", code)]).expect("precompile");
    let vm = PluginVm::start(slot, sources, binder, None, PluginVmConfig::default());
    assert!(vm.error().is_none(), "boot error: {:?}", vm.error());

    let stream = vm.call_json("runStream", &[]).expect("runStream");
    assert_eq!(stream["wrote"], true);
    assert_eq!(stream["res"]["exited"], true);
    assert_eq!(stream["res"]["status"], 0);
    assert_eq!(
        stream["res"]["stdout"],
        serde_json::json!(["got:hello-gary", "step2"])
    );
    assert_eq!(stream["res"]["stderr"], serde_json::json!(["warn1"]));

    let killed = vm.call_json("spawnAndKill", &[]).expect("spawnAndKill");
    assert_eq!(killed["beforeExited"], false);
    assert_eq!(killed["afterExited"], true);

    drop(fs::remove_dir_all(sandbox));
}

#[test]
fn audio_wifi_bluetooth_screen_and_clipboard_extended_bindings_wire_end_to_end() {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let sandbox = std::env::temp_dir().join(format!("gary-caps-ext-{}-{id}", std::process::id()));
    assert!(fs::create_dir_all(&sandbox).is_ok());

    let fake = Arc::new(FakePlatform::new());
    let platform: Arc<dyn Platform> = fake.clone();
    let reg = Arc::new(CapabilityRegistry::new(platform, &sandbox));
    let slot = SlotKey::new(
        PluginId::parse("user.extended").expect("id"),
        PluginKind::Service,
    );
    let allowed: BTreeSet<CapabilityName> = [
        CapabilityName::Audio,
        CapabilityName::WiFi,
        CapabilityName::Bluetooth,
        CapabilityName::Screen,
        CapabilityName::Clipboard,
    ]
    .into_iter()
    .collect();
    let bridge = HostBinder::new_bridge(&Theme::from_palette(&Palette::default()), BTreeMap::new());
    let binder = HostBinder {
        slot: slot.clone(),
        allowed_uses: allowed,
        subscribed_topics: BTreeSet::new(),
        bridge,
        capabilities: Some(reg.clone()),
    };

    let code = r#"
const audio = require("@gary/audio");
const wifi = require("@gary/wifi");
const bt = require("@gary/bluetooth");
const screen = require("@gary/screen");
const clip = require("@gary/clipboard");

export function run() {
  audio.setAppVolume(1234, 0.5);
  audio.setEqualizer({
    preamp: -2,
    bands: [{ type: "peak", frequency: 1000, gain: 3.5, q: 1.4 }],
  });
  const ap = audio.airplay();
  audio.selectAirPlay("Living Room");

  wifi.setPower(true);
  const nets = wifi.scan();
  const joined = wifi.join("GaryLab", "secret");
  const forgot = wifi.forget("GaryLab");
  const loc = wifi.requestLocation();

  const conn = bt.connect("aa-bb-cc-dd-ee-ff");
  const disc = bt.disconnect("aa-bb-cc-dd-ee-ff");
  const paired = bt.pair("11-22-33-44-55-66");
  bt.discover(true);
  const access = bt.requestAccess();

  const sel = screen.select();
  const cap = screen.capture({ x: 10, y: 20, width: 100, height: 80 }, { clipboard: true });
  const rec = screen.record({ display: "cg-1" }, "clip.mov", { audio: true });
  const stopped = screen.stopRecording();

  clip.writeText("secret", true);
  const imgRes = clip.writeImage("shot.png");
  const filesRes = clip.writeFiles(["a.txt", "b.txt"]);
  const readRes = clip.read();

  let badEq = false;
  try {
    audio.setEqualizer({ bands: [{ type: "peak", frequency: 5 }] });
  } catch {
    badEq = true;
  }

  let badRec = false;
  try {
    screen.record({ display: "cg-1" }, "bad.avi");
  } catch {
    badRec = true;
  }

  return {
    apLen: ap.length,
    netsLen: nets.length,
    joined,
    forgot,
    loc,
    conn,
    disc,
    paired,
    access,
    selWidth: sel.width,
    cap,
    recEndsMov: rec.endsWith("clip.mov"),
    stopped,
    imgCount: imgRes.count,
    filesCount: filesRes.count,
    readCount: readRes.count,
    badEq,
    badRec,
  };
}
"#;

    let sources = precompile_sources("ext.ts", &[("ext.ts", code)]).expect("precompile");
    let vm = PluginVm::start(slot, sources, binder, None, PluginVmConfig::default());
    assert!(vm.error().is_none(), "boot error: {:?}", vm.error());
    let out = vm.call_json("run", &[]).expect("run");
    assert_eq!(out["apLen"], 1);
    assert_eq!(out["netsLen"], 1);
    assert_eq!(out["joined"], "joined");
    assert_eq!(out["forgot"], "forgotten");
    assert_eq!(out["loc"], "authorized");
    assert_eq!(out["conn"], "connected");
    assert_eq!(out["disc"], "disconnected");
    assert_eq!(out["paired"], "paired");
    assert_eq!(out["access"], "allowed");
    assert_eq!(out["selWidth"], 200.0);
    assert_eq!(out["recEndsMov"], true);
    assert_eq!(out["badEq"], true);
    assert_eq!(out["badRec"], true);

    let muts = fake.take_mutations();
    assert!(
        muts.iter()
            .any(|m| matches!(m, FakeMutation::SetAppVolume(1234, _)))
    );
    assert!(
        muts.iter()
            .any(|m| matches!(m, FakeMutation::SetEqualizer(Some(_))))
    );
    assert!(
        muts.iter()
            .any(|m| matches!(m, FakeMutation::SelectAirPlay(n) if n == "Living Room"))
    );
    assert!(muts.iter().any(
        |m| matches!(m, FakeMutation::WifiJoin(s, Some(p)) if s == "GaryLab" && p == "secret")
    ));
    assert!(
        muts.iter()
            .any(|m| matches!(m, FakeMutation::BluetoothDiscover(h, true) if h == "user.extended"))
    );
    assert!(
        muts.iter()
            .any(|m| matches!(m, FakeMutation::ScreenRecord(h, _, _, _) if h == "user.extended"))
    );
    assert!(
        muts.iter()
            .any(|m| matches!(m, FakeMutation::WriteClipboardImage(_)))
    );
    assert!(
        muts.iter()
            .any(|m| matches!(m, FakeMutation::WriteClipboardFiles(v) if v.len() == 2))
    );

    drop(fs::remove_dir_all(sandbox));
}
