#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::panic)]

//! Fast headless Rune layout & PNG capture verification tests.
//!
//! Locks in notched and non-notched 5-section bar geometry, vertical centering, `gary.bar` alias,
//! `:main` overlay routing, real CPU-rasterized PNG capture (`gary capture`), and
//! `gary plugin check --tree --png` without GPU, WindowServer, or Screen Recording permission.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_config::{GaryPaths, ShellConfig};
use gary_protocol::{Request, Response};
use gary_shell::{PluginCheckOptions, ShellDriver, ShellDriverConfig, check_plugin_dir};
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    BarSection, DisplayId, DisplayInfo, Instant, NotchRange, Pid, Platform, PluginId, PluginKind,
    Rect, SlotKey, SurfaceAddress, WallTime,
};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn temp_paths(tag: &str) -> GaryPaths {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "gary-headless-layout-{tag}-{}-{id}",
        std::process::id()
    ));
    drop(fs::remove_dir_all(&root));
    fs::create_dir_all(root.join("config").join("plugins")).expect("mkdir plugins");
    GaryPaths::under_root(&root)
}

fn write_widget_plugin(plugins_dir: &std::path::Path, id: &str, label: &str) {
    let dir = plugins_dir.join(id);
    fs::create_dir_all(&dir).expect("mkdir plugin");
    fs::write(
        dir.join("manifest.json"),
        serde_json::json!({
            "schemaVersion": 2,
            "id": id,
            "name": id,
            "kinds": ["bar-widget"],
            "entryPoints": { "bar-widget": "bar.tsx" }
        })
        .to_string(),
    )
    .expect("write manifest");
    fs::write(
        dir.join("bar.tsx"),
        format!(
            "export function render() {{\n  return (\n    <row key=\"{id}.root\" align=\"center\">\n      <text key=\"{id}.label\" size={{12}} color=\"#ffffff\">{label}</text>\n    </row>\n  );\n}}\n"
        ),
    )
    .expect("write bar.tsx");
}

fn write_overlay_plugin(plugins_dir: &std::path::Path, id: &str) -> PathBuf {
    let dir = plugins_dir.join(id);
    fs::create_dir_all(&dir).expect("mkdir overlay");
    fs::write(
        dir.join("manifest.json"),
        serde_json::json!({
            "schemaVersion": 2,
            "id": id,
            "name": "Test Overlay",
            "kinds": ["overlay"],
            "entryPoints": { "overlay": "overlay.tsx" }
        })
        .to_string(),
    )
    .expect("write manifest");
    fs::write(
        dir.join("overlay.tsx"),
        "export function render() {\n  return (\n    <col key=\"overlay.card\" fill=\"#181a24\" radius={14} pad={16} gap={8}>\n      <text key=\"overlay.title\" size={16} weight=\"semibold\" color=\"#eef2f8\">Headless Rune Card</text>\n      <text key=\"overlay.sub\" size={12} color=\"#a0a8b8\">Zero WindowServer needed</text>\n    </col>\n  );\n}\n",
    )
    .expect("write overlay.tsx");
    dir
}

fn find_rect(elements: &[serde_json::Value], key: &str) -> [f64; 4] {
    let el = elements
        .iter()
        .find(|e| e.get("key").and_then(|v| v.as_str()) == Some(key))
        .unwrap_or_else(|| panic!("missing element with key \"{key}\" in {elements:?}"));
    let arr = el["rect"].as_array().expect("rect array");
    [
        arr[0].as_f64().expect("x"),
        arr[1].as_f64().expect("y"),
        arr[2].as_f64().expect("w"),
        arr[3].as_f64().expect("h"),
    ]
}

fn parse_png_dims(bytes: &[u8]) -> (u32, u32) {
    assert!(bytes.len() > 32, "PNG too small: {} bytes", bytes.len());
    assert_eq!(&bytes[0..8], b"\x89PNG\r\n\x1a\n", "invalid PNG signature");
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    (w, h)
}

