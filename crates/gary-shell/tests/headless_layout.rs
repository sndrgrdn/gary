#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::panic)]

//! Fast headless Rune layout & PNG capture verification tests using native `extra_builtins`
//! `GaryPlugin` fixtures (zero dependency on shipped widgets).

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gary_config::{GaryPaths, ShellConfig};
use gary_plugin_sdk::{
    CapabilityName, Effect, GaryPlugin, Icon, Input, InvariantViolation, Label, MediaKey,
    MenuBarItem, Never, PluginPresence, Runtime, Surface, Tone, Topics, Ui, Weight, manifest_for,
};
use gary_protocol::{Request, Response};
use gary_shell::{BuiltinPlugin, OverlayCommand, ShellDriver, ShellDriverConfig};
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    BarSection, DisplayId, DisplayInfo, Instant, MediaKeyEvent, MediaKeyGate, Modifiers,
    NotchRange, Pid, Platform, PluginId, Rect, SurfaceAddress, WallTime,
};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn temp_paths(tag: &str) -> GaryPaths {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "gary-headless-layout-{tag}-{}-{id}",
        std::process::id()
    ));
    drop(fs::remove_dir_all(&root));
    fs::create_dir_all(root.join("config")).expect("mkdir config");
    GaryPaths::under_root(&root)
}

fn builtin<P: GaryPlugin>() -> BuiltinPlugin {
    BuiltinPlugin {
        manifest: manifest_for::<P>().expect("manifest"),
        instantiate: || Ok(Box::new(Runtime::<P>::new_slot()?)),
    }
}

macro_rules! text_widget {
    ($name:ident, $id:literal, $label:literal) => {
        struct $name;
        impl GaryPlugin for $name {
            type State = ();
            type Event = ();
            type Timer = Never;
            const ID: &'static str = $id;
            const NAME: &'static str = $label;
            const CAPABILITIES: &'static [CapabilityName] = &[];
            const SUBSCRIBES: &'static [gary_plugin_sdk::TopicCapability] = &[];
            const PRESENCE: PluginPresence = PluginPresence::MenuBarItem;

            fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
                ((), Vec::new())
            }
            fn check_invariants(_state: &Self::State) -> Result<(), InvariantViolation> {
                Ok(())
            }
            fn step(
                state: Self::State,
                _input: Input<Self::Event, Self::Timer>,
                _topics: &Topics,
            ) -> (Self::State, Vec<Effect<Self::Timer>>) {
                (state, Vec::new())
            }
            fn render(
                _state: &Self::State,
                surface: Surface,
                _topics: &Topics,
                ui: &mut Ui<Self::Event>,
            ) {
                if surface == Surface::MenuBarItem {
                    ui.menu_bar_item(MenuBarItem::new($label), |ui| {
                        ui.label(Label::new($label).size(12.0));
                    });
                }
            }
        }
    };
}

text_widget!(LeftWidget, "test.left", "LEFT");
text_widget!(CbWidget, "test.cb", "CB");
text_widget!(CenterWidget, "test.center", "CENTER");
text_widget!(CeWidget, "test.ce", "CE");
text_widget!(RightWidget, "test.right", "RIGHT");

struct HiddenWidget;
impl GaryPlugin for HiddenWidget {
    type State = ();
    type Event = ();
    type Timer = Never;
    const ID: &'static str = "test.hidden";
    const NAME: &'static str = "Hidden";
    const CAPABILITIES: &'static [CapabilityName] = &[];
    const SUBSCRIBES: &'static [gary_plugin_sdk::TopicCapability] = &[];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItem;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        ((), Vec::new())
    }
    fn check_invariants(_state: &Self::State) -> Result<(), InvariantViolation> {
        Ok(())
    }
    fn step(
        state: Self::State,
        _input: Input<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        (state, Vec::new())
    }
    fn render(
        _state: &Self::State,
        _surface: Surface,
        _topics: &Topics,
        _ui: &mut Ui<Self::Event>,
    ) {
    }
}

struct CardOverlay;
impl GaryPlugin for CardOverlay {
    type State = ();
    type Event = ();
    type Timer = Never;
    const ID: &'static str = "test.card";
    const NAME: &'static str = "Test Card";
    const CAPABILITIES: &'static [CapabilityName] = &[];
    const SUBSCRIBES: &'static [gary_plugin_sdk::TopicCapability] = &[];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        ((), Vec::new())
    }
    fn check_invariants(_state: &Self::State) -> Result<(), InvariantViolation> {
        Ok(())
    }
    fn step(
        state: Self::State,
        _input: Input<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        (state, Vec::new())
    }
    fn render(_state: &Self::State, surface: Surface, _topics: &Topics, ui: &mut Ui<Self::Event>) {
        if surface == Surface::Panel {
            ui.panel(300.0, |ui| {
                ui.label(
                    Label::new("Headless Rune Card")
                        .size(16.0)
                        .weight(Weight::Semibold),
                );
                ui.label(
                    Label::new("Zero WindowServer needed")
                        .size(12.0)
                        .tone(Tone::FgSecondary),
                );
            });
        }
    }
}

