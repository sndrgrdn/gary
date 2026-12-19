//! Desktop shell capability host modules: menubar, dock, toast, clipboard, brightness,
//! permissions, hotkeys, and hyperkey.

use std::sync::Arc;

use crate::serialize_to_js as serialize_to_val;
use gary_types::{
    DisplayId, DockEdge, Hotkey, HyperKeySpec, HyperKeyTap, HyperKeyTrigger, Modifiers, Permission,
    PermissionState, Platform, SlotKey,
};
use rune_psychoscript::{Host, JsResult, Val};

use super::CommandQueue;
use crate::commands::{CapCommand, ToastLevel};

pub(super) fn bind_menubar(
    commands: &Arc<CommandQueue>,
    slot: &SlotKey,
    host: &mut Host<'_>,
) -> JsResult<()> {
    let obj = host.ctx().new_object(3);
    let q1 = Arc::clone(commands);
    let s1 = slot.clone();
    let hide = host.ctx().new_local_fn("hide", move |_ctx, _args| {
        q1.push(CapCommand::ClaimMenuBarHide { owner: s1.clone() });
        Ok(Val::UNDEFINED)
    });
    let q2 = Arc::clone(commands);
    let s2 = slot.clone();
    let show = host.ctx().new_local_fn("show", move |_ctx, _args| {
        q2.push(CapCommand::ReleaseMenuBarHide { owner: s2.clone() });
        Ok(Val::UNDEFINED)
    });
    let q3 = Arc::clone(commands);
    let s3 = slot.clone();
    let restore = host.ctx().new_local_fn("restore", move |_ctx, _args| {
        q3.push(CapCommand::ReleaseMenuBarHide { owner: s3.clone() });
        Ok(Val::UNDEFINED)
    });
    host.ctx().obj_set_str(obj, "hide", hide);
    host.ctx().obj_set_str(obj, "show", show);
    host.ctx().obj_set_str(obj, "restore", restore);
    host.register_module("@gary/menubar", obj);
    Ok(())
}

pub(super) fn bind_dock(
    platform: &Arc<dyn Platform>,
    commands: &Arc<CommandQueue>,
    slot: &SlotKey,
    host: &mut Host<'_>,
) -> JsResult<()> {
    let obj = host.ctx().new_object(5);
    let q1 = Arc::clone(commands);
    let s1 = slot.clone();
    let reserve = host.ctx().new_local_fn("reserve", move |ctx, args| {
        let edge = match ctx.with_str(args.get(0), |raw| match DockEdge::parse(raw) {
            Some(edge) => Ok(edge),
            None => Err(raw.to_owned()),
        }) {
            Some(Ok(edge)) => edge,
            Some(Err(raw)) => {
                return Err(ctx.error(&format!(
                    "invalid dock edge \"{raw}\" (expected bottom, left, or right)"
                )));
            }
            None => DockEdge::Bottom,
        };
        let size = args.get(1).as_f64().unwrap_or(48.0);
        if !size.is_finite() || size <= 0.0 {
            return Err(ctx.error("dock reserve size must be a positive finite number"));
        }
        q1.push(CapCommand::ClaimDockReserve {
            owner: s1.clone(),
            edge,
            size,
        });
        Ok(Val::UNDEFINED)
    });
    let q2 = Arc::clone(commands);
    let s2 = slot.clone();
    let release = host.ctx().new_local_fn("release", move |_ctx, _args| {
        q2.push(CapCommand::ReleaseDockReserve { owner: s2.clone() });
        Ok(Val::UNDEFINED)
    });
    let q_hide = Arc::clone(commands);
    let s_hide = slot.clone();
    let hide = host.ctx().new_local_fn("hide", move |_ctx, _args| {
        q_hide.push(CapCommand::DockSetAutohide {
            owner: s_hide.clone(),
            hidden: true,
        });
        Ok(Val::from(true))
    });
    let q_show = Arc::clone(commands);
    let s_show = slot.clone();
    let show = host.ctx().new_local_fn("show", move |_ctx, _args| {
        q_show.push(CapCommand::DockSetAutohide {
            owner: s_show.clone(),
            hidden: false,
        });
        Ok(Val::from(true))
    });
    let p_state = Arc::clone(platform);
    let state = host.ctx().new_local_fn("state", move |ctx, _args| {
        serialize_to_val(ctx, &p_state.dock_snapshot())
    });
    host.ctx().obj_set_str(obj, "reserve", reserve);
    host.ctx().obj_set_str(obj, "release", release);
    host.ctx().obj_set_str(obj, "hide", hide);
    host.ctx().obj_set_str(obj, "show", show);
    host.ctx().obj_set_str(obj, "state", state);
    host.register_module("@gary/dock", obj);
    Ok(())
}

