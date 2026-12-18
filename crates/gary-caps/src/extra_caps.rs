//! Host module bindings for desktop, hardware, media, vision, network, and subprocess capabilities.

use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gary_types::{
    AudioScope, AwakeMode, DisplayId, MediaCommand, NotificationPost, Platform, PowerAction,
};
use rune_psychoscript::{Data, Host, JsResult, Val};

pub(crate) fn to_data(value: &impl serde::Serialize) -> Data {
    let json = serde_json::to_value(value).unwrap_or(serde_json::Value::Null);
    Data::from_json(&json)
}

pub(crate) fn bind_apps(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(5);

    let p1 = Arc::clone(platform);
    let running = host.ctx().new_local_fn("running", move |ctx, _args| {
        Ok(to_data(&p1.apps_snapshot()).to_val(ctx))
    });

    let p2 = Arc::clone(platform);
    let installed = host.ctx().new_local_fn("installed", move |ctx, _args| {
        Ok(to_data(&p2.installed_apps()).to_val(ctx))
    });

    let p3 = Arc::clone(platform);
    let launch = host.ctx().new_local_fn("launch", move |ctx, args| {
        let Some(target) = ctx.as_str(args.get(0)) else {
            return Err(ctx.type_error("apps.launch expects an application name or bundle ID"));
        };
        match p3.launch_app(&target) {
            Ok(info) => Ok(to_data(&info).to_val(ctx)),
            Err(e) => Err(ctx.error(&e)),
        }
    });

    let p4 = Arc::clone(platform);
    let activate = host.ctx().new_local_fn("activate", move |ctx, args| {
        let Some(target) = ctx.as_str(args.get(0)) else {
            return Err(ctx.type_error("apps.activate expects an application name or bundle ID"));
        };
        match p4.activate_app(&target) {
            Ok(info) => Ok(to_data(&info).to_val(ctx)),
            Err(e) => Err(ctx.error(&e)),
        }
    });

    let p5 = Arc::clone(platform);
    let quit = host.ctx().new_local_fn("quit", move |ctx, args| {
        let Some(target) = ctx.as_str(args.get(0)) else {
            return Err(ctx.type_error("apps.quit expects an application name or bundle ID"));
        };
        let asked = p5.quit_app(&target);
        Ok(to_data(&serde_json::json!({ "asked": asked })).to_val(ctx))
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
    let obj = host.ctx().new_object(4);

    let p1 = Arc::clone(platform);
    let snapshot = host.ctx().new_local_fn("snapshot", move |ctx, _args| {
        Ok(to_data(&p1.audio_snapshot()).to_val(ctx))
    });

    let p2 = Arc::clone(platform);
    let set_volume = host.ctx().new_local_fn("setVolume", move |ctx, args| {
        let vol = Data::from_val(ctx, args.get(0))
            .as_f64()
            .unwrap_or(0.5)
            .clamp(0.0, 1.0) as f32;
        let scope = ctx
            .as_str(args.get(1))
            .and_then(|s| AudioScope::parse(&s))
            .unwrap_or(AudioScope::Output);
        Ok(Val::from(p2.set_audio_volume(scope, vol)))
    });

    let p3 = Arc::clone(platform);
    let set_muted = host.ctx().new_local_fn("setMuted", move |ctx, args| {
        let muted = matches!(Data::from_val(ctx, args.get(0)), Data::Bool(true));
        let scope = ctx
            .as_str(args.get(1))
            .and_then(|s| AudioScope::parse(&s))
            .unwrap_or(AudioScope::Output);
        Ok(Val::from(p3.set_audio_muted(scope, muted)))
    });

    let p4 = Arc::clone(platform);
    let set_default = host
        .ctx()
        .new_local_fn("setDefaultDevice", move |ctx, args| {
            let Some(id) = ctx.as_str(args.get(0)) else {
                return Err(ctx.type_error("audio.setDefaultDevice expects a device ID string"));
            };
            let scope = ctx
                .as_str(args.get(1))
                .and_then(|s| AudioScope::parse(&s))
                .unwrap_or(AudioScope::Output);
            Ok(Val::from(p4.set_default_audio_device(scope, &id)))
        });

    host.ctx().obj_set_str(obj, "snapshot", snapshot);
    host.ctx().obj_set_str(obj, "setVolume", set_volume);
    host.ctx().obj_set_str(obj, "setMuted", set_muted);
    host.ctx().obj_set_str(obj, "setDefaultDevice", set_default);
    host.register_module("@gary/audio", obj);
    Ok(())
}

pub(crate) fn bind_bluetooth(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(2);
    let p1 = Arc::clone(platform);
    let snapshot = host.ctx().new_local_fn("snapshot", move |ctx, _args| {
        Ok(to_data(&p1.bluetooth_snapshot()).to_val(ctx))
    });
    let p2 = Arc::clone(platform);
    let set_power = host.ctx().new_local_fn("setPower", move |ctx, args| {
        let on = matches!(Data::from_val(ctx, args.get(0)), Data::Bool(true));
        Ok(Val::from(p2.set_bluetooth_power(on)))
    });
    host.ctx().obj_set_str(obj, "snapshot", snapshot);
    host.ctx().obj_set_str(obj, "setPower", set_power);
    host.register_module("@gary/bluetooth", obj);
    Ok(())
}

pub(crate) fn bind_power(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(6);
    for (name, action) in [
        ("sleep", PowerAction::Sleep),
        ("lock", PowerAction::Lock),
        ("restart", PowerAction::Restart),
        ("shutDown", PowerAction::ShutDown),
        ("logOut", PowerAction::LogOut),
    ] {
        let p = Arc::clone(platform);
        let f = host.ctx().new_local_fn(name, move |ctx, _args| {
            p.power_action(action)
                .map(|()| Val::NULL)
                .map_err(|e| ctx.error(&e))
        });
        host.ctx().obj_set_str(obj, name, f);
    }

    let p_awake = Arc::clone(platform);
    let stay_awake = host.ctx().new_local_fn("stayAwake", move |ctx, args| {
        let raw = ctx.as_str(args.get(0)).ok_or_else(|| {
            ctx.type_error("power.stayAwake expects \"off\", \"system\", or \"display\"")
        })?;
        let Some(mode) = AwakeMode::parse(&raw) else {
            return Err(ctx.error("mode must be \"off\", \"system\", or \"display\""));
        };
        p_awake
            .set_stay_awake(mode)
            .map(|()| Val::NULL)
            .map_err(|e| ctx.error(&e))
    });
    host.ctx().obj_set_str(obj, "stayAwake", stay_awake);
    host.register_module("@gary/power", obj);
    Ok(())
}

pub(crate) fn bind_paste(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(1);
    let p = Arc::clone(platform);
    let paste =
        host.ctx()
            .new_local_fn("paste", move |ctx, _args| match p.paste_into_frontmost() {
                Ok(res) => Ok(to_data(&res).to_val(ctx)),
                Err(e) => Err(ctx.error(&e)),
            });
    host.ctx().obj_set_str(obj, "paste", paste);
    host.register_module("@gary/paste", obj);
    Ok(())
}

pub(crate) fn bind_notify(
    module: &str,
    platform: &Arc<dyn Platform>,
    host: &mut Host<'_>,
) -> JsResult<()> {
    let obj = host.ctx().new_object(1);
    let p1 = Arc::clone(platform);
    let post = host.ctx().new_local_fn("post", move |ctx, args| {
        let raw = Data::from_val(ctx, args.get(0)).to_json();
        let (title, subtitle, body, sound) = if let Some(s) = raw.as_str() {
            (s.to_owned(), None, ctx.as_str(args.get(1)), false)
        } else {
            let title = raw
                .get("title")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| {
                    ctx.type_error("notify.post expects { title, subtitle?, body?, sound? }")
                })?
                .to_owned();
            let subtitle = raw
                .get("subtitle")
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned);
            let body = raw
                .get("body")
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned);
            let sound = raw
                .get("sound")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            (title, subtitle, body, sound)
        };
        let req = NotificationPost {
            title,
            subtitle,
            body,
            sound,
        };
        p1.post_notification(&req)
            .map(|()| Val::NULL)
            .map_err(|e| ctx.error(&e))
    });
    host.ctx().obj_set_str(obj, "post", post);
    host.register_module(module, obj);
    Ok(())
}

