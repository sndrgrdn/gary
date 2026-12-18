//! Registry implementing [`gary_script::CapabilityBinder`] for all 32 Gary capabilities.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use gary_script::CapabilityBinder;
use gary_types::{CapabilityName, Permission, SlotKey, SurfaceAddress};
use rune_psychoscript::{Data, Host, JsResult, Val};

use crate::commands::{CapCommand, ToastLevel};

/// Controls whether read/write capability calls talk to real macOS APIs or stay purely in-memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilityRuntimeMode {
    /// Hermetic mode used in tests: records commands and never touches real macOS APIs.
    Hermetic,
    /// Production macOS runtime mode.
    LiveMacos,
}

/// Metadata summary describing one capability in Gary's 32-capability catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapabilityInfo {
    pub name: CapabilityName,
    pub module_specifier: String,
    pub has_host_service: bool,
    pub has_topic: bool,
    pub permissions: &'static [Permission],
}

/// Central capability binder shared across plugin VMs in a shell instance.
pub struct CapabilityRegistry {
    mode: CapabilityRuntimeMode,
    files_root: PathBuf,
    commands: Arc<Mutex<Vec<CapCommand>>>,
    clipboard_mock: Arc<Mutex<String>>,
    brightness_mock: Arc<Mutex<f32>>,
}