pub(super) fn bind_toast(
    commands: &Arc<CommandQueue>,
    slot: &SlotKey,
    host: &mut Host<'_>,
) -> JsResult<()> {
    let obj = host.ctx().new_object(1);
    let q1 = Arc::clone(commands);
    let s1 = slot.clone();
    let show = host.ctx().new_local_fn("show", move |ctx, args| {
        let title = ctx
            .with_str(args.get(0), |s| s.to_owned())
            .unwrap_or_default();
        let body = ctx.with_str(args.get(1), |s| s.to_owned());
        let level = ctx
            .with_str(args.get(2), |raw| match raw {
                "success" => ToastLevel::Success,
                "warn" => ToastLevel::Warn,
                "error" => ToastLevel::Error,
                _ => ToastLevel::Info,
            })
            .unwrap_or(ToastLevel::Info);
        let duration_ms = args
            .get(3)
            .as_i64()
            .map_or(3_000, |v| v.clamp(200, 30_000) as u64);
        q1.push(CapCommand::ShowToast {
            owner: s1.clone(),
            title,
            body,
            level,
            duration_ms,
        });
        Ok(Val::UNDEFINED)
    });
    host.ctx().obj_set_str(obj, "show", show);
    host.register_module("@gary/toast", obj);
    Ok(())
}

pub(super) fn bind_brightness(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(3);
    let p_get = Arc::clone(platform);
    let get = host.ctx().new_local_fn("get", move |ctx, args| {
        let display = ctx
            .with_str(args.get(0), |raw| DisplayId::parse(raw).ok())
            .flatten();
        let val = f64::from(p_get.get_brightness(display.as_ref()).unwrap_or(0.5));
        Ok(Val::from(val))
    });
    let p_set = Arc::clone(platform);
    let set = host.ctx().new_local_fn("set", move |ctx, args| {
        let level = args.get(0).as_f64().unwrap_or(0.5).clamp(0.0, 1.0) as f32;
        let display = ctx
            .with_str(args.get(1), |raw| DisplayId::parse(raw).ok())
            .flatten();
        Ok(Val::from(p_set.set_brightness(display.as_ref(), level)))
    });
    let p_snap = Arc::clone(platform);
    let snap = host.ctx().new_local_fn("snapshot", move |ctx, _args| {
        serialize_to_val(ctx, &p_snap.brightness_snapshot())
    });
    host.ctx().obj_set_str(obj, "get", get);
    host.ctx().obj_set_str(obj, "set", set);
    host.ctx().obj_set_str(obj, "snapshot", snap);
    host.register_module("@gary/brightness", obj);
    Ok(())
}

