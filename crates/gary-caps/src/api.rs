//! Single-source-of-truth TypeScript `.d.ts` and CLI API reference for Gary v2 plugins.
//!
//! Verified in tests against a live `PluginVm` with all 32 capabilities enabled so the emitted
//! signatures cannot drift from the actual registered `@gary/*` host modules.

use gary_types::CapabilityName;
use std::collections::BTreeSet;

/// Whether a `@gary/*` module is always available or requires a `manifest.uses` capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleKind {
    Core,
    Capability(CapabilityName),
}

/// Authoritative specification for one `@gary/*` module registered into PsychoScript VMs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleSpec {
    pub specifier: &'static str,
    pub short_name: &'static str,
    pub kind: ModuleKind,
    pub summary: &'static str,
    pub exports: &'static [&'static str],
    pub dts_body: &'static str,
}

/// All always-available core modules plus all capability-gated host modules.
pub const MODULE_SPECS: &[ModuleSpec] = &[
    ModuleSpec {
        specifier: "@gary/state",
        short_name: "state",
        kind: ModuleKind::Core,
        summary: "Subscribed topic signals and latest cached values (always available).",
        exports: &["latest", "signals"],
        dts_body: r#"  export interface HostSignal<T = any> {
    Connect(cb: (value: T) => void): { Disconnect(): void };
    Once(cb: (value: T) => void): { Disconnect(): void };
    Wait(): Promise<T>;
  }
  export const signals: Record<string, HostSignal<any>>;
  export function latest<T = any>(topic: string): T | undefined;"#,
    },
    ModuleSpec {
        specifier: "@gary/theme",
        short_name: "theme",
        kind: ModuleKind::Core,
        summary: "Live resolved Gary theme colors, typography, and bar settings.",
        exports: &["get"],
        dts_body: r#"  export interface ThemeSnapshot {
    colors: Record<string, { r: number; g: number; b: number; a: number }>;
    bar: {
      height: number;
      paddingX: number;
      background: "glassy" | "solid" | "none";
      glassyAlpha: number;
    };
    [key: string]: any;
  }
  export function get(): ThemeSnapshot;"#,
    },
    ModuleSpec {
        specifier: "@gary/config",
        short_name: "config",
        kind: ModuleKind::Core,
        summary: "Per-plugin settings from shell.json merged with manifest defaultSettings.",
        exports: &["get", "getAll"],
        dts_body: r#"  export function get<T = any>(key: string): T | undefined;
  export function getAll(): Record<string, any>;"#,
    },
    ModuleSpec {
        specifier: "@gary/log",
        short_name: "log",
        kind: ModuleKind::Core,
        summary: "Structured log sink routed into Gary's bounded log ring.",
        exports: &["error", "info", "warn"],
        dts_body: r#"  export function info(message: unknown): void;
  export function warn(message: unknown): void;
  export function error(message: unknown): void;"#,
    },
    ModuleSpec {
        specifier: "@gary/storage",
        short_name: "storage",
        kind: ModuleKind::Core,
        summary: "Persistent per-plugin JSON key-value store shared across a plugin's kinds.",
        exports: &["clear", "get", "getAll", "keys", "remove", "set"],
        dts_body: r#"  export function get<T = any>(key: string): T | undefined;
  export function set(key: string, value: unknown): void;
  export function remove(key: string): boolean;
  export function clear(): void;
  export function keys(): string[];
  export function getAll(): Record<string, any>;"#,
    },
    ModuleSpec {
        specifier: "@gary/apps",
        short_name: "apps",
        kind: ModuleKind::Capability(CapabilityName::Apps),
        summary: "Running/installed macOS apps and launch/activate/quit actions.",
        exports: &["activate", "installed", "launch", "quit", "running"],
        dts_body: r#"  export interface AppInfo {
    name: string;
    bundleId?: string | null;
    pid?: number | null;
    active?: boolean;
    hidden?: boolean;
    path?: string | null;
  }
  export function running(): { apps: AppInfo[]; frontmost?: AppInfo | null };
  export function installed(): AppInfo[];
  export function launch(target: string): AppInfo;
  export function activate(target: string): AppInfo;
  export function quit(target: string): { asked: boolean };"#,
    },
    ModuleSpec {
        specifier: "@gary/audio",
        short_name: "audio",
        kind: ModuleKind::Capability(CapabilityName::Audio),
        summary: "CoreAudio output/input volume, mute, and default device selection.",
        exports: &["setDefaultDevice", "setMuted", "setVolume", "snapshot"],
        dts_body: r#"  export type AudioScope = "output" | "input";
  export function snapshot(): Record<string, any>;
  export function setVolume(level: number, scope?: AudioScope): boolean;
  export function setMuted(muted: boolean, scope?: AudioScope): boolean;
  export function setDefaultDevice(deviceId: string, scope?: AudioScope): boolean;"#,
    },
    ModuleSpec {
        specifier: "@gary/bluetooth",
        short_name: "bluetooth",
        kind: ModuleKind::Capability(CapabilityName::Bluetooth),
        summary: "Bluetooth radio state, paired devices, and power toggle.",
        exports: &["setPower", "snapshot"],
        dts_body: r#"  export function snapshot(): Record<string, any>;
  export function setPower(on: boolean): boolean;"#,
    },
    ModuleSpec {
        specifier: "@gary/brightness",
        short_name: "brightness",
        kind: ModuleKind::Capability(CapabilityName::Brightness),
        summary: "Display brightness get/set and snapshot.",
        exports: &["get", "set", "snapshot"],
        dts_body: r#"  export function get(displayId?: string): number;
  export function set(level: number, displayId?: string): boolean;
  export function snapshot(): Record<string, any>;"#,
    },
    ModuleSpec {
        specifier: "@gary/calendar",
        short_name: "calendar",
        kind: ModuleKind::Capability(CapabilityName::Calendar),
        summary: "EventKit calendars and events query.",
        exports: &["calendars", "events", "snapshot"],
        dts_body: r#"  export function snapshot(): Record<string, any>;
  export function calendars(): Array<Record<string, any>>;
  export function events(startMs: number, endMs: number): Array<Record<string, any>>;"#,
    },
    ModuleSpec {
        specifier: "@gary/clipboard",
        short_name: "clipboard",
        kind: ModuleKind::Capability(CapabilityName::Clipboard),
        summary: "System pasteboard text read/write and snapshot.",
        exports: &["readText", "snapshot", "writeText"],
        dts_body: r#"  export function readText(): string | null;
  export function writeText(text: string): boolean;
  export function snapshot(): Record<string, any>;"#,
    },
    ModuleSpec {
        specifier: "@gary/colorpicker",
        short_name: "colorpicker",
        kind: ModuleKind::Capability(CapabilityName::ColorPicker),
        summary: "Interactive macOS NSColorSampler eyedropper.",
        exports: &["pick"],
        dts_body: r#"  export function pick(): string | null;"#,
    },
    ModuleSpec {
        specifier: "@gary/dock",
        short_name: "dock",
        kind: ModuleKind::Capability(CapabilityName::Dock),
        summary: "Dock autohide control and screen-edge reservation claims.",
        exports: &["hide", "release", "reserve", "show", "state"],
        dts_body: r#"  export type DockEdge = "bottom" | "left" | "right";
  export function reserve(edge?: DockEdge, size?: number): void;
  export function release(): void;
  export function hide(): boolean;
  export function show(): boolean;
  export function state(): Record<string, any>;"#,
    },
    ModuleSpec {
        specifier: "@gary/exec",
        short_name: "exec",
        kind: ModuleKind::Capability(CapabilityName::Exec),
        summary: "One-shot exec() and streaming spawn() subprocesses with automatic process-group cleanup.",
        exports: &["exec", "spawn"],
        dts_body: r#"  export interface ExecOptions {
    stdin?: string;
    timeoutMs?: number;
  }
  export interface ExecResult {
    status: number;
    stdout: string;
    stderr: string;
  }
  export interface SpawnOptions {
    cwd?: string;
    env?: Record<string, string>;
  }
  export interface SpawnPollResult {
    stdout: string[];
    stderr: string[];
    exited: boolean;
    status: number | null;
  }
  export interface SpawnHandle {
    id: number;
    write(text: string): boolean;
    closeStdin(): void;
    poll(): SpawnPollResult;
    wait(timeoutMs?: number): SpawnPollResult;
    kill(): void;
  }
  export function exec(argv: string[], opts?: ExecOptions): ExecResult;
  export function spawn(argv: string[], opts?: SpawnOptions): SpawnHandle;"#,
    },
    ModuleSpec {
        specifier: "@gary/files",
        short_name: "files",
        kind: ModuleKind::Capability(CapabilityName::Files),
        summary: "Sandboxed relative file read/write/exists/list under Gary's config root.",
        exports: &["exists", "list", "readText", "writeText"],
        dts_body: r#"  export function readText(relPath: string): string;
  export function writeText(relPath: string, text: string): boolean;
  export function exists(relPath: string): boolean;
  export function list(relDir?: string): string[];"#,
    },
    ModuleSpec {
        specifier: "@gary/hotkeys",
        short_name: "hotkeys",
        kind: ModuleKind::Capability(CapabilityName::Hotkeys),
        summary: "Dynamic global hotkey registration (delivered to export function onHotkey).",
        exports: &["register", "unregister"],
        dts_body: r#"  export function register(id: string, accelerator: string): void;
  export function unregister(id: string): void;"#,
    },
    ModuleSpec {
        specifier: "@gary/hyperkey",
        short_name: "hyperkey",
        kind: ModuleKind::Capability(CapabilityName::HyperKey),
        summary: "Caps Lock to Hyper Key remapping and tap-key configuration.",
        exports: &["start", "stop"],
        dts_body: r#"  export interface HyperKeyOptions {
    shift?: boolean;
    tap?: string | null;
    tapThresholdMs?: number;
  }
  export function start(opts?: HyperKeyOptions): void;
  export function stop(): void;"#,
    },
    ModuleSpec {
        specifier: "@gary/menubar",
        short_name: "menubar",
        kind: ModuleKind::Capability(CapabilityName::MenuBar),
        summary: "Coordinated claim/release of the native macOS menu bar hide state.",
        exports: &["hide", "restore", "show"],
        dts_body: r#"  export function hide(): void;
  export function show(): void;
  export function restore(): void;"#,
    },
    ModuleSpec {
        specifier: "@gary/network",
        short_name: "network",
        kind: ModuleKind::Capability(CapabilityName::Network),
        summary: "HTTP/HTTPS fetch helper.",
        exports: &["fetch"],
        dts_body: r#"  export interface FetchOptions {
    method?: string;
    headers?: Record<string, string>;
    body?: string;
  }
  export interface FetchResponse {
    status: number;
    text: string;
  }
  export function fetch(url: string, opts?: FetchOptions): FetchResponse;"#,
    },
    ModuleSpec {
        specifier: "@gary/notifications",
        short_name: "notifications",
        kind: ModuleKind::Capability(CapabilityName::Notifications),
        summary: "Post macOS user notifications.",
        exports: &["post"],
        dts_body: r#"  export interface NotificationPost {
    title: string;
    subtitle?: string;
    body?: string;
    sound?: boolean;
  }
  export function post(req: string | NotificationPost, body?: string): void;"#,
    },
    ModuleSpec {
        specifier: "@gary/notify",
        short_name: "notify",
        kind: ModuleKind::Capability(CapabilityName::Notify),
        summary: "Alias for @gary/notifications.",
        exports: &["post"],
        dts_body: r#"  export interface NotificationPost {
    title: string;
    subtitle?: string;
    body?: string;
    sound?: boolean;
  }
  export function post(req: string | NotificationPost, body?: string): void;"#,
    },
    ModuleSpec {
        specifier: "@gary/nowplaying",
        short_name: "nowplaying",
        kind: ModuleKind::Capability(CapabilityName::NowPlaying),
        summary: "System media metadata and playback controls.",
        exports: &[
            "command", "get", "next", "pause", "play", "previous", "seek", "toggle",
        ],
        dts_body: r#"  export type MediaCommand = "play" | "pause" | "toggle" | "next" | "previous";
  export function get(): Record<string, any>;
  export function command(cmd: MediaCommand): boolean;
  export function play(): boolean;
  export function pause(): boolean;
  export function toggle(): boolean;
  export function next(): boolean;
  export function previous(): boolean;
  export function seek(seconds: number): boolean;"#,
    },
    ModuleSpec {
        specifier: "@gary/paste",
        short_name: "paste",
        kind: ModuleKind::Capability(CapabilityName::Paste),
        summary: "Paste current clipboard contents into the frontmost app.",
        exports: &["paste"],
        dts_body: r#"  export function paste(): Record<string, any>;"#,
    },
    ModuleSpec {
        specifier: "@gary/permissions",
        short_name: "permissions",
        kind: ModuleKind::Capability(CapabilityName::Permissions),
        summary: "Inspect and request Gary's macOS TCC permissions.",
        exports: &["check", "openSettings", "request", "requestAll", "status"],
        dts_body: r#"  export type PermissionState = "granted" | "denied" | "notDetermined" | "unavailable";
  export function status(): Record<string, any>;
  export function check(permission: string): PermissionState;
  export function request(permission: string): PermissionState;
  export function requestAll(): Record<string, any>;
  export function openSettings(permission?: string): boolean;"#,
    },
    ModuleSpec {
        specifier: "@gary/power",
        short_name: "power",
        kind: ModuleKind::Capability(CapabilityName::Power),
        summary: "System sleep/lock/restart/shutdown/logout and stay-awake assertions.",
        exports: &[
            "lock",
            "logOut",
            "restart",
            "shutDown",
            "sleep",
            "stayAwake",
        ],
        dts_body: r#"  export type AwakeMode = "off" | "system" | "display";
  export function sleep(): void;
  export function lock(): void;
  export function restart(): void;
  export function shutDown(): void;
  export function logOut(): void;
  export function stayAwake(mode: AwakeMode): void;"#,
    },
    ModuleSpec {
        specifier: "@gary/screen",
        short_name: "screen",
        kind: ModuleKind::Capability(CapabilityName::Screen),
        summary: "Summon/hide plugin surfaces and query display geometry.",
        exports: &["displays", "hide", "summon"],
        dts_body: r#"  export function summon(surfaceAddress: string): void;
  export function hide(surfaceAddress: string): void;
  export function displays(): Array<Record<string, any>>;"#,
    },
    ModuleSpec {
        specifier: "@gary/toast",
        short_name: "toast",
        kind: ModuleKind::Capability(CapabilityName::Toast),
        summary: "Show ephemeral Gary HUD toast notifications.",
        exports: &["show"],
        dts_body: r#"  export type ToastLevel = "info" | "success" | "warn" | "error";
  export function show(title: string, body?: string, level?: ToastLevel, durationMs?: number): void;"#,
    },
    ModuleSpec {
        specifier: "@gary/tray",
        short_name: "tray",
        kind: ModuleKind::Capability(CapabilityName::Tray),
        summary: "Third-party macOS menu bar tray items snapshot and synthetic press.",
        exports: &["press", "snapshot"],
        dts_body: r#"  export interface TrayPressOptions {
    button?: "left" | "right";
    modifiers?: string[];
  }
  export function snapshot(): Record<string, any>;
  export function press(id: string, opts?: TrayPressOptions): { id: string; opened: boolean };"#,
    },
    ModuleSpec {
        specifier: "@gary/vision",
        short_name: "vision",
        kind: ModuleKind::Capability(CapabilityName::Vision),
        summary: "Apple Vision OCR text and QR/barcode scanning on image files.",
        exports: &["readCodes", "readText"],
        dts_body: r#"  export function readText(imagePath: string): string;
  export function readCodes(imagePath: string): Array<Record<string, any>>;"#,
    },
    ModuleSpec {
        specifier: "@gary/wallpaper",
        short_name: "wallpaper",
        kind: ModuleKind::Capability(CapabilityName::Wallpaper),
        summary: "Read or set desktop wallpaper paths per display.",
        exports: &["get", "set"],
        dts_body: r#"  export function get(): Record<string, any>;
  export function set(imagePath: string, displayId?: string): Record<string, any>;"#,
    },
    ModuleSpec {
        specifier: "@gary/wifi",
        short_name: "wifi",
        kind: ModuleKind::Capability(CapabilityName::WiFi),
        summary: "Current Wi-Fi interface and network snapshot.",
        exports: &["info"],
        dts_body: r#"  export function info(): Record<string, any>;"#,
    },
];