pub(crate) fn bind_nowplaying(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(8);
    let p1 = Arc::clone(platform);
    let get = host.ctx().new_local_fn("get", move |ctx, _args| {
        Ok(to_data(&p1.now_playing_snapshot()).to_val(ctx))
    });
    let p2 = Arc::clone(platform);
    let cmd = host.ctx().new_local_fn("command", move |ctx, args| {
        let Some(raw) = ctx.as_str(args.get(0)) else {
            return Err(
                ctx.type_error("nowplaying.command expects play|pause|toggle|next|previous")
            );
        };
        let Some(mc) = MediaCommand::parse(&raw) else {
            return Err(ctx.error(&format!("unknown media command \"{raw}\"")));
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
        let secs = Data::from_val(ctx, args.get(0))
            .as_f64()
            .ok_or_else(|| ctx.type_error("nowplaying.seek expects seconds number"))?;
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
        let Some(path) = ctx.as_str(args.get(0)) else {
            return Err(ctx.type_error("vision.readText expects an image file path"));
        };
        match p1.vision_read_text(&path) {
            Ok(text) => Ok(ctx.new_str(&text)),
            Err(e) => Err(ctx.error(&e)),
        }
    });
    let p2 = Arc::clone(platform);
    let read_codes = host.ctx().new_local_fn("readCodes", move |ctx, args| {
        let Some(path) = ctx.as_str(args.get(0)) else {
            return Err(ctx.type_error("vision.readCodes expects an image file path"));
        };
        match p2.vision_read_codes(&path) {
            Ok(codes) => Ok(to_data(&codes).to_val(ctx)),
            Err(e) => Err(ctx.error(&e)),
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
        Ok(to_data(&p1.get_wallpapers()).to_val(ctx))
    });
    let p2 = Arc::clone(platform);
    let set = host.ctx().new_local_fn("set", move |ctx, args| {
        let Some(path) = ctx.as_str(args.get(0)) else {
            return Err(ctx.type_error("wallpaper.set expects a file path string"));
        };
        let display = ctx
            .as_str(args.get(1))
            .and_then(|raw| DisplayId::parse(raw).ok());
        match p2.set_wallpaper(&path, display.as_ref()) {
            Ok(()) => Ok(to_data(&p2.get_wallpapers()).to_val(ctx)),
            Err(e) => Err(ctx.error(&e)),
        }
    });
    host.ctx().obj_set_str(obj, "get", get);
    host.ctx().obj_set_str(obj, "set", set);
    host.register_module("@gary/wallpaper", obj);
    Ok(())
}

pub(crate) fn bind_wifi(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(1);
    let p = Arc::clone(platform);
    let info = host.ctx().new_local_fn("info", move |ctx, _args| {
        Ok(to_data(&p.wifi_snapshot()).to_val(ctx))
    });
    host.ctx().obj_set_str(obj, "info", info);
    host.register_module("@gary/wifi", obj);
    Ok(())
}

pub(crate) fn bind_exec(host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(2);
    let exec = host.ctx().new_local_fn("exec", move |ctx, args| {
        let argv_json = Data::from_val(ctx, args.get(0)).to_json();
        let Some(arr) = argv_json.as_array() else {
            return Err(ctx.type_error("exec.exec expects a non-empty string[] argv"));
        };
        let mut argv = Vec::with_capacity(arr.len());
        for item in arr {
            let Some(s) = item.as_str() else {
                return Err(ctx.type_error("exec.exec argv elements must be strings"));
            };
            argv.push(s.to_owned());
        }
        let Some((prog, rest)) = argv.split_first() else {
            return Err(ctx.error("exec.exec argv must not be empty"));
        };
        let opts = Data::from_val(ctx, args.get(1)).to_json();
        let stdin_bytes = opts
            .get("stdin")
            .and_then(serde_json::Value::as_str)
            .map(|s| s.as_bytes().to_vec());
        let timeout_ms = opts
            .get("timeoutMs")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(30_000)
            .clamp(50, 60_000);

        let mut cmd = Command::new(prog);
        cmd.args(rest)
            .process_group(0)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(if stdin_bytes.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            });
        let mut child = cmd
            .spawn()
            .map_err(|e| ctx.error(&format!("exec failed: {e}")))?;

        // Drain stdout/stderr and feed stdin concurrently so large inputs (>64 KB) never deadlock.
        let stdin_handle = stdin_bytes.and_then(|bytes| {
            child.stdin.take().map(|mut stdin| {
                std::thread::spawn(move || {
                    drop(stdin.write_all(&bytes));
                })
            })
        });
        let stdout_handle = child.stdout.take().map(|mut r| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                drop(r.read_to_end(&mut buf));
                buf
            })
        });
        let stderr_handle = child.stderr.take().map(|mut r| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                drop(r.read_to_end(&mut buf));
                buf
            })
        });

        #[expect(
            clippy::disallowed_methods,
            reason = "exec capability enforces bounded subprocess timeout against monotonic clock"
        )]
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Ok(st),
                Ok(None) => {
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "exec capability checks subprocess deadline"
                    )]
                    let now = Instant::now();
                    if now >= deadline {
                        // Terminate entire process group (-pgid) so grandchildren never orphan.
                        let pgid = child.id();
                        drop(
                            Command::new("/bin/kill")
                                .args(["-9", &format!("-{pgid}")])
                                .status(),
                        );
                        drop(child.kill());
                        drop(child.wait());
                        break Err(format!("exec timed out after {timeout_ms}ms"));
                    }
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "exec capability polls subprocess exit without busy spinning"
                    )]
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => break Err(format!("exec wait failed: {e}")),
            }
        };

        if let Some(h) = stdin_handle {
            drop(h.join());
        }
        let stdout = stdout_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        let stderr = stderr_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();

        match status {
            Ok(st) => {
                let res = serde_json::json!({
                    "status": st.code().unwrap_or(-1),
                    "stdout": String::from_utf8_lossy(&stdout),
                    "stderr": String::from_utf8_lossy(&stderr),
                });
                Ok(Data::from_json(&res).to_val(ctx))
            }
            Err(msg) => Err(ctx.error(&msg)),
        }
    });
    let spawn = crate::spawn::make_spawn_fn(host);
    host.ctx().obj_set_str(obj, "exec", exec);
    host.ctx().obj_set_str(obj, "spawn", spawn);
    host.register_module("@gary/exec", obj);
    Ok(())
}