#[derive(Clone, Debug)]
enum AnchorEv {
    Toggle,
}

struct AnchorDemo;
impl GaryPlugin for AnchorDemo {
    type State = bool;
    type Event = AnchorEv;
    type Timer = Never;
    const ID: &'static str = "test.anchor";
    const NAME: &'static str = "Anchor Demo";
    const CAPABILITIES: &'static [CapabilityName] = &[];
    const SUBSCRIBES: &'static [gary_plugin_sdk::TopicCapability] = &[];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        (false, Vec::new())
    }
    fn check_invariants(_state: &Self::State) -> Result<(), InvariantViolation> {
        Ok(())
    }
    fn step(
        state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        match input {
            Input::Action(AnchorEv::Toggle) => (state, vec![Effect::SurfaceToggle(Surface::Panel)]),
            Input::Surface(gary_plugin_sdk::SurfaceEvent::Opened(Surface::Panel)) => {
                (true, Vec::new())
            }
            Input::Surface(gary_plugin_sdk::SurfaceEvent::Closed(Surface::Panel)) => {
                (false, Vec::new())
            }
            _ => (state, Vec::new()),
        }
    }
    fn render(state: &Self::State, surface: Surface, _topics: &Topics, ui: &mut Ui<Self::Event>) {
        match surface {
            Surface::MenuBarItem => {
                ui.menu_bar_item(
                    MenuBarItem::new("anchor-pill")
                        .active(*state)
                        .on_press(AnchorEv::Toggle),
                    |ui| {
                        ui.label(Label::new("A").size(12.0));
                    },
                );
            }
            Surface::Panel => {
                ui.panel(316.0, |ui| {
                    ui.label(Label::new("Anchored Menu").size(13.0));
                });
            }
            Surface::Osd => {}
        }
    }
}

struct OsdDemo;
impl GaryPlugin for OsdDemo {
    type State = Option<MediaKeyEvent>;
    type Event = ();
    type Timer = Never;
    const ID: &'static str = "test.osd";
    const NAME: &'static str = "OSD";
    const CAPABILITIES: &'static [CapabilityName] = &[];
    const SUBSCRIBES: &'static [gary_plugin_sdk::TopicCapability] = &[];
    const PRESENCE: PluginPresence = PluginPresence::Osd;
    const MEDIA_KEYS: &'static [MediaKey] = &[MediaKey::VolumeUp, MediaKey::BrightnessUp];

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        (None, Vec::new())
    }
    fn check_invariants(_state: &Self::State) -> Result<(), InvariantViolation> {
        Ok(())
    }
    fn step(
        state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        _topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        match input {
            Input::MediaKey(ev) => (
                Some(ev),
                vec![
                    Effect::SurfaceSummon(Surface::Osd),
                    Effect::LogInfo(format!(
                        "media:{} shift:{} alt:{}",
                        ev.key.as_str(),
                        ev.modifiers.contains(Modifiers::SHIFT),
                        ev.modifiers.contains(Modifiers::ALT)
                    )),
                ],
            ),
            _ => (state, Vec::new()),
        }
    }
    fn render(state: &Self::State, surface: Surface, _topics: &Topics, ui: &mut Ui<Self::Event>) {
        if surface == Surface::Osd {
            let label = state.map_or("OSD", |ev| ev.key.as_str());
            ui.osd(200.0, |ui| {
                ui.symbol(gary_plugin_sdk::Symbol::new(Icon::SpeakerWave2).size(14.0));
                ui.label(Label::new(label).size(12.0));
            });
        }
    }
}

fn find_rect_by_text(elements: &[serde_json::Value], text: &str) -> [f64; 4] {
    let el = elements
        .iter()
        .find(|e| e.get("text").and_then(|v| v.as_str()) == Some(text))
        .unwrap_or_else(|| panic!("missing element with text \"{text}\" in {elements:?}"));
    let arr = el["rect"].as_array().expect("rect array");
    [
        arr[0].as_f64().expect("x"),
        arr[1].as_f64().expect("y"),
        arr[2].as_f64().expect("w"),
        arr[3].as_f64().expect("h"),
    ]
}

