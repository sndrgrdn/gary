//! `@gary/screen` host module: surface commands, display metadata, capture, and recording.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::serialize_to_js as serialize_to_val;
use gary_types::{
    Platform, ScreenArea, ScreenCaptureOptions, ScreenRecordOptions, SlotKey, SurfaceAddress,
};
use rune_psychoscript::{Host, HostCtx, JsResult, Val};

use super::CommandQueue;
use super::files::resolve_user_path;
use crate::commands::CapCommand;

pub(super) fn bind_screen(
    platform: &Arc<dyn Platform>,
    files_root: &Path,
    commands: &Arc<CommandQueue>,
    slot: &SlotKey,
    host: &mut Host<'_>,
) -> JsResult<()> {
    let obj = host.ctx().new_object(8);
    let q1 = Arc::clone(commands);
    let s1 = slot.clone();
    let summon = host.ctx().new_local_fn("summon", move |ctx, args| {
        let address = match parse_surface_address(ctx, args.get(0)) {
            Ok(address) => address,
            Err(msg) => return Err(ctx.error(&msg)),
        };
        q1.push(CapCommand::SummonSurface {
            owner: s1.clone(),
            address,
        });
        Ok(Val::UNDEFINED)
    });
    let q_toggle = Arc::clone(commands);
    let s_toggle = slot.clone();
    let toggle = host.ctx().new_local_fn("toggle", move |ctx, args| {
        let address = match parse_surface_address(ctx, args.get(0)) {
            Ok(address) => address,
            Err(msg) => return Err(ctx.error(&msg)),
        };
        q_toggle.push(CapCommand::ToggleSurface {
            owner: s_toggle.clone(),
            address,
        });
        Ok(Val::UNDEFINED)
    });
    let q2 = Arc::clone(commands);
    let s2 = slot.clone();
    let hide = host.ctx().new_local_fn("hide", move |ctx, args| {
        let address = match parse_surface_address(ctx, args.get(0)) {
            Ok(address) => address,
            Err(msg) => return Err(ctx.error(&msg)),
        };
        q2.push(CapCommand::HideSurface {
            owner: s2.clone(),
            address,
        });
        Ok(Val::UNDEFINED)
    });
    let p_disp = Arc::clone(platform);
    let displays = host.ctx().new_local_fn("displays", move |ctx, _args| {
        serialize_to_val(ctx, &p_disp.snapshot_displays())
    });
    let p_sel = Arc::clone(platform);
    let select = host
        .ctx()
        .new_local_fn("select", move |ctx, _args| match p_sel.screen_select() {
            Ok(Some(area)) => serialize_to_val(ctx, &area),
            Ok(None) => Ok(Val::NULL),
            Err(e) => Err(ctx.error(&e)),
        });
    let p_cap = Arc::clone(platform);
    let base_cap = files_root.to_path_buf();
    let capture = host.ctx().new_local_fn("capture", move |ctx, args| {
        let area = parse_screen_area(ctx, args.get(0)).map_err(|e| ctx.error(&e))?;
        area.validate().map_err(|e| ctx.error(&e))?;
        let mut opts = parse_capture_options(ctx, args.get(1)).map_err(|e| ctx.error(&e))?;
        if let Some(raw) = opts.path.take() {
            opts.path = Some(resolve_user_path(&base_cap, &raw).display().to_string());
        }
        p_cap
            .screen_capture(area, opts)
            .map(|p| ctx.new_str(&p))
            .map_err(|e| ctx.error(&e))
    });
    let p_rec = Arc::clone(platform);
    let base_rec = files_root.to_path_buf();
    let holder_rec = slot.plugin.to_string();
    let record = host.ctx().new_local_fn("record", move |ctx, args| {
        let area = parse_screen_area(ctx, args.get(0)).map_err(|e| ctx.error(&e))?;
        area.validate().map_err(|e| ctx.error(&e))?;
        let resolved = match ctx.with_str(args.get(1), |raw| resolve_record_path(&base_rec, raw)) {
            Some(Ok(path)) => path,
            Some(Err(msg)) => return Err(ctx.error(msg)),
            None => return Err(ctx.type_error("screen.record expects (area, path, opts?)")),
        };
        let opts = parse_record_options(ctx, args.get(2)).map_err(|e| ctx.error(&e))?;
        p_rec
            .screen_record(&holder_rec, area, resolved.display().to_string(), opts)
            .map(|p| ctx.new_str(&p))
            .map_err(|e| ctx.error(&e))
    });
    let p_stop = Arc::clone(platform);
    let holder_stop = slot.plugin.to_string();
    let stop_recording = host.ctx().new_local_fn("stopRecording", move |ctx, _args| {
        match p_stop.screen_stop_recording(&holder_stop) {
            Ok(Some(p)) => Ok(ctx.new_str(&p)),
            Ok(None) => Ok(Val::NULL),
            Err(e) => Err(ctx.error(&e)),
        }
    });
    host.ctx().obj_set_str(obj, "summon", summon);
    host.ctx().obj_set_str(obj, "toggle", toggle);
    host.ctx().obj_set_str(obj, "hide", hide);
    host.ctx().obj_set_str(obj, "displays", displays);
    host.ctx().obj_set_str(obj, "select", select);
    host.ctx().obj_set_str(obj, "capture", capture);
    host.ctx().obj_set_str(obj, "record", record);
    host.ctx().obj_set_str(obj, "stopRecording", stop_recording);
    host.register_module("@gary/screen", obj);
    Ok(())
}