/// Returns all module specifications in deterministic order.
#[must_use]
pub const fn module_specs() -> &'static [ModuleSpec] {
    MODULE_SPECS
}

/// Looks up a module specification by `@gary/<name>` or `<name>`.
#[must_use]
pub fn find_module_spec(name: &str) -> Option<&'static ModuleSpec> {
    let trimmed = name.trim();
    let short = trimmed.strip_prefix("@gary/").unwrap_or(trimmed);
    MODULE_SPECS
        .iter()
        .find(|m| m.specifier == trimmed || m.short_name == short)
}

const RUNTIME_PREAMBLE_DTS: &str = r#"// Auto-generated from the installed `gary` binary. Do not commit into plugin folders.

declare function require(specifier: string): any;

declare function setTimeout(cb: () => void, ms?: number): number;
declare function clearTimeout(id: number): void;
declare function setInterval(cb: () => void, ms?: number): number;
declare function clearInterval(id: number): void;

declare namespace task {
  function spawn<T>(fn: () => T | Promise<T>): any;
  function defer(fn: () => void): any;
  function delay(seconds: number, fn: () => void): any;
  function wait(seconds: number): Promise<void>;
  function cancel(handle: any): void;
}

declare namespace JSX {
  type Element = any;
  type Child = Element | string | number | boolean | null | undefined | Child[];