pub(super) fn bind_permissions(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(5);

    let p1 = Arc::clone(platform);
    let status = host.ctx().new_local_fn("status", move |ctx, _args| {
        serialize_to_val(ctx, &p1.permissions().check_all())
    });

    let p2 = Arc::clone(platform);
    let check = host.ctx().new_local_fn("check", move |ctx, args| {
        let perm = match ctx.with_str(args.get(0), |raw| match Permission::parse(raw) {
            Ok(perm) => Ok(perm),
            Err(_) => Err(raw.to_owned()),
        }) {
            Some(Ok(perm)) => perm,
            Some(Err(raw)) => return Err(ctx.error(&format!("unknown permission {raw}"))),
            None => return Err(ctx.type_error("permissions.check expects a permission name")),
        };
        Ok(ctx.new_str(permission_state_str(p2.permissions().check(perm))))
    });

    let p3 = Arc::clone(platform);
    let request = host.ctx().new_local_fn("request", move |ctx, args| {
        let perm = match ctx.with_str(args.get(0), |raw| match Permission::parse(raw) {
            Ok(perm) => Ok(perm),
            Err(_) => Err(raw.to_owned()),
        }) {
            Some(Ok(perm)) => perm,
            Some(Err(raw)) => return Err(ctx.error(&format!("unknown permission {raw}"))),
            None => return Err(ctx.type_error("permissions.request expects a permission name")),
        };
        Ok(ctx.new_str(permission_state_str(p3.permissions().request(perm))))
    });

    let p4 = Arc::clone(platform);
    let request_all = host.ctx().new_local_fn("requestAll", move |ctx, _args| {
        serialize_to_val(ctx, &p4.permissions().request_all())
    });

    let p5 = Arc::clone(platform);
    let open_settings = host.ctx().new_local_fn("openSettings", move |ctx, args| {
        let perm = match ctx.with_str(args.get(0), |raw| match Permission::parse(raw) {
            Ok(perm) => Ok(Some(perm)),
            Err(_) => Err(raw.to_owned()),
        }) {
            Some(Ok(perm)) => perm,
            Some(Err(raw)) => return Err(ctx.error(&format!("unknown permission {raw}"))),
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

const fn permission_state_str(state: PermissionState) -> &'static str {
    match state {
        PermissionState::Granted => "granted",
        PermissionState::Denied => "denied",
        PermissionState::NotDetermined => "notDetermined",
        PermissionState::Unavailable => "unavailable",
    }
}

pub(super) fn bind_hotkeys(
    commands: &Arc<CommandQueue>,
    slot: &SlotKey,
    host: &mut Host<'_>,
) -> JsResult<()> {
    let obj = host.ctx().new_object(2);
    let q1 = Arc::clone(commands);
    let s1 = slot.clone();
    let register = host.ctx().new_local_fn("register", move |ctx, args| {
        let Some(id) = ctx.with_str(args.get(0), |s| s.to_owned()) else {
            return Err(ctx.type_error("hotkeys.register expects (id, accelerator) strings"));
        };
        let hotkey = match ctx.with_str(args.get(1), |accel| match Hotkey::parse(accel) {
            Ok(hotkey) => Ok(hotkey),
            Err(e) => Err(format!("invalid hotkey {accel}: {e}")),
        }) {
            Some(Ok(hotkey)) => hotkey,
            Some(Err(msg)) => return Err(ctx.error(&msg)),
            None => {
                return Err(ctx.type_error("hotkeys.register expects (id, accelerator) strings"));
            }
        };
        q1.push(CapCommand::RegisterHotkey {
            owner: s1.clone(),
            id,
            hotkey,
        });
        Ok(Val::UNDEFINED)
    });
    let q2 = Arc::clone(commands);
    let s2 = slot.clone();
    let unregister = host.ctx().new_local_fn("unregister", move |ctx, args| {
        let Some(id) = ctx.with_str(args.get(0), |s| s.to_owned()) else {
            return Err(ctx.type_error("hotkeys.unregister expects an id string"));
        };
        q2.push(CapCommand::UnregisterHotkey {
            owner: s2.clone(),
            id,
        });
        Ok(Val::UNDEFINED)
    });
    host.ctx().obj_set_str(obj, "register", register);
    host.ctx().obj_set_str(obj, "unregister", unregister);
    host.register_module("@gary/hotkeys", obj);
    Ok(())
}

pub(super) fn bind_hyperkey(
    commands: &Arc<CommandQueue>,
    slot: &SlotKey,
    host: &mut Host<'_>,
) -> JsResult<()> {
    let obj = host.ctx().new_object(2);
    let q1 = Arc::clone(commands);
    let s1 = slot.clone();
    let start = host.ctx().new_local_fn("start", move |ctx, args| {
        let opts = args.get(0);
        if !opts.is_nullish() && !ctx.is_plain_object(opts) {
            return Err(ctx.type_error(
                "hyperkey.start options must be an object such as { key: \"capsLock\", shift: false }",
            ));
        }
        let mut spec = HyperKeySpec::default();
        if ctx.is_plain_object(opts) {
            if let Some(key_val) = ctx.obj_get_str(opts, "key")
                && !key_val.is_nullish()
                && !ctx.is_fn(key_val)
            {
                let parsed = ctx.with_str(key_val, |raw| match HyperKeyTrigger::parse(raw) {
                    Ok(trigger) => Ok(trigger),
                    Err(e) => Err(format!("invalid hyperkey key {raw}: {e}")),
                });
                match parsed {
                    Some(Ok(trigger)) => spec.trigger = trigger,
                    Some(Err(msg)) => return Err(ctx.error(&msg)),
                    None => {
                        return Err(ctx.type_error("hyperkey options.key must be a string"));
                    }
                }
            }
            if let Some(shift_val) = ctx.obj_get_str(opts, "shift")
                && !shift_val.is_nullish()
                && !ctx.is_fn(shift_val)
            {
                let Some(shift) = shift_val.as_bool() else {
                    return Err(ctx.type_error("hyperkey options.shift must be true or false"));
                };
                if shift {
                    spec.modifiers = spec.modifiers.union(Modifiers::SHIFT);
                }
            }
            if let Some(tap_val) = ctx.obj_get_str(opts, "tap")
                && !tap_val.is_undefined()
                && !ctx.is_fn(tap_val)
            {
                if tap_val.is_null() {
                    spec.tap = None;
                } else {
                    let parsed = ctx.with_str(tap_val, |raw| match HyperKeyTap::parse(raw) {
                        Ok(tap) => Ok(tap),
                        Err(e) => Err(format!("invalid hyperkey tap {raw}: {e}")),
                    });
                    match parsed {
                        Some(Ok(tap)) => spec.tap = Some(tap),
                        Some(Err(msg)) => return Err(ctx.error(&msg)),
                        None => {
                            return Err(
                                ctx.type_error("hyperkey options.tap must be a string or null")
                            );
                        }
                    }
                }
            }
            if let Some(ms_val) = ctx.obj_get_str(opts, "tapThresholdMs")
                && let Some(ms) = ms_val.as_i64().and_then(|v| u64::try_from(v).ok())
            {
                spec.tap_threshold_ms = ms.clamp(50, 1000);
            }
        }
        q1.push(CapCommand::SetHyperKey {
            owner: s1.clone(),
            spec,
        });
        Ok(Val::UNDEFINED)
    });
    let q2 = Arc::clone(commands);
    let s2 = slot.clone();
    let stop = host.ctx().new_local_fn("stop", move |_ctx, _args| {
        q2.push(CapCommand::ReleaseHyperKey { owner: s2.clone() });
        Ok(Val::UNDEFINED)
    });
    host.ctx().obj_set_str(obj, "start", start);
    host.ctx().obj_set_str(obj, "stop", stop);
    host.register_module("@gary/hyperkey", obj);
    Ok(())
}