fn parse_surface_address(ctx: &HostCtx<'_>, val: Val) -> Result<SurfaceAddress, String> {
    match ctx.with_str(val, |raw| {
        SurfaceAddress::parse(raw).map_err(|_| raw.to_owned())
    }) {
        Some(Ok(address)) => Ok(address),
        Some(Err(raw)) => Err(format!("invalid surface address {raw}")),
        None => Err("invalid surface address ".to_owned()),
    }
}

fn parse_screen_area(ctx: &HostCtx<'_>, val: Val) -> Result<ScreenArea, String> {
    if !ctx.is_plain_object(val) {
        return Err("invalid screen area: expected an object".to_owned());
    }
    if let Some(window_val) = ctx.obj_get_str(val, "window")
        && let Some(window) = window_val.as_u32()
    {
        return Ok(ScreenArea::Window { window });
    }
    let region = (
        ctx.obj_get_str(val, "x").and_then(Val::as_f64),
        ctx.obj_get_str(val, "y").and_then(Val::as_f64),
        ctx.obj_get_str(val, "width").and_then(Val::as_f64),
        ctx.obj_get_str(val, "height").and_then(Val::as_f64),
    );
    if let (Some(x), Some(y), Some(width), Some(height)) = region {
        return Ok(ScreenArea::Region {
            x,
            y,
            width,
            height,
        });
    }
    match ctx.obj_get_str(val, "display") {
        None => Ok(ScreenArea::Display { display: None }),
        Some(display_val) if display_val.is_nullish() => Ok(ScreenArea::Display { display: None }),
        Some(display_val) => match ctx.with_str(display_val, |s| s.to_owned()) {
            Some(display) => Ok(ScreenArea::Display {
                display: Some(display),
            }),
            None => Err("invalid screen area: display must be a string".to_owned()),
        },
    }
}

fn parse_capture_options(ctx: &HostCtx<'_>, val: Val) -> Result<ScreenCaptureOptions, String> {
    if val.is_nullish() {
        return Ok(ScreenCaptureOptions::default());
    }
    if !ctx.is_plain_object(val) {
        return Err("invalid screen capture options: expected an object".to_owned());
    }
    let mut opts = ScreenCaptureOptions::default();
    if let Some(path_val) = ctx.obj_get_str(val, "path")
        && !path_val.is_undefined()
        && !ctx.is_fn(path_val)
    {
        if path_val.is_null() {
            opts.path = None;
        } else {
            let Some(path) = ctx.with_str(path_val, |s| s.to_owned()) else {
                return Err("invalid screen capture options: path must be a string".to_owned());
            };
            opts.path = Some(path);
        }
    }
    if let Some(clipboard_val) = ctx.obj_get_str(val, "clipboard")
        && !clipboard_val.is_undefined()
        && !ctx.is_fn(clipboard_val)
    {
        let Some(clipboard) = clipboard_val.as_bool() else {
            return Err("invalid screen capture options: clipboard must be a boolean".to_owned());
        };
        opts.clipboard = clipboard;
    }
    Ok(opts)
}

fn parse_record_options(ctx: &HostCtx<'_>, val: Val) -> Result<ScreenRecordOptions, String> {
    if val.is_nullish() {
        return Ok(ScreenRecordOptions::default());
    }
    if !ctx.is_plain_object(val) {
        return Err("invalid screen record options: expected an object".to_owned());
    }
    let mut opts = ScreenRecordOptions::default();
    if let Some(audio_val) = ctx.obj_get_str(val, "audio")
        && !audio_val.is_undefined()
        && !ctx.is_fn(audio_val)
    {
        let Some(audio) = audio_val.as_bool() else {
            return Err("invalid screen record options: audio must be a boolean".to_owned());
        };
        opts.audio = audio;
    }
    Ok(opts)
}

fn resolve_record_path(base: &Path, raw_path: &str) -> Result<PathBuf, &'static str> {
    let resolved = resolve_user_path(base, raw_path);
    let ext = resolved
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    if matches!(ext.as_deref(), Some("mov" | "mp4")) {
        Ok(resolved)
    } else {
        Err("screen.record path must end in .mov or .mp4")
    }
}