  interface BaseProps {
    key?: string;
    children?: Child;
    w?: number | string;
    h?: number | string;
    minW?: number;
    minH?: number;
    maxW?: number;
    maxH?: number;
    grow?: number | boolean;
    shrink?: number | boolean;
    pad?: number;
    px?: number;
    py?: number;
    pt?: number;
    pr?: number;
    pb?: number;
    pl?: number;
    m?: number;
    mx?: number;
    my?: number;
    mt?: number;
    mr?: number;
    mb?: number;
    ml?: number;
    gap?: number;
    align?: string;
    justify?: string;
    center?: boolean;
    wrap?: boolean;
    opacity?: number;
    fill?: string | number;
    hover?: string | number;
    press?: string | number;
    border?: string | number;
    borderWidth?: number;
    outline?: string | number;
    outlineWidth?: number;
    radius?: number;
    corners?: [number, number, number, number];
    clip?: boolean | string | number;
    scrollY?: boolean;
    scrollX?: boolean;
    stickBottom?: boolean;
    role?: string;
    label?: string;
    help?: string;
    selected?: boolean;
    focusable?: boolean;
    disabled?: boolean;
    cursor?: string;
    color?: string | number;
    size?: number;
    weight?: string | number;
    lineHeight?: number;
    tracking?: number;
    mono?: boolean;
    tabular?: boolean;
    noWrap?: boolean;
    truncate?: boolean;
    selectable?: boolean;
    textAlign?: string;
    maxLines?: number;
    fadeOut?: boolean;
    onPress?: () => void;
    onHover?: (hovered: boolean) => void;
    onMiddlePress?: () => void;
    onDrag?: (ev: any) => void;
    onScroll?: (ev: any) => void;
    [prop: string]: any;
  }

