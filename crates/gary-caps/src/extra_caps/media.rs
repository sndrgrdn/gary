//! Media, vision, wallpaper, and app host module bindings.

use std::sync::Arc;

use crate::serialize_to_js as serialize_to_val;
use gary_types::{
    AudioScope, DisplayId, Equalizer, EqualizerBand, EqualizerBandType, MediaCommand, Platform,
};
use rune_psychoscript::{Host, HostCtx, JsResult, Val};

pub(crate) fn bind_apps(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(5);

    let p1 = Arc::clone(platform);
    let running = host.ctx().new_local_fn("running", move |ctx, _args| {
        serialize_to_val(ctx, &p1.apps_snapshot())
    });

    let p2 = Arc::clone(platform);
    let installed = host.ctx().new_local_fn("installed", move |ctx, _args| {
        serialize_to_val(ctx, &p2.installed_apps())
    });

    let p3 = Arc::clone(platform);
    let launch = host.ctx().new_local_fn("launch", move |ctx, args| {
        match ctx.with_str(args.get(0), |target| p3.launch_app(target)) {
            Some(Ok(info)) => serialize_to_val(ctx, &info),
            Some(Err(e)) => Err(ctx.error(&e)),
            None => Err(ctx.type_error("apps.launch expects an application name or bundle ID")),
        }
    });

    let p4 = Arc::clone(platform);
    let activate = host.ctx().new_local_fn("activate", move |ctx, args| {
        match ctx.with_str(args.get(0), |target| p4.activate_app(target)) {
            Some(Ok(info)) => serialize_to_val(ctx, &info),
            Some(Err(e)) => Err(ctx.error(&e)),
            None => Err(ctx.type_error("apps.activate expects an application name or bundle ID")),
        }
    });

    let p5 = Arc::clone(platform);
    let quit = host.ctx().new_local_fn("quit", move |ctx, args| {
        let asked = match ctx.with_str(args.get(0), |target| p5.quit_app(target)) {
            Some(asked) => asked,
            None => {
                return Err(ctx.type_error("apps.quit expects an application name or bundle ID"));
            }
        };
        let out = ctx.new_object(1);
        ctx.obj_set_str(out, "asked", Val::from(asked));
        Ok(out)
    });

    host.ctx().obj_set_str(obj, "running", running);
    host.ctx().obj_set_str(obj, "installed", installed);
    host.ctx().obj_set_str(obj, "launch", launch);
    host.ctx().obj_set_str(obj, "activate", activate);
    host.ctx().obj_set_str(obj, "quit", quit);
    host.register_module("@gary/apps", obj);
    Ok(())
}