impl CapabilityRegistry {
    #[must_use]
    pub fn new(mode: CapabilityRuntimeMode, files_root: impl Into<PathBuf>) -> Self {
        Self {
            mode,
            files_root: files_root.into(),
            commands: Arc::new(Mutex::new(Vec::new())),
            clipboard_mock: Arc::new(Mutex::new(String::new())),
            brightness_mock: Arc::new(Mutex::new(0.75)),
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
                permissions: name.permissions(),
            })
            .collect()
    }

    /// Drains all host commands queued by plugin VMs since the last drain.
    #[must_use]
    pub fn drain_commands(&self) -> Vec<CapCommand> {
        self.commands
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    fn bind_menubar(&self, slot: &SlotKey, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(2);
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
        host.ctx().obj_set_str(obj, "hide", hide);
        host.ctx().obj_set_str(obj, "show", show);
        host.register_module("@gary/menubar", obj);
        Ok(())
    }

    fn bind_dock(&self, slot: &SlotKey, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(2);
        let q1 = Arc::clone(&self.commands);
        let s1 = slot.clone();
        let reserve = host.ctx().new_local_fn("reserve", move |ctx, args| {
            let edge = ctx
                .as_str(args.get(0))
                .unwrap_or_else(|| "bottom".to_owned());
            let size = Data::from_val(ctx, args.get(1)).as_f64().unwrap_or(48.0);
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
        host.ctx().obj_set_str(obj, "reserve", reserve);
        host.ctx().obj_set_str(obj, "release", release);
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

    fn bind_clipboard(&self, slot: &SlotKey, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(2);
        let mode = self.mode;
        let mock_r = Arc::clone(&self.clipboard_mock);
        let read = host.ctx().new_local_fn("readText", move |ctx, _args| {
            let text = match mode {
                CapabilityRuntimeMode::Hermetic => mock_r.lock().ok().map(|s| s.clone()),
                CapabilityRuntimeMode::LiveMacos => {
                    #[cfg(target_os = "macos")]
                    {
                        gary_macos::clipboard::read_text()
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        None
                    }
                }
            };
            match text {
                Some(s) => Ok(ctx.new_str(&s)),
                None => Ok(Val::NULL),
            }
        });
        let q1 = Arc::clone(&self.commands);
        let s1 = slot.clone();
        let mock_w = Arc::clone(&self.clipboard_mock);
        let write = host.ctx().new_local_fn("writeText", move |ctx, args| {
            let text = ctx.as_str(args.get(0)).unwrap_or_default();
            if mode == CapabilityRuntimeMode::Hermetic
                && let Ok(mut guard) = mock_w.lock()
            {
                *guard = text.clone();
            }
            if let Ok(mut q) = q1.lock() {
                q.push(CapCommand::SetClipboardText {
                    owner: s1.clone(),
                    text,
                });
            }
            Ok(Val::from(true))
        });
        host.ctx().obj_set_str(obj, "readText", read);
        host.ctx().obj_set_str(obj, "writeText", write);
        host.register_module("@gary/clipboard", obj);
        Ok(())
    }

    fn bind_brightness(&self, slot: &SlotKey, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(2);
        let mode = self.mode;
        let mock_r = Arc::clone(&self.brightness_mock);
        let get = host.ctx().new_local_fn("get", move |ctx, _args| {
            let val = match mode {
                CapabilityRuntimeMode::Hermetic => {
                    mock_r.lock().map(|v| f64::from(*v)).unwrap_or(0.5)
                }
                CapabilityRuntimeMode::LiveMacos => {
                    #[cfg(target_os = "macos")]
                    {
                        let id = gary_macos::display::main_display_cg_id();
                        f64::from(gary_macos::spi::get_builtin_brightness(id).unwrap_or(0.5))
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        0.5
                    }
                }
            };
            Ok(Data::from(val).to_val(ctx))
        });
        let q1 = Arc::clone(&self.commands);
        let s1 = slot.clone();
        let mock_w = Arc::clone(&self.brightness_mock);
        let set = host.ctx().new_local_fn("set", move |ctx, args| {
            let level = Data::from_val(ctx, args.get(0))
                .as_f64()
                .unwrap_or(0.5)
                .clamp(0.0, 1.0) as f32;
            if mode == CapabilityRuntimeMode::Hermetic
                && let Ok(mut guard) = mock_w.lock()
            {
                *guard = level;
            }
            if let Ok(mut q) = q1.lock() {
                q.push(CapCommand::SetBrightness {
                    owner: s1.clone(),
                    display_id: None,
                    level,
                });
            }
            Ok(Val::UNDEFINED)
        });
        host.ctx().obj_set_str(obj, "get", get);
        host.ctx().obj_set_str(obj, "set", set);
        host.register_module("@gary/brightness", obj);
        Ok(())
    }

    fn bind_files(&self, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(2);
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
        host.ctx().obj_set_str(obj, "readText", read);
        host.ctx().obj_set_str(obj, "writeText", write);
        host.register_module("@gary/files", obj);
        Ok(())
    }

    fn bind_permissions(&self, slot: &SlotKey, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(2);
        let mode = self.mode;
        let status = host.ctx().new_local_fn("status", move |ctx, _args| {
            let mut map: BTreeMap<&'static str, bool> = BTreeMap::new();
            let granted = match mode {
                CapabilityRuntimeMode::Hermetic => std::collections::BTreeSet::new(),
                CapabilityRuntimeMode::LiveMacos => {
                    #[cfg(target_os = "macos")]
                    {
                        gary_macos::system::preflight_permissions()
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        std::collections::BTreeSet::new()
                    }
                }
            };
            for perm in Permission::ALL {
                map.insert(perm.as_str(), granted.contains(&perm));
            }
            let val = serde_json::to_value(map).unwrap_or(serde_json::Value::Null);
            Ok(Data::from_json(&val).to_val(ctx))
        });
        let q1 = Arc::clone(&self.commands);
        let s1 = slot.clone();
        let request = host.ctx().new_local_fn("request", move |ctx, args| {
            let Some(raw) = ctx.as_str(args.get(0)) else {
                return Err(ctx.type_error("permissions.request expects a permission name"));
            };
            let Ok(perm) = Permission::parse(&raw) else {
                return Err(ctx.error(&format!("unknown permission {raw}")));
            };
            if let Ok(mut q) = q1.lock() {
                q.push(CapCommand::RequestPermission {
                    owner: s1.clone(),
                    permission: perm,
                });
            }
            Ok(Val::UNDEFINED)
        });
        host.ctx().obj_set_str(obj, "status", status);
        host.ctx().obj_set_str(obj, "request", request);
        host.register_module("@gary/permissions", obj);
        Ok(())
    }

    fn bind_notify(&self, slot: &SlotKey, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(1);
        let q1 = Arc::clone(&self.commands);
        let s1 = slot.clone();
        let send = host.ctx().new_local_fn("send", move |ctx, args| {
            let title = ctx.as_str(args.get(0)).unwrap_or_default();
            let body = ctx.as_str(args.get(1)).unwrap_or_default();
            if let Ok(mut q) = q1.lock() {
                q.push(CapCommand::Notify {
                    owner: s1.clone(),
                    title,
                    body,
                });
            }
            Ok(Val::UNDEFINED)
        });
        host.ctx().obj_set_str(obj, "send", send);
        host.register_module("@gary/notify", obj);
        Ok(())
    }

    fn bind_generic_capability(
        &self,
        cap: CapabilityName,
        slot: &SlotKey,
        host: &mut Host<'_>,
    ) -> JsResult<()> {
        let cap_str = cap.as_str();
        let obj = host.ctx().new_object(3);
        let q1 = Arc::clone(&self.commands);
        let s1 = slot.clone();
        let invoke = host.ctx().new_local_fn("invoke", move |ctx, args| {
            let method = ctx
                .as_str(args.get(0))
                .unwrap_or_else(|| "default".to_owned());
            let mut rest = Vec::new();
            for idx in 1..args.len() {
                rest.push(Data::from_val(ctx, args.get(idx)).to_json());
            }
            if let Ok(mut q) = q1.lock() {
                q.push(CapCommand::Invoke {
                    owner: s1.clone(),
                    capability: cap_str,
                    method,
                    args: rest,
                });
            }
            Ok(Val::from(true))
        });
        let name_val = host.ctx().new_str(cap_str);
        host.ctx().obj_set_str(obj, "name", name_val);
        host.ctx().obj_set_str(obj, "invoke", invoke);
        // Surface helper convenience for `@gary/screen` / `@gary/apps` etc.
        if matches!(cap, CapabilityName::Screen) {
            let q2 = Arc::clone(&self.commands);
            let s2 = slot.clone();
            let summon = host.ctx().new_local_fn("summon", move |ctx, args| {
                let raw = ctx.as_str(args.get(0)).unwrap_or_default();
                let Ok(address) = SurfaceAddress::parse(&raw) else {
                    return Err(ctx.error(&format!("invalid surface address {raw}")));
                };
                if let Ok(mut q) = q2.lock() {
                    q.push(CapCommand::SummonSurface {
                        owner: s2.clone(),
                        address,
                    });
                }
                Ok(Val::UNDEFINED)
            });
            let q3 = Arc::clone(&self.commands);
            let s3 = slot.clone();
            let hide = host.ctx().new_local_fn("hide", move |ctx, args| {
                let raw = ctx.as_str(args.get(0)).unwrap_or_default();
                let Ok(address) = SurfaceAddress::parse(&raw) else {
                    return Err(ctx.error(&format!("invalid surface address {raw}")));
                };
                if let Ok(mut q) = q3.lock() {
                    q.push(CapCommand::HideSurface {
                        owner: s3.clone(),
                        address,
                    });
                }
                Ok(Val::UNDEFINED)
            });
            host.ctx().obj_set_str(obj, "summon", summon);
            host.ctx().obj_set_str(obj, "hide", hide);
        }
        host.register_module(&format!("@gary/{cap_str}"), obj);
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
            CapabilityName::MenuBar => self.bind_menubar(slot, host),
            CapabilityName::Dock => self.bind_dock(slot, host),
            CapabilityName::Toast => self.bind_toast(slot, host),
            CapabilityName::Clipboard => self.bind_clipboard(slot, host),
            CapabilityName::Brightness => self.bind_brightness(slot, host),
            CapabilityName::Files => self.bind_files(host),
            CapabilityName::Permissions => self.bind_permissions(slot, host),
            CapabilityName::Notify => self.bind_notify(slot, host),
            other => self.bind_generic_capability(other, slot, host),
        }
    }
}

/// Joins a relative path under `root`, rejecting absolute paths and `..` traversal.
fn safe_join(root: &Path, rel: &str) -> Option<PathBuf> {
    if rel.is_empty() || rel.contains('\0') {
        return None;
    }
    let mut out = root.to_path_buf();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}