  interface SfSymbolProps extends BaseProps {
    name: string;
    size?: number;
  }

  interface MaterialProps extends BaseProps {
    kind?: "glass" | "sidebar" | "popover" | "blur" | "backdrop";
    radius?: number;
  }

  interface DividerProps extends BaseProps {
    vertical?: boolean;
    thickness?: number;
  }

  interface IntrinsicElements {
    row: BaseProps;
    col: BaseProps;
    box: BaseProps;
    spacer: BaseProps;
    text: BaseProps;
    rich: BaseProps;
    virtualList: BaseProps & {
      count: number;
      estimatedRowHeight: number;
      renderRow: (index: number) => Element;
      version?: number;
      rowKey?: (index: number) => string;
    };
    "sf-symbol": SfSymbolProps;
    material: MaterialProps;
    divider: DividerProps;
  }
}

declare module "@rune/ui" {
  export function row(props?: JSX.BaseProps, children?: JSX.Child): JSX.Element;
  export function col(props?: JSX.BaseProps, children?: JSX.Child): JSX.Element;
  export function box(props?: JSX.BaseProps, children?: JSX.Child): JSX.Element;
  export function spacer(props?: JSX.BaseProps): JSX.Element;
  export function text(propsOrText?: JSX.BaseProps | string, children?: JSX.Child): JSX.Element;
  export function rich(props?: JSX.BaseProps, children?: JSX.Child): JSX.Element;
  export function virtualList(props: JSX.IntrinsicElements["virtualList"]): JSX.Element;
  export function hex(value: string): number;
  export const [key: string]: any;
}
"#;