pub(crate) fn bind_audio(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(8);

    let p1 = Arc::clone(platform);
    let snapshot = host.ctx().new_local_fn("snapshot", move |ctx, _args| {
        serialize_to_val(ctx, &p1.audio_snapshot())
    });

    let p2 = Arc::clone(platform);
    let set_volume = host.ctx().new_local_fn("setVolume", move |ctx, args| {
        let vol = args.get(0).as_f64().unwrap_or(0.5).clamp(0.0, 1.0) as f32;
        let scope = ctx
            .with_str(args.get(1), AudioScope::parse)
            .flatten()
            .unwrap_or(AudioScope::Output);
        Ok(Val::from(p2.set_audio_volume(scope, vol)))
    });

    let p3 = Arc::clone(platform);
    let set_muted = host.ctx().new_local_fn("setMuted", move |ctx, args| {
        let muted = args.get(0).as_bool().unwrap_or(false);
        let scope = ctx
            .with_str(args.get(1), AudioScope::parse)
            .flatten()
            .unwrap_or(AudioScope::Output);
        Ok(Val::from(p3.set_audio_muted(scope, muted)))
    });

    let p4 = Arc::clone(platform);
    let set_default = host
        .ctx()
        .new_local_fn("setDefaultDevice", move |ctx, args| {
            let scope = ctx
                .with_str(args.get(1), AudioScope::parse)
                .flatten()
                .unwrap_or(AudioScope::Output);
            match ctx.with_str(args.get(0), |id| p4.set_default_audio_device(scope, id)) {
                Some(ok) => Ok(Val::from(ok)),
                None => Err(ctx.type_error("audio.setDefaultDevice expects a device ID string")),
            }
        });

    let p5 = Arc::clone(platform);
    let set_app_volume = host.ctx().new_local_fn("setAppVolume", move |ctx, args| {
        let Some(pid_f) = args.get(0).as_f64() else {
            return Err(ctx.type_error("audio.setAppVolume expects (pid, volume) numbers"));
        };
        let Some(vol_f) = args.get(1).as_f64() else {
            return Err(ctx.type_error("audio.setAppVolume expects (pid, volume) numbers"));
        };
        if !pid_f.is_finite() || pid_f <= 0.0 || !vol_f.is_finite() {
            return Err(ctx.error("audio.setAppVolume requires positive pid and finite volume"));
        }
        p5.set_app_volume(pid_f as i32, vol_f.clamp(0.0, 1.0) as f32)
            .map(|()| Val::NULL)
            .map_err(|e| ctx.error(&e))
    });

    let p6 = Arc::clone(platform);
    let set_eq = host.ctx().new_local_fn("setEqualizer", move |ctx, args| {
        let arg = args.get(0);
        let eq = if arg.is_nullish() {
            None
        } else {
            let parsed = parse_equalizer(ctx, arg)
                .map_err(|e| ctx.error(&format!("invalid equalizer: {e}")))?;
            parsed.validate().map_err(|e| ctx.error(&e))?;
            Some(parsed)
        };
        p6.set_equalizer(eq)
            .map(|()| Val::NULL)
            .map_err(|e| ctx.error(&e))
    });

    let p7 = Arc::clone(platform);
    let airplay = host.ctx().new_local_fn("airplay", move |ctx, _args| {
        let targets = p7.airplay_targets().map_err(|e| ctx.error(&e))?;
        serialize_to_val(ctx, &targets)
    });

    let p8 = Arc::clone(platform);
    let select_airplay = host.ctx().new_local_fn("selectAirPlay", move |ctx, args| {
        match ctx.with_str(args.get(0), |name| p8.select_airplay(name)) {
            Some(Ok(())) => Ok(Val::NULL),
            Some(Err(e)) => Err(ctx.error(&e)),
            None => Err(ctx.type_error("audio.selectAirPlay expects a target name string")),
        }
    });

    host.ctx().obj_set_str(obj, "snapshot", snapshot);
    host.ctx().obj_set_str(obj, "setVolume", set_volume);
    host.ctx().obj_set_str(obj, "setMuted", set_muted);
    host.ctx().obj_set_str(obj, "setDefaultDevice", set_default);
    host.ctx().obj_set_str(obj, "setAppVolume", set_app_volume);
    host.ctx().obj_set_str(obj, "setEqualizer", set_eq);
    host.ctx().obj_set_str(obj, "airplay", airplay);
    host.ctx().obj_set_str(obj, "selectAirPlay", select_airplay);
    host.register_module("@gary/audio", obj);
    Ok(())
}

fn parse_equalizer(ctx: &HostCtx<'_>, val: Val) -> Result<Equalizer, String> {
    if !ctx.is_plain_object(val) {
        return Err("expected an object".to_owned());
    }
    let mut unknown = None;
    ctx.obj_for_each(val, |key, field| {
        if unknown.is_none()
            && !field.is_undefined()
            && !ctx.is_fn(field)
            && !matches!(key, "preamp" | "bands")
        {
            unknown = Some(format!("unknown field `{key}`"));
        }
    });
    if let Some(unknown) = unknown {
        return Err(unknown);
    }
    let preamp = match ctx.obj_get_str(val, "preamp") {
        Some(field) if !field.is_undefined() && !ctx.is_fn(field) && !field.is_null() => {
            let Some(n) = field.as_f64() else {
                return Err("preamp must be a number or null".to_owned());
            };
            n.is_finite().then_some(n)
        }
        _ => None,
    };
    let Some(bands_val) = ctx.obj_get_str(val, "bands") else {
        return Err("missing field `bands`".to_owned());
    };
    if bands_val.is_undefined() || ctx.is_fn(bands_val) {
        return Err("missing field `bands`".to_owned());
    }
    if !ctx.is_array(bands_val) {
        return Err("`bands` must be an array".to_owned());
    }
    let count = ctx.array_len(bands_val).unwrap_or(0);
    let mut bands = Vec::new();
    for index in 0..count {
        let item = ctx.array_get(bands_val, index).unwrap_or(Val::UNDEFINED);
        bands.push(parse_equalizer_band(ctx, item)?);
    }
    Ok(Equalizer { preamp, bands })
}