pub(crate) fn bind_network(host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(1);
    let fetch = host.ctx().new_local_fn("fetch", move |ctx, args| {
        let Some(url) = ctx.as_str(args.get(0)) else {
            return Err(ctx.type_error("network.fetch expects a URL string"));
        };
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(ctx.error("network.fetch allows only http:// and https:// URLs"));
        }
        let opts = Data::from_val(ctx, args.get(1)).to_json();
        let method = opts
            .get("method")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("GET");
        let mut cmd = Command::new("/usr/bin/curl");
        cmd.args([
            "--silent",
            "--show-error",
            "--max-time",
            "15",
            "--request",
            method,
            "--write-out",
            "\n%{http_code}",
        ]);
        if let Some(headers) = opts.get("headers").and_then(serde_json::Value::as_object) {
            for (k, v) in headers {
                if let Some(vs) = v.as_str() {
                    cmd.arg("--header").arg(format!("{k}: {vs}"));
                }
            }
        }
        if let Some(body) = opts.get("body").and_then(serde_json::Value::as_str) {
            cmd.arg("--data-raw").arg(body);
        }
        cmd.arg(&url);
        let out = cmd
            .output()
            .map_err(|e| ctx.error(&format!("fetch failed: {e}")))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(ctx.error(&format!("fetch failed: {}", err.trim())));
        }
        let raw = String::from_utf8_lossy(&out.stdout);
        let (text, status) = match raw.rsplit_once('\n') {
            Some((body, code)) => (body, code.trim().parse::<u16>().unwrap_or(0)),
            None => (raw.as_ref(), 0),
        };
        let res = serde_json::json!({ "status": status, "text": text });
        Ok(Data::from_json(&res).to_val(ctx))
    });
    host.ctx().obj_set_str(obj, "fetch", fetch);
    host.register_module("@gary/network", obj);
    Ok(())
}