fn find_rect_by_key(elements: &[serde_json::Value], key: &str) -> [f64; 4] {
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
        extra_builtins: vec![
            builtin::<LeftWidget>(),
            builtin::<CbWidget>(),
            builtin::<CenterWidget>(),
            builtin::<CeWidget>(),
            builtin::<RightWidget>(),
        ],
    })
    .expect("boot driver");

    let t = Instant::from_millis(100);
    let w = WallTime::from_micros(1_776_000_000_000_000);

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

        let left_r = find_rect_by_text(elements, "LEFT");
        let cb_r = find_rect_by_text(elements, "CB");
        let notch_r = find_rect_by_key(elements, "bar.notch-gap");
        let center_r = find_rect_by_text(elements, "CENTER");
        let ce_r = find_rect_by_text(elements, "CE");
        let right_r = find_rect_by_text(elements, "RIGHT");

        assert!(left_r[0] < 100.0, "Left: {left_r:?}");
        assert!(
            cb_r[0] > 500.0 && cb_r[0] + cb_r[2] <= 656.5,
            "CB: {cb_r:?}"
        );
        assert!(
            (notch_r[0] - 656.0).abs() < 1.0 && (notch_r[2] - 200.0).abs() < 1.0,
            "notch: {notch_r:?}"
        );
        assert!(
            center_r[0] >= 855.5 && center_r[0] < 1050.0,
            "CENTER: {center_r:?}"
        );
        assert!(ce_r[0] > center_r[0] + center_r[2], "CE: {ce_r:?}");
        assert!(right_r[0] + right_r[2] > 1450.0, "RIGHT: {right_r:?}");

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
                "{name} not centered (cy={cy}, rect={r:?})"
            );
        }
    }

    let glassy_png = paths.config_dir.join("bar_glassy.png");
    let cap_req = Request::Capture {
        target: SurfaceAddress::parse("builtin.bar").expect("addr"),
        output_path: glassy_png.display().to_string(),
    }
    .encode_line()
    .expect("enc");
    let Response::Ok { value: cap_val } =
        Response::decode_line(&driver.handle_ipc_line(t, w, &cap_req)).expect("dec")
    else {
        panic!("capture glassy failed");
    };
    assert_eq!(cap_val["width"], 3024);
    assert_eq!(cap_val["height"], 76);
    let glassy_bytes = fs::read(&glassy_png).expect("read glassy png");
    assert_eq!(parse_png_dims(&glassy_bytes), (3024, 76));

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
    assert_ne!(glassy_bytes, solid_bytes);

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn non_notched_bar_centers_center_section_horizontally() {
    let paths = temp_paths("non-notched");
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
        extra_builtins: vec![
            builtin::<LeftWidget>(),
            builtin::<CenterWidget>(),
            builtin::<RightWidget>(),
        ],
    })
    .expect("boot driver");

    let req = Request::Tree {
        target: SurfaceAddress::parse("builtin.bar").expect("addr"),
    }
    .encode_line()
    .expect("enc");
    let Response::Ok { value } = Response::decode_line(&driver.handle_ipc_line(
        Instant::from_millis(100),
        WallTime::from_micros(1_776_000_000_000_000),
        &req,
    ))
    .expect("dec") else {
        panic!("tree failed");
    };
    let elements = value["displays"][0]["elements"]
        .as_array()
        .expect("elements");
    let left_r = find_rect_by_text(elements, "LEFT");
    let center_r = find_rect_by_text(elements, "CENTER");
    let right_r = find_rect_by_text(elements, "RIGHT");

    assert!(left_r[0] < 100.0);
    let center_cx = center_r[0] + center_r[2] * 0.5;
    assert!((center_cx - 960.0).abs() < 4.0, "center_cx={center_cx}");
    assert!(right_r[0] + right_r[2] > 1860.0);
    let center_cy = center_r[1] + center_r[3] * 0.5;
    assert!((center_cy - 16.0).abs() < 2.5, "center_cy={center_cy}");

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn surface_tree_and_capture_render_real_tree_and_png() {
    let paths = temp_paths("overlay");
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
        extra_builtins: vec![builtin::<CardOverlay>()],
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
        "gary tree test.card:main must render title text: {tree_els:?}"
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

    let mut driver = ShellDriver::boot(ShellDriverConfig {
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
        extra_builtins: vec![builtin::<AnchorDemo>()],
    })
    .expect("boot");
    let t = Instant::from_millis(2_000);
    let w = WallTime::from_micros(1_776_000_000_000_000);
    let click_req = Request::Click {
        target: SurfaceAddress::parse("builtin.bar").expect("addr"),
        key: "anchor-pill".to_owned(),
    }
    .encode_line()
    .expect("enc");

    drop(driver.drain_overlay_commands());
    let click_resp =
        Response::decode_line(&driver.handle_ipc_line(t, w, &click_req)).expect("decode click");
    assert!(matches!(click_resp, Response::Ok { .. }));
    let cmds = driver.drain_overlay_commands();
    let mount_rect = cmds
        .iter()
        .find_map(|c| match c {
            OverlayCommand::MountSurface { rect, .. } => Some(*rect),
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

    let t2 = Instant::from_nanos(t.as_nanos() + 100_000_000);
    assert!(driver.handle_desktop_click(t2, w, 1490.0, 16.0));
    drop(driver.drain_overlay_commands());
    let _ = driver.handle_ipc_line(
        Instant::from_nanos(t2.as_nanos() + 10_000_000),
        w,
        &click_req,
    );
    let reopen_cmds = driver.drain_overlay_commands();
    assert!(
        !reopen_cmds
            .iter()
            .any(|c| matches!(c, OverlayCommand::MountSurface { .. })),
        "clicking active icon again must toggle closed, not immediately re-open"
    );

    let t3 = Instant::from_millis(4_000);
    let r3 = driver.handle_ipc_line(t3, w, &click_req);
    let c3 = driver.drain_overlay_commands();
    assert!(
        c3.iter()
            .any(|c| matches!(c, OverlayCommand::MountSurface { .. })),
        "t3 click should reopen popover; reply={r3} cmds={c3:?}"
    );
    assert!(driver.handle_desktop_click(Instant::from_millis(5_000), w, 200.0, 500.0));
    let dismiss_cmds = driver.drain_overlay_commands();
    assert!(
        dismiss_cmds
            .iter()
            .any(|c| matches!(c, OverlayCommand::ParkSurface { .. })),
        "clicking outside on desktop must dismiss open menu"
    );

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn hidden_bar_widget_consumes_zero_width_and_zero_flex_gap() {
    let paths = temp_paths("hidden_zero_gap");
    fs::write(
        paths.shell_config(),
        serde_json::json!({
            "enabled": ["test.left", "test.hidden", "test.right"],
            "bar": { "right": ["test.left", "test.hidden", "test.right"] }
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
        extra_builtins: vec![
            builtin::<LeftWidget>(),
            builtin::<HiddenWidget>(),
            builtin::<RightWidget>(),
        ],
    })
    .expect("boot");

    let req = Request::Tree {
        target: SurfaceAddress::parse("builtin.bar").expect("addr"),
    }
    .encode_line()
    .expect("enc");
    let Response::Ok { value: data } = Response::decode_line(&driver.handle_ipc_line(
        Instant::from_millis(100),
        WallTime::from_micros(1_776_000_000_000_000),
        &req,
    ))
    .expect("dec") else {
        panic!("expected Ok tree response");
    };
    let elements = data["displays"][0]["elements"]
        .as_array()
        .expect("elements");
    let rect_a = find_rect_by_key(elements, "widget:test.left/bar-widget:render");
    let rect_c = find_rect_by_key(elements, "widget:test.right/bar-widget:render");
    let gap = rect_c[0] - (rect_a[0] + rect_a[2]);
    assert!(
        (5.5..=13.0).contains(&gap),
        "hidden middle widget must consume 0 width (gap={gap:.2}pt)"
    );
    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}

#[test]
fn media_key_claims_sync_and_dispatch_on_media_key_with_modifiers() {
    let mut gate = MediaKeyGate::new();
    assert!(gate.swallows(MediaKey::VolumeUp, true, true));
    assert!(gate.swallows(MediaKey::VolumeUp, false, false));
    assert!(!gate.swallows(MediaKey::VolumeUp, false, false));

    let paths = temp_paths("mediakeys_osd");
    fs::write(
        paths.shell_config(),
        serde_json::json!({ "enabled": ["test.osd"] }).to_string(),
    )
    .expect("shell.json");

    let mut osd_builtin = builtin::<OsdDemo>();
    osd_builtin
        .manifest
        .keep_loaded
        .insert(gary_types::PluginKind::Overlay);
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
        extra_builtins: vec![osd_builtin],
    })
    .expect("boot");

    let boot_cmds = driver.drain_overlay_commands();
    let claimed = boot_cmds.iter().rev().find_map(|c| match c {
        OverlayCommand::SyncMediaKeys { keys } => Some(keys.clone()),
        _ => None,
    });
    assert!(
        claimed.as_ref().is_some_and(|k| {
            k.contains(&MediaKey::VolumeUp) && k.contains(&MediaKey::BrightnessUp)
        }),
        "expected SyncMediaKeys, got {claimed:?}"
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
            OverlayCommand::MountSurface {
                focusable: false,
                ..
            }
        )),
        "OSD media key must summon a non-focusable overlay surface"
    );

    driver.drain_plugin_logs();
    let logs = fs::read_to_string(&paths.log_path).expect("read log");
    assert!(logs.contains("media:volume-up"), "expected log: {logs}");
    assert!(logs.contains("shift:true"), "expected shift:true: {logs}");
    assert!(logs.contains("alt:true"), "expected alt:true: {logs}");

    drop(fs::remove_dir_all(
        paths.config_dir.parent().unwrap_or(&paths.config_dir),
    ));
}