fn parse_equalizer_band(ctx: &HostCtx<'_>, val: Val) -> Result<EqualizerBand, String> {
    if !ctx.is_plain_object(val) {
        return Err("equalizer band must be an object".to_owned());
    }
    let mut unknown = None;
    ctx.obj_for_each(val, |key, field| {
        if unknown.is_none()
            && !field.is_undefined()
            && !ctx.is_fn(field)
            && !matches!(key, "type" | "frequency" | "gain" | "q")
        {
            unknown = Some(format!("unknown equalizer band field `{key}`"));
        }
    });
    if let Some(unknown) = unknown {
        return Err(unknown);
    }
    let kind_val = match ctx.obj_get_str(val, "type") {
        Some(field) if !field.is_undefined() && !ctx.is_fn(field) => field,
        _ => return Err("missing equalizer band field `type`".to_owned()),
    };
    let kind = match ctx.with_str(kind_val, |raw| match raw {
        "peak" => Some(EqualizerBandType::Peak),
        "lowShelf" => Some(EqualizerBandType::LowShelf),
        "highShelf" => Some(EqualizerBandType::HighShelf),
        _ => None,
    }) {
        Some(Some(kind)) => kind,
        _ => return Err("invalid equalizer band type".to_owned()),
    };
    let frequency_val = match ctx.obj_get_str(val, "frequency") {
        Some(field) if !field.is_undefined() && !ctx.is_fn(field) => field,
        _ => return Err("missing equalizer band field `frequency`".to_owned()),
    };
    let Some(frequency) = frequency_val.as_f64().filter(|n| n.is_finite()) else {
        return Err("invalid equalizer band frequency".to_owned());
    };
    let gain = optional_number_field(ctx, val, "gain", "equalizer band gain")?;
    let q = optional_number_field(ctx, val, "q", "equalizer band q")?;
    Ok(EqualizerBand {
        kind,
        frequency,
        gain,
        q,
    })
}

fn optional_number_field(
    ctx: &HostCtx<'_>,
    obj: Val,
    key: &str,
    label: &str,
) -> Result<Option<f64>, String> {
    let Some(field) = ctx.obj_get_str(obj, key) else {
        return Ok(None);
    };
    if field.is_undefined() || ctx.is_fn(field) || field.is_null() {
        return Ok(None);
    }
    let Some(n) = field.as_f64() else {
        return Err(format!("{label} must be a number or null"));
    };
    Ok(n.is_finite().then_some(n))
}

pub(crate) fn bind_bluetooth(
    platform: &Arc<dyn Platform>,
    holder: &str,
    host: &mut Host<'_>,
) -> JsResult<()> {
    let obj = host.ctx().new_object(7);
    let p1 = Arc::clone(platform);
    let snapshot = host.ctx().new_local_fn("snapshot", move |ctx, _args| {
        serialize_to_val(ctx, &p1.bluetooth_snapshot())
    });
    let p2 = Arc::clone(platform);
    let set_power = host.ctx().new_local_fn("setPower", move |_ctx, args| {
        let on = args.get(0).as_bool().unwrap_or(false);
        Ok(Val::from(p2.set_bluetooth_power(on)))
    });
    let p3 = Arc::clone(platform);
    let connect = host.ctx().new_local_fn("connect", move |ctx, args| {
        match ctx.with_str(args.get(0), |addr| p3.bluetooth_connect(addr)) {
            Some(Ok(s)) => Ok(ctx.new_str(&s)),
            Some(Err(e)) => Err(ctx.error(&e)),
            None => Err(ctx.type_error("bluetooth.connect expects a device address string")),
        }
    });
    let p4 = Arc::clone(platform);
    let disconnect = host.ctx().new_local_fn("disconnect", move |ctx, args| {
        match ctx.with_str(args.get(0), |addr| p4.bluetooth_disconnect(addr)) {
            Some(Ok(s)) => Ok(ctx.new_str(&s)),
            Some(Err(e)) => Err(ctx.error(&e)),
            None => Err(ctx.type_error("bluetooth.disconnect expects a device address string")),
        }
    });
    let p5 = Arc::clone(platform);
    let pair = host.ctx().new_local_fn("pair", move |ctx, args| {
        match ctx.with_str(args.get(0), |addr| p5.bluetooth_pair(addr)) {
            Some(Ok(s)) => Ok(ctx.new_str(&s)),
            Some(Err(e)) => Err(ctx.error(&e)),
            None => Err(ctx.type_error("bluetooth.pair expects a device address string")),
        }
    });
    let p6 = Arc::clone(platform);
    let holder_owned = holder.to_owned();
    let discover = host.ctx().new_local_fn("discover", move |ctx, args| {
        let on = args.get(0).as_bool().unwrap_or(false);
        p6.bluetooth_discover(&holder_owned, on)
            .map(|()| Val::NULL)
            .map_err(|e| ctx.error(&e))
    });
    let p7 = Arc::clone(platform);
    let request_access = host.ctx().new_local_fn("requestAccess", move |ctx, _args| {
        match p7.bluetooth_request_access() {
            Ok(s) => Ok(ctx.new_str(&s)),
            Err(e) => Err(ctx.error(&e)),
        }
    });
    host.ctx().obj_set_str(obj, "snapshot", snapshot);
    host.ctx().obj_set_str(obj, "setPower", set_power);
    host.ctx().obj_set_str(obj, "connect", connect);
    host.ctx().obj_set_str(obj, "disconnect", disconnect);
    host.ctx().obj_set_str(obj, "pair", pair);
    host.ctx().obj_set_str(obj, "discover", discover);
    host.ctx().obj_set_str(obj, "requestAccess", request_access);
    host.register_module("@gary/bluetooth", obj);
    Ok(())
}