const MANIFEST_DOC: &str = r#"# manifest.json (schemaVersion: 2)

Required fields:
  schemaVersion : 2
  id            : "<namespace>.<name>" (lowercase ASCII, digits, hyphens; "gary." reserved)
  kinds         : non-empty array of "bar-widget" | "bar" | "panel" | "overlay" | "menu" | "service"
  entryPoints   : { [kind]: "<relative .ts|.tsx|.js|.jsx path>" }

Optional fields:
  name            : display name string
  uses            : string[] or { [kind]: string[] } — capability host modules (@gary/<cap>)
  subscribes      : string[] or { [kind]: string[] } — StateHub topics
  surfaces        : { [panel|overlay|menu]: string[] } — named surfaces (export function <name>(view))
  hotkeys         : { [id]: "cmd+shift+k" } — global accelerators (delivered to export function onHotkey)
  mediakeys       : ("play-pause" | "next" | "previous" | "volume-up" | "volume-down" | "mute")[]
  keepLoaded      : ("panel" | "overlay" | "menu")[]
  defaultSettings : { [key]: any }

Plugin exports:
  export function render(view)          // primary view (bar-widget, bar, or surface "main")
  export function <surfaceName>(view)   // named surface listed in manifest.surfaces
  export function saveHotState()        // optional state preserved across hot reloads
  export function loadHotState(state)   // optional state restored after hot reload
  export function onHotkey(hotkey)      // global hotkey callback
  export function <anyMethod>(...args)  // callable via `gary call <plugin> <anyMethod> ...`
