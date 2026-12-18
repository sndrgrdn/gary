//! Registry implementing [`gary_script::CapabilityBinder`] for all 32 Gary capabilities.
//!
//! Talks exclusively to Gary's pure [`Platform`] mapper and dedicated [`PermissionsPort`]—zero
//! macOS imports or `#[cfg(target_os = "macos")]` branches exist in this crate.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use gary_script::CapabilityBinder;
use gary_types::{
    CapabilityName, DisplayId, DockEdge, Hotkey, HyperKeySpec, KeyName, Modifiers, Permission,
    PermissionState, Platform, SlotKey, SurfaceAddress,
};
use rune_psychoscript::{Data, Host, JsResult, Val};

use crate::commands::{CapCommand, ToastLevel};
use crate::extra_caps;

/// Metadata summary describing one capability in Gary's 32-capability catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityInfo {
    pub name: CapabilityName,
    pub module_specifier: String,
    pub has_host_service: bool,
    pub has_topic: bool,
}

/// Central capability binder shared across plugin VMs in a shell instance.
pub struct CapabilityRegistry {
    platform: Arc<dyn Platform>,
    files_root: PathBuf,
    commands: Arc<Mutex<Vec<CapCommand>>>,
}

impl CapabilityRegistry {
    #[must_use]
    pub fn new(platform: Arc<dyn Platform>, files_root: impl Into<PathBuf>) -> Self {
        Self {
            platform,
            files_root: files_root.into(),
            commands: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Returns metadata for all 32 Gary capabilities in deterministic order.
    #[must_use]
    pub fn catalog() -> Vec<CapabilityInfo> {
        CapabilityName::ALL
            .into_iter()
            .map(|name| CapabilityInfo {
                name,
                module_specifier: format!("@gary/{}", name.as_str()),
                has_host_service: name.has_host_service(),
                has_topic: name.has_topic(),
            })
            .collect()
    }

    /// Drains all queued capability commands into `out`, reusing its allocation.
    pub fn drain_commands_into(&self, out: &mut Vec<CapCommand>) {
        out.clear();
        if let Ok(mut q) = self.commands.lock() {
            out.append(&mut q);
        }
    }

    /// Drains all host commands queued by plugin VMs since the last drain.
    #[must_use]
    pub fn drain_commands(&self) -> Vec<CapCommand> {
        let mut out = Vec::new();
        self.drain_commands_into(&mut out);
        out
    }

    fn bind_menubar(&self, slot: &SlotKey, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(3);
        let q1 = Arc::clone(&self.commands);
        let s1 = slot.clone();
        let hide = host.ctx().new_local_fn("hide", move |_ctx, _args| {
            if let Ok(mut q) = q1.lock() {
                q.push(CapCommand::ClaimMenuBarHide { owner: s1.clone() });
            }
            Ok(Val::UNDEFINED)
        });
        let q2 = Arc::clone(&self.commands);
        let s2 = slot.clone();
        let show = host.ctx().new_local_fn("show", move |_ctx, _args| {
            if let Ok(mut q) = q2.lock() {
                q.push(CapCommand::ReleaseMenuBarHide { owner: s2.clone() });
            }
            Ok(Val::UNDEFINED)
        });
        let q3 = Arc::clone(&self.commands);
        let s3 = slot.clone();
        let restore = host.ctx().new_local_fn("restore", move |_ctx, _args| {
            if let Ok(mut q) = q3.lock() {
                q.push(CapCommand::ReleaseMenuBarHide { owner: s3.clone() });
            }
            Ok(Val::UNDEFINED)
        });
        host.ctx().obj_set_str(obj, "hide", hide);
        host.ctx().obj_set_str(obj, "show", show);
        host.ctx().obj_set_str(obj, "restore", restore);
        host.register_module("@gary/menubar", obj);
        Ok(())
    }

    fn bind_dock(&self, slot: &SlotKey, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(5);
        let q1 = Arc::clone(&self.commands);
        let s1 = slot.clone();
        let reserve = host.ctx().new_local_fn("reserve", move |ctx, args| {
            let raw_edge = ctx
                .as_str(args.get(0))
                .unwrap_or_else(|| "bottom".to_owned());
            let Some(edge) = DockEdge::parse(&raw_edge) else {
                return Err(ctx.error(&format!(
                    "invalid dock edge \"{raw_edge}\" (expected bottom, left, or right)"
                )));
            };
            let size = Data::from_val(ctx, args.get(1)).as_f64().unwrap_or(48.0);
            if !size.is_finite() || size <= 0.0 {
                return Err(ctx.error("dock reserve size must be a positive finite number"));
            }
            if let Ok(mut q) = q1.lock() {
                q.push(CapCommand::ClaimDockReserve {
                    owner: s1.clone(),
                    edge,
                    size,
                });
            }
            Ok(Val::UNDEFINED)
        });
        let q2 = Arc::clone(&self.commands);
        let s2 = slot.clone();
        let release = host.ctx().new_local_fn("release", move |_ctx, _args| {
            if let Ok(mut q) = q2.lock() {
                q.push(CapCommand::ReleaseDockReserve { owner: s2.clone() });
            }
            Ok(Val::UNDEFINED)
        });
        let p_hide = Arc::clone(&self.platform);
        let hide = host.ctx().new_local_fn("hide", move |_ctx, _args| {
            Ok(Val::from(p_hide.set_dock_autohide(true)))
        });
        let p_show = Arc::clone(&self.platform);
        let show = host.ctx().new_local_fn("show", move |_ctx, _args| {
            Ok(Val::from(p_show.set_dock_autohide(false)))
        });
        let p_state = Arc::clone(&self.platform);
        let state = host.ctx().new_local_fn("state", move |ctx, _args| {
            let val =
                serde_json::to_value(p_state.dock_snapshot()).unwrap_or(serde_json::Value::Null);
            Ok(Data::from_json(&val).to_val(ctx))
        });
        host.ctx().obj_set_str(obj, "reserve", reserve);
        host.ctx().obj_set_str(obj, "release", release);
        host.ctx().obj_set_str(obj, "hide", hide);
        host.ctx().obj_set_str(obj, "show", show);
        host.ctx().obj_set_str(obj, "state", state);
        host.register_module("@gary/dock", obj);
        Ok(())
    }

    fn bind_toast(&self, slot: &SlotKey, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(1);
        let q1 = Arc::clone(&self.commands);
        let s1 = slot.clone();
        let show = host.ctx().new_local_fn("show", move |ctx, args| {
            let title = ctx.as_str(args.get(0)).unwrap_or_default();
            let body = ctx.as_str(args.get(1));
            let level = match ctx.as_str(args.get(2)).as_deref() {
                Some("success") => ToastLevel::Success,
                Some("warn") => ToastLevel::Warn,
                Some("error") => ToastLevel::Error,
                _ => ToastLevel::Info,
            };
            let duration_ms = Data::from_val(ctx, args.get(3))
                .as_i64()
                .map_or(3_000, |v| v.clamp(200, 30_000) as u64);
            if let Ok(mut q) = q1.lock() {
                q.push(CapCommand::ShowToast {
                    owner: s1.clone(),
                    title,
                    body,
                    level,
                    duration_ms,
                });
            }
            Ok(Val::UNDEFINED)
        });
        host.ctx().obj_set_str(obj, "show", show);
        host.register_module("@gary/toast", obj);
        Ok(())
    }

    fn bind_clipboard(&self, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(3);
        let p_read = Arc::clone(&self.platform);
        let read = host.ctx().new_local_fn("readText", move |ctx, _args| {
            match p_read.read_clipboard_text() {
                Some(s) => Ok(ctx.new_str(&s)),
                None => Ok(Val::NULL),
            }
        });
        let p_write = Arc::clone(&self.platform);
        let write = host.ctx().new_local_fn("writeText", move |ctx, args| {
            let text = ctx.as_str(args.get(0)).unwrap_or_default();
            Ok(Val::from(p_write.write_clipboard_text(&text)))
        });
        let p_snap = Arc::clone(&self.platform);
        let snap = host.ctx().new_local_fn("snapshot", move |ctx, _args| {
            let val = serde_json::to_value(p_snap.clipboard_snapshot())
                .unwrap_or(serde_json::Value::Null);
            Ok(Data::from_json(&val).to_val(ctx))
        });
        host.ctx().obj_set_str(obj, "readText", read);
        host.ctx().obj_set_str(obj, "writeText", write);
        host.ctx().obj_set_str(obj, "snapshot", snap);
        host.register_module("@gary/clipboard", obj);
        Ok(())
    }

    fn bind_brightness(&self, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(3);
        let p_get = Arc::clone(&self.platform);
        let get = host.ctx().new_local_fn("get", move |ctx, args| {
            let display = ctx
                .as_str(args.get(0))
                .and_then(|s| DisplayId::parse(s).ok());
            let val = f64::from(p_get.get_brightness(display.as_ref()).unwrap_or(0.5));
            Ok(Data::from(val).to_val(ctx))
        });
        let p_set = Arc::clone(&self.platform);
        let set = host.ctx().new_local_fn("set", move |ctx, args| {
            let level = Data::from_val(ctx, args.get(0))
                .as_f64()
                .unwrap_or(0.5)
                .clamp(0.0, 1.0) as f32;
            let display = ctx
                .as_str(args.get(1))
                .and_then(|s| DisplayId::parse(s).ok());
            Ok(Val::from(p_set.set_brightness(display.as_ref(), level)))
        });
        let p_snap = Arc::clone(&self.platform);
        let snap = host.ctx().new_local_fn("snapshot", move |ctx, _args| {
            let val = serde_json::to_value(p_snap.brightness_snapshot())
                .unwrap_or(serde_json::Value::Null);
            Ok(Data::from_json(&val).to_val(ctx))
        });
        host.ctx().obj_set_str(obj, "get", get);
        host.ctx().obj_set_str(obj, "set", set);
        host.ctx().obj_set_str(obj, "snapshot", snap);
        host.register_module("@gary/brightness", obj);
        Ok(())
    }

    fn bind_files(&self, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(4);
        let root_r = self.files_root.clone();
        let read = host.ctx().new_local_fn("readText", move |ctx, args| {
            let Some(rel) = ctx.as_str(args.get(0)) else {
                return Err(ctx.type_error("files.readText expects a relative path string"));
            };
            let Some(target) = safe_join(&root_r, &rel) else {
                return Err(ctx.error("path escapes sandbox root"));
            };
            match fs::read_to_string(&target) {
                Ok(text) => Ok(ctx.new_str(&text)),
                Err(e) => Err(ctx.error(&format!("read failed: {e}"))),
            }
        });
        let root_w = self.files_root.clone();
        let write = host.ctx().new_local_fn("writeText", move |ctx, args| {
            let Some(rel) = ctx.as_str(args.get(0)) else {
                return Err(ctx.type_error("files.writeText expects a relative path string"));
            };
            let text = ctx.as_str(args.get(1)).unwrap_or_default();
            let Some(target) = safe_join(&root_w, &rel) else {
                return Err(ctx.error("path escapes sandbox root"));
            };
            if let Some(parent) = target.parent()
                && let Err(e) = fs::create_dir_all(parent)
            {
                return Err(ctx.error(&format!("mkdir failed: {e}")));
            }
            match fs::write(&target, text) {
                Ok(()) => Ok(Val::from(true)),
                Err(e) => Err(ctx.error(&format!("write failed: {e}"))),
            }
        });
        let root_e = self.files_root.clone();
        let exists = host.ctx().new_local_fn("exists", move |ctx, args| {
            let Some(rel) = ctx.as_str(args.get(0)) else {
                return Ok(Val::from(false));
            };
            Ok(Val::from(
                safe_join(&root_e, &rel).is_some_and(|p| p.exists()),
            ))
        });
        let root_l = self.files_root.clone();
        let list = host.ctx().new_local_fn("list", move |ctx, args| {
            let target = match ctx.as_str(args.get(0)) {
                Some(rel) if !rel.is_empty() => match safe_join(&root_l, &rel) {
                    Some(p) => p,
                    None => return Err(ctx.error("path escapes sandbox root")),
                },
                _ => root_l.clone(),
            };
            let mut names = Vec::new();
            if let Ok(rd) = fs::read_dir(&target) {
                for entry in rd.flatten() {
                    if let Some(n) = entry.file_name().to_str() {
                        names.push(n.to_owned());
                    }
                }
            }
            names.sort();
            let val = serde_json::to_value(names).unwrap_or(serde_json::Value::Null);
            Ok(Data::from_json(&val).to_val(ctx))
        });
        host.ctx().obj_set_str(obj, "readText", read);
        host.ctx().obj_set_str(obj, "writeText", write);
        host.ctx().obj_set_str(obj, "exists", exists);
        host.ctx().obj_set_str(obj, "list", list);
        host.register_module("@gary/files", obj);
        Ok(())
    }

    fn bind_permissions(&self, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(5);

        let p1 = Arc::clone(&self.platform);
        let status = host.ctx().new_local_fn("status", move |ctx, _args| {
            let report = p1.permissions().check_all();
            let val = serde_json::to_value(report).unwrap_or(serde_json::Value::Null);
            Ok(Data::from_json(&val).to_val(ctx))
        });

        let p2 = Arc::clone(&self.platform);
        let check = host.ctx().new_local_fn("check", move |ctx, args| {
            let Some(raw) = ctx.as_str(args.get(0)) else {
                return Err(ctx.type_error("permissions.check expects a permission name"));
            };
            let Ok(perm) = Permission::parse(&raw) else {
                return Err(ctx.error(&format!("unknown permission {raw}")));
            };
            Ok(ctx.new_str(permission_state_str(p2.permissions().check(perm))))
        });

        let p3 = Arc::clone(&self.platform);
        let request = host.ctx().new_local_fn("request", move |ctx, args| {
            let Some(raw) = ctx.as_str(args.get(0)) else {
                return Err(ctx.type_error("permissions.request expects a permission name"));
            };
            let Ok(perm) = Permission::parse(&raw) else {
                return Err(ctx.error(&format!("unknown permission {raw}")));
            };
            Ok(ctx.new_str(permission_state_str(p3.permissions().request(perm))))
        });

        let p4 = Arc::clone(&self.platform);
        let request_all = host.ctx().new_local_fn("requestAll", move |ctx, _args| {
            let report = p4.permissions().request_all();
            let val = serde_json::to_value(report).unwrap_or(serde_json::Value::Null);
            Ok(Data::from_json(&val).to_val(ctx))
        });

        let p5 = Arc::clone(&self.platform);
        let open_settings = host.ctx().new_local_fn("openSettings", move |ctx, args| {
            let perm = match ctx.as_str(args.get(0)) {
                Some(raw) => match Permission::parse(&raw) {
                    Ok(p) => Some(p),
                    Err(_) => return Err(ctx.error(&format!("unknown permission {raw}"))),
                },
                None => None,
            };
            Ok(Val::from(p5.permissions().open_settings(perm)))
        });

        host.ctx().obj_set_str(obj, "status", status);
        host.ctx().obj_set_str(obj, "check", check);
        host.ctx().obj_set_str(obj, "request", request);
        host.ctx().obj_set_str(obj, "requestAll", request_all);
        host.ctx().obj_set_str(obj, "openSettings", open_settings);
        host.register_module("@gary/permissions", obj);
        Ok(())
    }

    fn bind_screen(&self, slot: &SlotKey, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(4);
        let name_val = host.ctx().new_str("screen");
        let q1 = Arc::clone(&self.commands);
        let s1 = slot.clone();
        let summon = host.ctx().new_local_fn("summon", move |ctx, args| {
            let raw = ctx.as_str(args.get(0)).unwrap_or_default();
            let Ok(address) = SurfaceAddress::parse(&raw) else {
                return Err(ctx.error(&format!("invalid surface address {raw}")));
            };
            if let Ok(mut q) = q1.lock() {
                q.push(CapCommand::SummonSurface {
                    owner: s1.clone(),
                    address,
                });
            }
            Ok(Val::UNDEFINED)
        });
        let q2 = Arc::clone(&self.commands);
        let s2 = slot.clone();
        let hide = host.ctx().new_local_fn("hide", move |ctx, args| {
            let raw = ctx.as_str(args.get(0)).unwrap_or_default();
            let Ok(address) = SurfaceAddress::parse(&raw) else {
                return Err(ctx.error(&format!("invalid surface address {raw}")));
            };
            if let Ok(mut q) = q2.lock() {
                q.push(CapCommand::HideSurface {
                    owner: s2.clone(),
                    address,
                });
            }
            Ok(Val::UNDEFINED)
        });
        let p_disp = Arc::clone(&self.platform);
        let displays = host.ctx().new_local_fn("displays", move |ctx, _args| {
            let val =
                serde_json::to_value(p_disp.snapshot_displays()).unwrap_or(serde_json::Value::Null);
            Ok(Data::from_json(&val).to_val(ctx))
        });
        host.ctx().obj_set_str(obj, "name", name_val);
        host.ctx().obj_set_str(obj, "summon", summon);
        host.ctx().obj_set_str(obj, "hide", hide);
        host.ctx().obj_set_str(obj, "displays", displays);
        host.register_module("@gary/screen", obj);
        Ok(())
    }

    fn bind_hotkeys(&self, slot: &SlotKey, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(2);
        let q1 = Arc::clone(&self.commands);
        let s1 = slot.clone();
        let register = host.ctx().new_local_fn("register", move |ctx, args| {
            let Some(id) = ctx.as_str(args.get(0)) else {
                return Err(ctx.type_error("hotkeys.register expects (id, accelerator) strings"));
            };
            let Some(accel) = ctx.as_str(args.get(1)) else {
                return Err(ctx.type_error("hotkeys.register expects (id, accelerator) strings"));
            };
            let hotkey = Hotkey::parse(&accel)
                .map_err(|e| ctx.error(&format!("invalid hotkey {accel}: {e}")))?;
            if let Ok(mut q) = q1.lock() {
                q.push(CapCommand::RegisterHotkey {
                    owner: s1.clone(),
                    id,
                    hotkey,
                });
            }
            Ok(Val::UNDEFINED)
        });
        let q2 = Arc::clone(&self.commands);
        let s2 = slot.clone();
        let unregister = host.ctx().new_local_fn("unregister", move |ctx, args| {
            let Some(id) = ctx.as_str(args.get(0)) else {
                return Err(ctx.type_error("hotkeys.unregister expects an id string"));
            };
            if let Ok(mut q) = q2.lock() {
                q.push(CapCommand::UnregisterHotkey {
                    owner: s2.clone(),
                    id,
                });
            }
            Ok(Val::UNDEFINED)
        });
        host.ctx().obj_set_str(obj, "register", register);
        host.ctx().obj_set_str(obj, "unregister", unregister);
        host.register_module("@gary/hotkeys", obj);
        Ok(())
    }

    fn bind_hyperkey(&self, slot: &SlotKey, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(2);
        let q1 = Arc::clone(&self.commands);
        let s1 = slot.clone();
        let start = host.ctx().new_local_fn("start", move |ctx, args| {
            let opts = Data::from_val(ctx, args.get(0)).to_json();
            let mut spec = HyperKeySpec::default();
            if opts.get("shift").and_then(serde_json::Value::as_bool) == Some(true) {
                spec.modifiers = spec.modifiers.union(Modifiers::SHIFT);
            }
            if let Some(tap) = opts.get("tap") {
                if tap.is_null() {
                    spec.tap_key = None;
                } else if let Some(s) = tap.as_str() {
                    spec.tap_key = Some(
                        KeyName::parse(s)
                            .map_err(|e| ctx.error(&format!("invalid hyperkey tap {s}: {e}")))?,
                    );
                }
            }
            if let Some(ms) = opts
                .get("tapThresholdMs")
                .and_then(serde_json::Value::as_u64)
            {
                spec.tap_threshold_ms = ms.clamp(50, 1000);
            }
            if let Ok(mut q) = q1.lock() {
                q.push(CapCommand::SetHyperKey {
                    owner: s1.clone(),
                    spec,
                });
            }
            Ok(Val::UNDEFINED)
        });
        let q2 = Arc::clone(&self.commands);
        let s2 = slot.clone();
        let stop = host.ctx().new_local_fn("stop", move |_ctx, _args| {
            if let Ok(mut q) = q2.lock() {
                q.push(CapCommand::ReleaseHyperKey { owner: s2.clone() });
            }
            Ok(Val::UNDEFINED)
        });
        host.ctx().obj_set_str(obj, "start", start);
        host.ctx().obj_set_str(obj, "stop", stop);
        host.register_module("@gary/hyperkey", obj);
        Ok(())
    }
}

impl CapabilityBinder for CapabilityRegistry {
    fn bind_capability(
        &self,
        cap: CapabilityName,
        slot: &SlotKey,
        host: &mut Host<'_>,
    ) -> JsResult<()> {
        if !cap.has_host_service() {
            return Ok(());
        }
        match cap {
            CapabilityName::Apps => extra_caps::bind_apps(&self.platform, host),
            CapabilityName::Audio => extra_caps::bind_audio(&self.platform, host),
            CapabilityName::Bluetooth => extra_caps::bind_bluetooth(&self.platform, host),
            CapabilityName::Brightness => self.bind_brightness(host),
            CapabilityName::Clipboard => self.bind_clipboard(host),
            CapabilityName::Dock => self.bind_dock(slot, host),
            CapabilityName::Exec => extra_caps::bind_exec(host),
            CapabilityName::Files => self.bind_files(host),
            CapabilityName::MenuBar => self.bind_menubar(slot, host),
            CapabilityName::Network => extra_caps::bind_network(host),
            CapabilityName::Notifications => {
                extra_caps::bind_notify("@gary/notifications", &self.platform, host)
            }
            CapabilityName::Notify => extra_caps::bind_notify("@gary/notify", &self.platform, host),
            CapabilityName::NowPlaying => extra_caps::bind_nowplaying(&self.platform, host),
            CapabilityName::Paste => extra_caps::bind_paste(&self.platform, host),
            CapabilityName::Permissions => self.bind_permissions(host),
            CapabilityName::Power => extra_caps::bind_power(&self.platform, host),
            CapabilityName::Screen => self.bind_screen(slot, host),
            CapabilityName::Toast => self.bind_toast(slot, host),
            CapabilityName::Vision => extra_caps::bind_vision(&self.platform, host),
            CapabilityName::Wallpaper => extra_caps::bind_wallpaper(&self.platform, host),
            CapabilityName::WiFi => extra_caps::bind_wifi(&self.platform, host),
            CapabilityName::Calendar => extra_caps::bind_calendar(&self.platform, host),
            CapabilityName::ColorPicker => extra_caps::bind_colorpicker(&self.platform, host),
            CapabilityName::Hotkeys => self.bind_hotkeys(slot, host),
            CapabilityName::HyperKey => self.bind_hyperkey(slot, host),
            CapabilityName::Tray => extra_caps::bind_tray(&self.platform, host),
            CapabilityName::Battery
            | CapabilityName::Clock
            | CapabilityName::Focus
            | CapabilityName::MediaKeys
            | CapabilityName::Session
            | CapabilityName::System => Ok(()),
        }
    }
}

const fn permission_state_str(state: PermissionState) -> &'static str {
    match state {
        PermissionState::Granted => "granted",
        PermissionState::Denied => "denied",
        PermissionState::NotDetermined => "notDetermined",
        PermissionState::Unavailable => "unavailable",
    }
}

/// Joins a relative path under `root`, rejecting absolute paths, `..` traversal, and any
/// symlink segment that could escape `root`.
fn safe_join(root: &Path, rel: &str) -> Option<PathBuf> {
    if rel.is_empty() || rel.contains('\0') {
        return None;
    }
    let canon_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut cur = canon_root.clone();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(part) => {
                cur.push(part);
                if let Ok(meta) = fs::symlink_metadata(&cur) {
                    if meta.file_type().is_symlink() {
                        return None;
                    }
                    let resolved = fs::canonicalize(&cur).ok()?;
                    if !resolved.starts_with(&canon_root) {
                        return None;
                    }
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(cur)
}