pub(crate) fn bind_nowplaying(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(8);
    let p1 = Arc::clone(platform);
    let get = host.ctx().new_local_fn("get", move |ctx, _args| {
        serialize_to_val(ctx, &p1.now_playing_snapshot())
    });
    let p2 = Arc::clone(platform);
    let cmd = host.ctx().new_local_fn("command", move |ctx, args| {
        let mc = match ctx.with_str(args.get(0), |raw| match MediaCommand::parse(raw) {
            Some(mc) => Ok(mc),
            None => Err(raw.to_owned()),
        }) {
            Some(Ok(mc)) => mc,
            Some(Err(raw)) => return Err(ctx.error(&format!("unknown media command \"{raw}\""))),
            None => {
                return Err(
                    ctx.type_error("nowplaying.command expects play|pause|toggle|next|previous")
                );
            }
        };
        Ok(Val::from(p2.send_media_command(mc)))
    });
    host.ctx().obj_set_str(obj, "get", get);
    host.ctx().obj_set_str(obj, "command", cmd);
    for (name, action) in [
        ("play", MediaCommand::Play),
        ("pause", MediaCommand::Pause),
        ("toggle", MediaCommand::Toggle),
        ("next", MediaCommand::Next),
        ("previous", MediaCommand::Previous),
    ] {
        let p = Arc::clone(platform);
        let f = host.ctx().new_local_fn(name, move |_ctx, _args| {
            Ok(Val::from(p.send_media_command(action)))
        });
        host.ctx().obj_set_str(obj, name, f);
    }
    let p_seek = Arc::clone(platform);
    let seek = host.ctx().new_local_fn("seek", move |ctx, args| {
        let Some(secs) = args.get(0).as_f64() else {
            return Err(ctx.type_error("nowplaying.seek expects seconds number"));
        };
        Ok(Val::from(p_seek.seek_media(secs)))
    });
    host.ctx().obj_set_str(obj, "seek", seek);
    host.register_module("@gary/nowplaying", obj);
    Ok(())
}

pub(crate) fn bind_vision(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(2);
    let p1 = Arc::clone(platform);
    let read_text = host.ctx().new_local_fn("readText", move |ctx, args| {
        match ctx.with_str(args.get(0), |path| p1.vision_read_text(path)) {
            Some(Ok(text)) => Ok(ctx.new_str(&text)),
            Some(Err(e)) => Err(ctx.error(&e)),
            None => Err(ctx.type_error("vision.readText expects an image file path")),
        }
    });
    let p2 = Arc::clone(platform);
    let read_codes = host.ctx().new_local_fn("readCodes", move |ctx, args| {
        match ctx.with_str(args.get(0), |path| p2.vision_read_codes(path)) {
            Some(Ok(codes)) => serialize_to_val(ctx, &codes),
            Some(Err(e)) => Err(ctx.error(&e)),
            None => Err(ctx.type_error("vision.readCodes expects an image file path")),
        }
    });
    host.ctx().obj_set_str(obj, "readText", read_text);
    host.ctx().obj_set_str(obj, "readCodes", read_codes);
    host.register_module("@gary/vision", obj);
    Ok(())
}

pub(crate) fn bind_wallpaper(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(2);
    let p1 = Arc::clone(platform);
    let get = host.ctx().new_local_fn("get", move |ctx, _args| {
        serialize_to_val(ctx, &p1.get_wallpapers())
    });
    let p2 = Arc::clone(platform);
    let set = host.ctx().new_local_fn("set", move |ctx, args| {
        let display = ctx
            .with_str(args.get(1), |raw| DisplayId::parse(raw).ok())
            .flatten();
        match ctx.with_str(args.get(0), |path| p2.set_wallpaper(path, display.as_ref())) {
            Some(Ok(())) => serialize_to_val(ctx, &p2.get_wallpapers()),
            Some(Err(e)) => Err(ctx.error(&e)),
            None => Err(ctx.type_error("wallpaper.set expects a file path string")),
        }
    });
    host.ctx().obj_set_str(obj, "get", get);
    host.ctx().obj_set_str(obj, "set", set);
    host.register_module("@gary/wallpaper", obj);
    Ok(())
}

pub(crate) fn bind_colorpicker(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(1);
    let p = Arc::clone(platform);
    let pick = host
        .ctx()
        .new_local_fn("pick", move |ctx, _args| match p.pick_color() {
            Ok(Some(hex)) => Ok(ctx.new_str(&hex)),
            Ok(None) => Ok(Val::NULL),
            Err(e) => Err(ctx.error(&e)),
        });
    host.ctx().obj_set_str(obj, "pick", pick);
    host.register_module("@gary/colorpicker", obj);
    Ok(())
}
