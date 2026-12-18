//! Bundled built-in schema-v2 Rune+PsychoScript plugins (`gary.clock`, `gary.battery`, `gary.onboarding`).

use gary_config::PluginManifest;
use gary_types::PluginOrigin;

/// One built-in plugin compiled directly from embedded schema-v2 TSX sources.
#[derive(Debug, Clone)]
pub struct BuiltinPlugin {
    pub manifest: PluginManifest,
    pub entry_file: &'static str,
    pub source: &'static str,
}

const CLOCK_MANIFEST: &str = r#"{
  "schemaVersion": 2,
  "id": "gary.clock",
  "name": "Clock",
  "kinds": ["bar-widget"],
  "entryPoints": { "bar-widget": "clock.tsx" },
  "subscribes": ["clock"]
}"#;

const CLOCK_TSX: &str = r#"
const state = require("@gary/state");

let label: string = state.latest("clock")?.text ?? "--:--";

state.signals["clock"].Connect((val: any) => {
  if (val && typeof val.text === "string") {
    label = val.text;
  }
});

export function saveHotState() { return { label }; }
export function loadHotState(s: any) {
  if (s && typeof s.label === "string") label = s.label;
}
export function currentText() { return label; }
export function render(view: any) {
  return (
    <row gap={4} px={6} py={2}>
      <sf-symbol name="clock" size={13} />
      <text>{label}</text>
    </row>
  );
}
"#;

const BATTERY_MANIFEST: &str = r#"{
  "schemaVersion": 2,
  "id": "gary.battery",
  "name": "Battery",
  "kinds": ["bar-widget"],
  "entryPoints": { "bar-widget": "battery.tsx" },
  "subscribes": ["battery"]
}"#;

const BATTERY_TSX: &str = r#"
const state = require("@gary/state");

let percent: number = state.latest("battery")?.percent ?? 100;
let charging: boolean = state.latest("battery")?.charging ?? false;

state.signals["battery"].Connect((val: any) => {
  if (val && typeof val.percent === "number") percent = val.percent;
  if (val && typeof val.charging === "boolean") charging = val.charging;
});

export function saveHotState() { return { percent, charging }; }
export function loadHotState(s: any) {
  if (s && typeof s.percent === "number") percent = s.percent;
  if (s && typeof s.charging === "boolean") charging = s.charging;
}
export function render(view: any) {
  const icon = charging ? "battery.100.bolt" : "battery.100";
  return (
    <row gap={4} px={6} py={2}>
      <sf-symbol name={icon} size={14} />
      <text>{`${Math.round(percent)}%`}</text>
    </row>
  );
}
"#;

const ONBOARDING_MANIFEST: &str = r#"{
  "schemaVersion": 2,
  "id": "gary.onboarding",
  "name": "Permissions",
  "kinds": ["panel"],
  "entryPoints": { "panel": "onboarding.tsx" },
  "uses": ["permissions"],
  "subscribes": ["permissions"]
}"#;

const ONBOARDING_TSX: &str = r#"
const perms = require("@gary/permissions");

export function main(view: any) {
  const st = perms.status();
  const entries = Object.keys(st || {});
  return (
    <col gap={8} pad={14}>
      <text>{"Gary Permissions"}</text>
      <text>{`${entries.length} macOS permissions tracked`}</text>
    </col>
  );
}
"#;

/// Returns all built-in plugins bundled with Gary.
#[must_use]
pub fn builtin_plugins() -> Vec<BuiltinPlugin> {
    let raw = [
        (CLOCK_MANIFEST, "clock.tsx", CLOCK_TSX),
        (BATTERY_MANIFEST, "battery.tsx", BATTERY_TSX),
        (ONBOARDING_MANIFEST, "onboarding.tsx", ONBOARDING_TSX),
    ];
    let mut out = Vec::with_capacity(raw.len());
    for (mf, entry_file, source) in raw {
        if let Ok(manifest) = PluginManifest::parse_json(mf, PluginOrigin::Builtin) {
            out.push(BuiltinPlugin {
                manifest,
                entry_file,
                source,
            });
        }
    }
    out
}