pub(crate) fn bind_calendar(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(3);
    let p1 = Arc::clone(platform);
    let snap = host.ctx().new_local_fn("snapshot", move |ctx, _args| {
        Ok(to_data(&p1.calendar_snapshot()).to_val(ctx))
    });
    let p2 = Arc::clone(platform);
    let calendars = host.ctx().new_local_fn("calendars", move |ctx, _args| {
        p2.calendar_list()
            .map(|list| to_data(&list).to_val(ctx))
            .map_err(|e| ctx.error(&e))
    });
    let p3 = Arc::clone(platform);
    let events = host.ctx().new_local_fn("events", move |ctx, args| {
        let start = Data::from_val(ctx, args.get(0))
            .as_f64()
            .ok_or_else(|| ctx.type_error("calendar.events expects (startMs, endMs) numbers"))?;
        let end = Data::from_val(ctx, args.get(1))
            .as_f64()
            .ok_or_else(|| ctx.type_error("calendar.events expects (startMs, endMs) numbers"))?;
        if !start.is_finite() || !end.is_finite() {
            return Err(ctx.error("calendar.events timestamps must be finite"));
        }
        p3.calendar_events(start.round() as i64, end.round() as i64)
            .map(|list| to_data(&list).to_val(ctx))
            .map_err(|e| ctx.error(&e))
    });
    host.ctx().obj_set_str(obj, "snapshot", snap);
    host.ctx().obj_set_str(obj, "calendars", calendars);
    host.ctx().obj_set_str(obj, "events", events);
    host.register_module("@gary/calendar", obj);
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

pub(crate) fn bind_tray(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(2);
    let p1 = Arc::clone(platform);
    let snap = host.ctx().new_local_fn("snapshot", move |ctx, _args| {
        Ok(to_data(&p1.tray_snapshot()).to_val(ctx))
    });
    let p2 = Arc::clone(platform);
    let press = host.ctx().new_local_fn("press", move |ctx, args| {
        let Some(id) = ctx.as_str(args.get(0)) else {
            return Err(ctx.type_error("tray.press expects an item id string"));
        };
        let raw_opts = Data::from_val(ctx, args.get(1)).to_json();
        let button = match raw_opts.get("button").and_then(serde_json::Value::as_str) {
            Some("right") => gary_types::TrayPressButton::Right,
            _ => gary_types::TrayPressButton::Left,
        };
        let modifiers = raw_opts
            .get("modifiers")
            .and_then(serde_json::Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let opts = gary_types::TrayPressOptions { button, modifiers };
        p2.tray_press(&id, &opts)
            .map(|opened| {
                Data::from_json(&serde_json::json!({ "id": id, "opened": opened })).to_val(ctx)
            })
            .map_err(|e| ctx.error(&e))
    });
    host.ctx().obj_set_str(obj, "snapshot", snap);
    host.ctx().obj_set_str(obj, "press", press);
    host.register_module("@gary/tray", obj);
    Ok(())
}