"#;

/// Emits a complete ambient TypeScript `.d.ts` file.
///
/// When `allowed_uses` is `Some`, only core modules plus capabilities in `allowed_uses` are
/// declared, so TypeScript flags undeclared `@gary/<cap>` imports during `gary plugin check`.
#[must_use]
pub fn emit_dts(allowed_uses: Option<&BTreeSet<CapabilityName>>) -> String {
    let mut out = String::from(RUNTIME_PREAMBLE_DTS);
    for spec in MODULE_SPECS {
        let include = match (spec.kind, allowed_uses) {
            (ModuleKind::Core, _) | (ModuleKind::Capability(_), None) => true,
            (ModuleKind::Capability(cap), Some(allowed)) => allowed.contains(&cap),
        };
        if !include {
            continue;
        }
        out.push_str(&format!(
            "\ndeclare module \"{}\" {{\n{}\n}}\n",
            spec.specifier, spec.dts_body
        ));
    }
    out
}

/// Renders a human- and agent-readable API reference directly from the compiled binary.
pub fn render_api_doc(filter: Option<&str>) -> Result<String, String> {
    let Some(raw) = filter.map(str::trim).filter(|s| !s.is_empty()) else {
        let mut out =
            String::from("Gary v2 Plugin API (use `gary plugin api <name>` for signatures)\n\n");
        out.push_str("Topics: manifest, jsx, core, topics, all, dts\n\n");
        out.push_str("Core modules (always available):\n");
        for spec in MODULE_SPECS
            .iter()
            .filter(|m| matches!(m.kind, ModuleKind::Core))
        {
            out.push_str(&format!("  {:<22} {}\n", spec.specifier, spec.summary));
        }
        out.push_str("\nCapability modules (declare in manifest.uses):\n");
        for spec in MODULE_SPECS
            .iter()
            .filter(|m| matches!(m.kind, ModuleKind::Capability(_)))
        {
            out.push_str(&format!("  {:<22} {}\n", spec.specifier, spec.summary));
        }
        return Ok(out);
    };

    match raw {
        "dts" => Ok(emit_dts(None)),
        "manifest" => Ok(MANIFEST_DOC.to_owned()),
        "jsx" => Ok(RUNTIME_PREAMBLE_DTS.to_owned()),
        "core" => {
            let mut out = String::new();
            for spec in MODULE_SPECS
                .iter()
                .filter(|m| matches!(m.kind, ModuleKind::Core))
            {
                out.push_str(&format!(
                    "// {}\ndeclare module \"{}\" {{\n{}\n}}\n\n",
                    spec.summary, spec.specifier, spec.dts_body
                ));
            }
            Ok(out)
        }
        "topics" => {
            let mut out =
                String::from("Built-in StateHub topics (declare in manifest.subscribes):\n");
            for cap in CapabilityName::ALL {
                if cap.has_topic() {
                    out.push_str(&format!("  {}\n", cap.as_str()));
                }
            }
            out.push_str(
                "\nPlugins may also subscribe to another plugin's ID (\"<ns>.<name>\").\n",
            );
            Ok(out)
        }
        "all" => {
            let mut out = String::from(MANIFEST_DOC);
            out.push('\n');
            out.push_str(&emit_dts(None));
            Ok(out)
        }
        other => {
            if let Some(spec) = find_module_spec(other) {
                Ok(format!(
                    "// {}\ndeclare module \"{}\" {{\n{}\n}}\n",
                    spec.summary, spec.specifier, spec.dts_body
                ))
            } else {
                Err(format!(
                    "unknown API topic \"{other}\" (try: manifest, jsx, core, topics, all, dts, or a capability name like audio, exec, storage)"
                ))
            }
        }
    }
}