#[test]
fn notched_bar_5_section_layout_and_png_capture_match_exact_geometry() {
    let paths = temp_paths("notched");
    let plugins_dir = paths.user_plugins_dir();
    write_widget_plugin(&plugins_dir, "test.left", "LEFT");
    write_widget_plugin(&plugins_dir, "test.cb", "CB");
    write_widget_plugin(&plugins_dir, "test.center", "CENTER");
    write_widget_plugin(&plugins_dir, "test.ce", "CE");
    write_widget_plugin(&plugins_dir, "test.right", "RIGHT");

    fs::write(
        paths.shell_config(),
        serde_json::json!({
            "enabled": ["test.left", "test.cb", "test.center", "test.ce", "test.right"],
            "bar": {
                "left": ["test.left"],
                "centerBegin": ["test.cb"],
                "center": ["test.center"],
                "centerEnd": ["test.ce"],
                "right": ["test.right"]
            }
        })
        .to_string(),
    )
    .expect("write shell.json");

    let display = DisplayInfo {
        id: DisplayId::parse("cg-1").expect("id"),
        index: 0,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 38.0,
        notch: Some(NotchRange {
            left: 656.0,
            right: 856.0,
        }),
        refresh_rate: 120,
    };

    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(100).expect("pid"),
        displays: vec![display],
    })
    .expect("boot driver");

    let t = Instant::from_millis(100);
    let w = WallTime::from_micros(1_776_000_000_000_000);

    // Verify both `builtin.bar` and `gary.bar` aliases return exact Rune layout trees.
    for target in ["builtin.bar", "gary.bar"] {
        let req = Request::Tree {
            target: SurfaceAddress::parse(target).expect("addr"),
        }
        .encode_line()
        .expect("enc");
        let resp = Response::decode_line(&driver.handle_ipc_line(t, w, &req)).expect("dec");
        let Response::Ok { value } = resp else {
            panic!("tree {target} failed: {resp:?}");
        };
        assert_eq!(value["kind"], "bar");
        let disp0 = &value["displays"][0];
        assert_eq!(disp0["height"].as_f64(), Some(38.0));
        let elements = disp0["elements"].as_array().expect("elements array");
        assert!(
            !elements.is_empty(),
            "tree {target} must contain rendered Rune elements"
        );

        let left_r = find_rect(elements, "test.left.label");
        let cb_r = find_rect(elements, "test.cb.label");
        let notch_r = find_rect(elements, "bar.notch-gap");
        let center_r = find_rect(elements, "test.center.label");
        let ce_r = find_rect(elements, "test.ce.label");
        let right_r = find_rect(elements, "test.right.label");

        assert!(
            left_r[0] < 100.0,
            "Left widget must sit on far left: {left_r:?}"
        );
        assert!(
            cb_r[0] > 500.0 && cb_r[0] + cb_r[2] <= 656.5,
            "CenterBegin must sit just left of notch [656..856]: {cb_r:?}"
        );
        assert!(
            (notch_r[0] - 656.0).abs() < 1.0 && (notch_r[2] - 200.0).abs() < 1.0,
            "Notch gap must span [656..856]: {notch_r:?}"
        );
        assert!(
            center_r[0] >= 855.5 && center_r[0] < 1050.0,
            "Center must sit immediately right of notch: {center_r:?}"
        );
        assert!(
            ce_r[0] > center_r[0] + center_r[2],
            "CenterEnd must sit to the right of Center: {ce_r:?} vs {center_r:?}"
        );
        assert!(
            right_r[0] + right_r[2] > 1450.0,
            "Right widget must sit on far right: {right_r:?}"
        );

        // Every widget must be vertically centered in the 38 pt notched bar.
        for (name, r) in [
            ("left", left_r),
            ("cb", cb_r),
            ("center", center_r),
            ("ce", ce_r),
            ("right", right_r),
        ] {
            let cy = r[1] + r[3] * 0.5;
            assert!(
                (cy - 19.0).abs() < 2.5,
                "{name} must be vertically centered in 38pt bar (cy={cy}, rect={r:?})"
            );
        }
    }

    // Native Rune PNG capture: Glassy vs Solid theme must produce valid 3024x76 PNGs with distinct bytes.
    let glassy_png = paths.config_dir.join("bar_glassy.png");
    let cap_req = Request::Capture {
        target: SurfaceAddress::parse("builtin.bar").expect("addr"),
        output_path: glassy_png.display().to_string(),
    }
    .encode_line()
    .expect("enc");
    let cap_resp = Response::decode_line(&driver.handle_ipc_line(t, w, &cap_req)).expect("dec");
    let Response::Ok { value: cap_val } = cap_resp else {
        panic!("capture glassy failed: {cap_resp:?}");
    };
    assert_eq!(cap_val["width"], 3024);
    assert_eq!(cap_val["height"], 76);
    let glassy_bytes = fs::read(&glassy_png).expect("read glassy png");
    assert_eq!(parse_png_dims(&glassy_bytes), (3024, 76));

    // Apply solid accent theme and re-capture.
    let apply_req = Request::ApplyTheme {
        theme_json: serde_json::json!({
            "colors": { "background": "#ff5533" },
            "bar": { "height": 32, "paddingX": 10, "background": "solid", "glassyAlpha": 0.28 }
        })
        .to_string(),
    }
    .encode_line()
    .expect("enc");
    let _ = driver.handle_ipc_line(Instant::from_millis(200), w, &apply_req);

    let solid_png = paths.config_dir.join("bar_solid.png");
    let cap_req2 = Request::Capture {
        target: SurfaceAddress::parse("gary.bar").expect("addr"),
        output_path: solid_png.display().to_string(),
    }
    .encode_line()
    .expect("enc");
    let cap_resp2 =
        Response::decode_line(&driver.handle_ipc_line(Instant::from_millis(210), w, &cap_req2))
            .expect("dec");
    assert!(matches!(cap_resp2, Response::Ok { .. }));
    let solid_bytes = fs::read(&solid_png).expect("read solid png");
    assert_eq!(parse_png_dims(&solid_bytes), (3024, 76));
    assert_ne!(
        glassy_bytes, solid_bytes,
        "switching Glassy -> Solid #ff5533 must change rendered PNG pixels"
    );

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn non_notched_bar_centers_center_section_horizontally() {
    let paths = temp_paths("non-notched");
    let plugins_dir = paths.user_plugins_dir();
    write_widget_plugin(&plugins_dir, "test.left", "LEFT");
    write_widget_plugin(&plugins_dir, "test.center", "CENTER");
    write_widget_plugin(&plugins_dir, "test.right", "RIGHT");

    fs::write(
        paths.shell_config(),
        serde_json::json!({
            "enabled": ["test.left", "test.center", "test.right"],
            "bar": {
                "left": ["test.left"],
                "center": ["test.center"],
                "right": ["test.right"]
            }
        })
        .to_string(),
    )
    .expect("write shell.json");

    let display = DisplayInfo {
        id: DisplayId::parse("cg-2").expect("id"),
        index: 0,
        frame: Rect::new(0.0, 0.0, 1920.0, 1080.0),
        band: 32.0,
        notch: None,
        refresh_rate: 60,
    };

    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(101).expect("pid"),
        displays: vec![display],
    })
    .expect("boot driver");

    let req = Request::Tree {
        target: SurfaceAddress::parse("builtin.bar").expect("addr"),
    }
    .encode_line()
    .expect("enc");
    let resp = Response::decode_line(&driver.handle_ipc_line(
        Instant::from_millis(100),
        WallTime::from_micros(1_776_000_000_000_000),
        &req,
    ))
    .expect("dec");
    let Response::Ok { value } = resp else {
        panic!("tree failed: {resp:?}");
    };
    let elements = value["displays"][0]["elements"]
        .as_array()
        .expect("elements");
    let left_r = find_rect(elements, "test.left.label");
    let center_r = find_rect(elements, "test.center.label");
    let right_r = find_rect(elements, "test.right.label");

    assert!(left_r[0] < 100.0);
    let center_cx = center_r[0] + center_r[2] * 0.5;
    assert!(
        (center_cx - 960.0).abs() < 4.0,
        "Center section must be horizontally centered on 1920pt display (cx={center_cx}, rect={center_r:?})"
    );
    assert!(right_r[0] + right_r[2] > 1860.0);
    let center_cy = center_r[1] + center_r[3] * 0.5;
    assert!(
        (center_cy - 16.0).abs() < 2.5,
        "Center widget must be vertically centered in 32pt bar (cy={center_cy})"
    );

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn plugin_check_and_surface_capture_render_real_tree_and_png() {
    let paths = temp_paths("overlay");
    let plugin_dir = write_overlay_plugin(&paths.user_plugins_dir(), "test.card");
    let out_png = paths.config_dir.join("card_check.png");

    let report = check_plugin_dir(
        &plugin_dir,
        &PluginCheckOptions {
            typecheck: false,
            tree: true,
            png: Some(out_png.clone()),
            size: Some((400.0, 220.0)),
            symbols: None,
        },
    );
    assert!(report.ok, "plugin check failed: {:?}", report.errors);
    assert_eq!(report.surfaces.len(), 1);
    let surf = &report.surfaces[0];
    assert_eq!(surf.surface, "main");
    assert_eq!(surf.size, [400.0, 220.0]);
    assert!(surf.element_count >= 3);
    let els = surf.elements.as_ref().expect("tree requested");
    assert!(
        els.iter()
            .any(|e| e.text.as_deref() == Some("Headless Rune Card")),
        "rendered element tree must contain overlay title text: {els:?}"
    );
    let bytes = fs::read(&out_png).expect("read check png");
    assert_eq!(parse_png_dims(&bytes), (800, 440));

    // Also verify live ShellDriver `gary tree test.card:main` and `gary capture test.card:main`.
    fs::write(
        paths.shell_config(),
        serde_json::json!({ "enabled": ["test.card"] }).to_string(),
    )
    .expect("write shell.json");
    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(102).expect("pid"),
        displays: vec![DisplayInfo {
            id: DisplayId::parse("cg-1").expect("id"),
            index: 0,
            frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
            band: 38.0,
            notch: None,
            refresh_rate: 120,
        }],
    })
    .expect("boot driver");

    let t = Instant::from_millis(100);
    let w = WallTime::from_micros(1_776_000_000_000_000);
    let summon_req = Request::Summon {
        target: SurfaceAddress::parse("test.card:main").expect("addr"),
    }
    .encode_line()
    .expect("enc");
    let _ = driver.handle_ipc_line(t, w, &summon_req);

    let tree_req = Request::Tree {
        target: SurfaceAddress::parse("test.card:main").expect("addr"),
    }
    .encode_line()
    .expect("enc");
    let Response::Ok { value: tree_val } =
        Response::decode_line(&driver.handle_ipc_line(t, w, &tree_req)).expect("dec")
    else {
        panic!("tree test.card:main failed");
    };
    let tree_els = tree_val["elements"].as_array().expect("elements");
    assert!(
        tree_els
            .iter()
            .any(|e| e.get("text").and_then(|v| v.as_str()) == Some("Headless Rune Card")),
        "gary tree test.card:main must render view() text: {tree_els:?}"
    );

    let live_cap_png = paths.config_dir.join("card_live.png");
    let cap_req = Request::Capture {
        target: SurfaceAddress::parse("test.card:main").expect("addr"),
        output_path: live_cap_png.display().to_string(),
    }
    .encode_line()
    .expect("enc");
    let Response::Ok { value: cap_val } =
        Response::decode_line(&driver.handle_ipc_line(t, w, &cap_req)).expect("dec")
    else {
        panic!("capture test.card:main failed");
    };
    assert!(cap_val["bytes"].as_u64().unwrap_or(0) > 200);
    let cap_bytes = fs::read(&live_cap_png).expect("read live cap png");
    let (cw, ch) = parse_png_dims(&cap_bytes);
    assert!(cw >= 200 && ch >= 80, "unexpected captured dims {cw}x{ch}");

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn bar_widget_toggle_anchors_below_icon_toggles_and_dismisses_on_click_outside() {
    let paths = temp_paths("anchor_toggle_clickout");
    let widget_dir = paths.config_dir.join("plugins").join("anchor_demo");
    fs::create_dir_all(&widget_dir).expect("mkdir");
    fs::write(
        widget_dir.join("manifest.json"),
        r#"{
  "schemaVersion": 2,
  "id": "test.anchor",
  "name": "Anchor Demo",
  "kinds": ["bar-widget", "menu"],
  "entryPoints": { "bar-widget": "bar.tsx", "menu": "menu.tsx" },
  "uses": { "bar-widget": ["screen"], "menu": [] }
}"#,
    )
    .expect("manifest");
    fs::write(
        widget_dir.join("bar.tsx"),
        r#"
const screen = require("@gary/screen");
export function trigger() {
  screen.toggle("test.anchor:main");
  return true;
}
export function render() {
  return <row w={26} h={22} center><text size={12}>A</text></row>;
}
"#,
    )
    .expect("bar");
    fs::write(
        widget_dir.join("menu.tsx"),
        r##"
export function render() {
  return (
    <box pad={14}>
      <col w={316} h={200} fill="#181616">
        <text size={13}>Anchored Menu</text>
      </col>
    </box>
  );
}
"##,
    )
    .expect("menu");

    let mut shell_cfg = ShellConfig::default();
    shell_cfg
        .enabled
        .insert(PluginId::parse("test.anchor").expect("id"));
    shell_cfg.bar.insert(
        BarSection::Right,
        vec![PluginId::parse("test.anchor").expect("id")],
    );
    fs::write(
        paths.config_dir.join("shell.json"),
        serde_json::to_string_pretty(&shell_cfg).expect("json"),
    )
    .expect("shell.json");

    let cfg = ShellDriverConfig {
        paths: paths.clone(),
        platform: Arc::new(FakePlatform::new()),
        drives_system: false,
        own_pid: Pid::new(100).expect("pid"),
        displays: vec![DisplayInfo {
            id: DisplayId::parse("main").expect("id"),
            index: 0,
            frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
            band: 34.0,
            notch: None,
            refresh_rate: 120,
        }],
    };
    let mut driver = ShellDriver::boot(cfg).expect("boot");
    let t = Instant::from_millis(2_000);
    let w = WallTime::from_micros(1_776_000_000_000_000);

    // 1. Trigger from right-side bar widget: menu must mount anchored near right edge, NOT centered!
    drop(driver.drain_overlay_commands());
    let bar_slot = SlotKey::new(
        PluginId::parse("test.anchor").expect("id"),
        PluginKind::BarWidget,
    );
    assert!(driver.call_slot_json(&bar_slot, "trigger", &[]).is_some());
    driver.flush_capability_commands(t, w);
    let cmds = driver.drain_overlay_commands();
    let mount_rect = cmds
        .iter()
        .find_map(|c| match c {
            gary_shell::OverlayCommand::MountSurface { rect, .. } => Some(*rect),
            _ => None,
        })
        .expect("expected MountSurface command");
    assert!(
        mount_rect.origin.x > 1000.0,
        "right-side bar widget menu should anchor near right edge (> 1000), got x={}",
        mount_rect.origin.x
    );
    assert!(
        mount_rect.origin.y < 40.0,
        "bar menu should open immediately beneath the bar, got y={}",
        mount_rect.origin.y
    );

    // 2. Clicking inside the bar band + immediately triggering the SAME icon must toggle OFF (not reopen!).
    let t2 = Instant::from_nanos(t.as_nanos() + 100_000_000);
    assert!(driver.handle_desktop_click(t2, w, 1490.0, 16.0));
    drop(driver.drain_overlay_commands());
    assert!(driver.call_slot_json(&bar_slot, "trigger", &[]).is_some());
    driver.flush_capability_commands(Instant::from_nanos(t2.as_nanos() + 10_000_000), w);
    let reopen_cmds = driver.drain_overlay_commands();
    assert!(
        !reopen_cmds
            .iter()
            .any(|c| matches!(c, gary_shell::OverlayCommand::MountSurface { .. })),
        "clicking active icon again must toggle closed, not immediately re-open"
    );

    // 3. Re-open after guard expires, then click outside on the desktop: must park/dismiss!
    let t3 = Instant::from_millis(4_000);
    assert!(driver.call_slot_json(&bar_slot, "trigger", &[]).is_some());
    driver.flush_capability_commands(t3, w);
    drop(driver.drain_overlay_commands());
    assert!(driver.handle_desktop_click(Instant::from_millis(5_000), w, 200.0, 500.0));
    let dismiss_cmds = driver.drain_overlay_commands();
    assert!(
        dismiss_cmds
            .iter()
            .any(|c| matches!(c, gary_shell::OverlayCommand::ParkSurface { .. })),
        "clicking outside on desktop must dismiss open menu"
    );

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn hidden_bar_widget_consumes_zero_width_and_zero_flex_gap() {
    let paths = temp_paths("hidden_zero_gap");
    let plugins_dir = paths.user_plugins_dir();
    write_widget_plugin(&plugins_dir, "test.a", "A");
    write_widget_plugin(&plugins_dir, "test.c", "C");

    let hidden_dir = plugins_dir.join("test.hidden");
    fs::create_dir_all(&hidden_dir).expect("mkdir");
    fs::write(
        hidden_dir.join("manifest.json"),
        serde_json::json!({
            "schemaVersion": 2,
            "id": "test.hidden",
            "name": "hidden",
            "kinds": ["bar-widget"],
            "entryPoints": { "bar-widget": "bar.tsx" }
        })
        .to_string(),
    )
    .expect("manifest");
    fs::write(
        hidden_dir.join("bar.tsx"),
        "export function render() { return <hidden key=\"h\" />; }\n",
    )
    .expect("bar");

    fs::write(
        paths.shell_config(),
        serde_json::json!({
            "enabled": ["test.a", "test.hidden", "test.c"],
            "bar": { "right": ["test.a", "test.hidden", "test.c"] }
        })
        .to_string(),
    )
    .expect("shell.json");

    let display = DisplayInfo {
        id: DisplayId::parse("cg-1").expect("id"),
        index: 0,
        frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
        band: 34.0,
        notch: None,
        refresh_rate: 120,
    };
    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform,
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(101).expect("pid"),
        displays: vec![display],
    })
    .expect("boot");

    let req = Request::Tree {
        target: SurfaceAddress::parse("builtin.bar").expect("addr"),
    }
    .encode_line()
    .expect("enc");
    let resp = Response::decode_line(&driver.handle_ipc_line(
        Instant::from_millis(100),
        WallTime::from_micros(1_776_000_000_000_000),
        &req,
    ))
    .expect("dec");
    let Response::Ok { value: data } = resp else {
        panic!("expected Ok tree response");
    };
    let elements = data["displays"][0]["elements"]
        .as_array()
        .expect("elements");
    let rect_a = find_rect(elements, "js:test.a/bar-widget:render");
    let rect_c = find_rect(elements, "js:test.c/bar-widget:render");
    let gap = rect_c[0] - (rect_a[0] + rect_a[2]);
    assert!(
        (gap - 6.0).abs() < 0.5,
        "hidden middle widget must add 0 extra gap (expected 6.0pt, got {gap:.2}pt)"
    );
    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn media_key_claims_sync_and_dispatch_on_media_key_with_modifiers() {
    use gary_types::{MediaKey, MediaKeyEvent, MediaKeyGate, Modifiers};

    // Pure NX_SYSDEFINED decoding + held-key swallow gate checks.
    let vol_up_down = 0x0000_0A00i64;
    let vol_up_repeat = 0x0000_0A01i64;
    let vol_up_up = 0x0000_0B00i64;
    assert_eq!(
        MediaKey::decode_nx_data(0x0002_0A00i64),
        Some((MediaKey::BrightnessUp, true, false))
    );
    assert_eq!(
        MediaKey::decode_nx_data(vol_up_down),
        Some((MediaKey::VolumeUp, true, false))
    );
    assert_eq!(
        MediaKey::decode_nx_data(vol_up_repeat),
        Some((MediaKey::VolumeUp, true, true))
    );
    assert_eq!(
        MediaKey::decode_nx_data(vol_up_up),
        Some((MediaKey::VolumeUp, false, false))
    );
    assert_eq!(MediaKey::decode_nx_data(0x00FF_0C00), None);

    let mut gate = MediaKeyGate::new();
    assert!(gate.swallows(MediaKey::VolumeUp, true, true));
    // Even if claim is dropped mid-hold, matching key-up stays swallowed so macOS doesn't see an orphan release.
    assert!(gate.swallows(MediaKey::VolumeUp, false, false));
    assert!(!gate.swallows(MediaKey::VolumeUp, false, false));

    // Integration: OSD manifest claiming media keys emits SyncMediaKeys and handles onMediaKey.
    let paths = temp_paths("mediakeys_osd");
    let osd_dir = paths.user_plugins_dir().join("osd");
    fs::create_dir_all(&osd_dir).expect("mkdir");
    fs::write(
        osd_dir.join("manifest.json"),
        serde_json::json!({
            "schemaVersion": 2,
            "id": "test.osd",
            "name": "OSD",
            "kinds": ["overlay"],
            "entryPoints": { "overlay": "overlay.tsx" },
            "uses": ["screen"],
            "mediakeys": ["volume-up", "brightness-up"],
            "keepLoaded": ["overlay"]
        })
        .to_string(),
    )
    .expect("manifest");
    fs::write(
        osd_dir.join("overlay.tsx"),
        r##"
const screen = require("@gary/screen");
let last = null;
export function onMediaKey(ev) {
  last = ev;
  screen.summon("test.osd:main");
  return true;
}
export function getLast() { return last; }
export function render() {
  return <box pad={14}><row w={200} h={40} fill="#181616"><text size={12}>OSD</text></row></box>;
}
"##,
    )
    .expect("overlay");
    fs::write(
        paths.shell_config(),
        serde_json::json!({ "enabled": ["test.osd"] }).to_string(),
    )
    .expect("shell.json");

    let mut driver = ShellDriver::boot(ShellDriverConfig {
        platform: Arc::new(FakePlatform::new()),
        drives_system: false,
        paths: paths.clone(),
        own_pid: Pid::new(102).expect("pid"),
        displays: vec![DisplayInfo {
            id: DisplayId::parse("cg-1").expect("id"),
            index: 0,
            frame: Rect::new(0.0, 0.0, 1512.0, 982.0),
            band: 34.0,
            notch: None,
            refresh_rate: 120,
        }],
    })
    .expect("boot");

    let boot_cmds = driver.drain_overlay_commands();
    let claimed = boot_cmds.iter().rev().find_map(|c| match c {
        gary_shell::OverlayCommand::SyncMediaKeys { keys } => Some(keys.clone()),
        _ => None,
    });
    assert!(
        claimed.as_ref().is_some_and(|k| {
            k.contains(&MediaKey::VolumeUp) && k.contains(&MediaKey::BrightnessUp)
        }),
        "expected SyncMediaKeys with volume-up and brightness-up, got {claimed:?}"
    );

    let t = Instant::from_millis(200);
    let w = WallTime::from_micros(1_776_000_000_000_000);
    let handled = driver.handle_media_key_event(
        t,
        w,
        MediaKeyEvent {
            key: MediaKey::VolumeUp,
            down: true,
            is_repeat: false,
            modifiers: Modifiers::SHIFT.union(Modifiers::ALT),
        },
    );
    assert!(handled, "claimed volume-up press must be handled");
    let after_cmds = driver.drain_overlay_commands();
    assert!(
        after_cmds.iter().any(|c| matches!(
            c,
            gary_shell::OverlayCommand::MountSurface {
                focusable: false,
                ..
            }
        )),
        "OSD onMediaKey must summon a non-focusable overlay surface"
    );

    let slot = SlotKey::new(
        PluginId::parse("test.osd").expect("id"),
        PluginKind::Overlay,
    );
    let last = driver
        .call_slot_json(&slot, "getLast", &[])
        .expect("getLast");
    assert_eq!(last["key"], "volume-up");
    assert_eq!(last["modifiers"], serde_json::json!(["shift", "option"]));

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}
