//! System, network, notification, calendar, tray, and subprocess host module bindings.

use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::serialize_to_js as serialize_to_val;
use gary_types::{
    AwakeMode, NotificationPost, Platform, PowerAction, TrayPressButton, TrayPressOptions,
};
use rune_psychoscript::{Host, JsResult, Val};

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
        let mode = match ctx.with_str(args.get(0), AwakeMode::parse) {
            Some(Some(mode)) => mode,
            Some(None) => {
                return Err(ctx.error("mode must be \"off\", \"system\", or \"display\""));
            }
            None => {
                return Err(
                    ctx.type_error("power.stayAwake expects \"off\", \"system\", or \"display\"")
                );
            }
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
                Ok(res) => serialize_to_val(ctx, &res),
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
        let arg = args.get(0);
        let (title, subtitle, body, sound) =
            if let Some(title) = ctx.with_str(arg, |s| s.to_owned()) {
                let body = ctx.with_str(args.get(1), |s| s.to_owned());
                (title, None, body, false)
            } else {
                let Some(title) = ctx
                    .obj_get_str(arg, "title")
                    .and_then(|v| ctx.with_str(v, |s| s.to_owned()))
                else {
                    return Err(
                        ctx.type_error("notify.post expects { title, subtitle?, body?, sound? }")
                    );
                };
                let subtitle = ctx
                    .obj_get_str(arg, "subtitle")
                    .and_then(|v| ctx.with_str(v, |s| s.to_owned()));
                let body = ctx
                    .obj_get_str(arg, "body")
                    .and_then(|v| ctx.with_str(v, |s| s.to_owned()));
                let sound = ctx
                    .obj_get_str(arg, "sound")
                    .and_then(Val::as_bool)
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

pub(crate) fn bind_wifi(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(6);
    let p1 = Arc::clone(platform);
    let info = host.ctx().new_local_fn("info", move |ctx, _args| {
        serialize_to_val(ctx, &p1.wifi_snapshot())
    });
    let p2 = Arc::clone(platform);
    let set_power = host.ctx().new_local_fn("setPower", move |ctx, args| {
        let on = args.get(0).as_bool().unwrap_or(false);
        p2.wifi_set_power(on)
            .map(|()| Val::NULL)
            .map_err(|e| ctx.error(&e))
    });
    let p3 = Arc::clone(platform);
    let scan = host
        .ctx()
        .new_local_fn("scan", move |ctx, _args| match p3.wifi_scan() {
            Ok(nets) => serialize_to_val(ctx, &nets),
            Err(e) => Err(ctx.error(&e)),
        });
    let p4 = Arc::clone(platform);
    let join = host.ctx().new_local_fn("join", move |ctx, args| {
        let password = ctx.with_str(args.get(1), |s| s.to_owned());
        match ctx.with_str(args.get(0), |ssid| p4.wifi_join(ssid, password.as_deref())) {
            Some(Ok(s)) => Ok(ctx.new_str(&s)),
            Some(Err(e)) => Err(ctx.error(&e)),
            None => Err(ctx.type_error("wifi.join expects an SSID string")),
        }
    });
    let p5 = Arc::clone(platform);
    let forget = host.ctx().new_local_fn("forget", move |ctx, args| {
        match ctx.with_str(args.get(0), |ssid| p5.wifi_forget(ssid)) {
            Some(Ok(s)) => Ok(ctx.new_str(&s)),
            Some(Err(e)) => Err(ctx.error(&e)),
            None => Err(ctx.type_error("wifi.forget expects an SSID string")),
        }
    });
    let p6 = Arc::clone(platform);
    let req_loc = host
        .ctx()
        .new_local_fn("requestLocation", move |ctx, _args| {
            match p6.wifi_request_location() {
                Ok(s) => Ok(ctx.new_str(&s)),
                Err(e) => Err(ctx.error(&e)),
            }
        });
    host.ctx().obj_set_str(obj, "info", info);
    host.ctx().obj_set_str(obj, "setPower", set_power);
    host.ctx().obj_set_str(obj, "scan", scan);
    host.ctx().obj_set_str(obj, "join", join);
    host.ctx().obj_set_str(obj, "forget", forget);
    host.ctx().obj_set_str(obj, "requestLocation", req_loc);
    host.register_module("@gary/wifi", obj);
    Ok(())
}

pub(crate) fn bind_exec(host: &mut Host<'_>, wake: Arc<dyn Fn() + Send + Sync>) -> JsResult<()> {
    let obj = host.ctx().new_object(2);
    let exec = host.ctx().new_local_fn("exec", move |ctx, args| {
        let (prog, rest) = crate::spawn::parse_argv(ctx, args.get(0), "exec.exec")?;
        let opts = args.get(1);
        let stdin_bytes = ctx
            .obj_get_str(opts, "stdin")
            .and_then(|v| ctx.with_str(v, |s| s.as_bytes().to_vec()));
        let timeout_ms = ctx
            .obj_get_str(opts, "timeoutMs")
            .and_then(|v| v.as_i64())
            .and_then(|v| u64::try_from(v).ok())
            .unwrap_or(30_000)
            .clamp(50, 60_000);

        let effective_path = crate::spawn::resolve_spawn_path_from_env(None);
        let resolved_prog = crate::spawn::resolve_program_in_path(&prog, &effective_path, None)
            .unwrap_or_else(|| std::path::PathBuf::from(&prog));

        let mut cmd = Command::new(resolved_prog);
        cmd.args(rest)
            .process_group(0)
            .env("PATH", &effective_path)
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
        let pgid = child.id();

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
                        crate::spawn::terminate_process_group(pgid);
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

        // Kill descendants that may still hold stdout/stderr pipes open before joining readers.
        crate::spawn::terminate_process_group(pgid);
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
                let out = ctx.new_object(3);
                ctx.obj_set_str(out, "status", Val::from(st.code().unwrap_or(-1)));
                let stdout_text = String::from_utf8_lossy(&stdout);
                let stderr_text = String::from_utf8_lossy(&stderr);
                let stdout_val = ctx.new_str(&stdout_text);
                let stderr_val = ctx.new_str(&stderr_text);
                ctx.obj_set_str(out, "stdout", stdout_val);
                ctx.obj_set_str(out, "stderr", stderr_val);
                Ok(out)
            }
            Err(msg) => Err(ctx.error(&msg)),
        }
    });
    let spawn = crate::spawn::make_spawn_fn(host, wake);
    host.ctx().obj_set_str(obj, "exec", exec);
    host.ctx().obj_set_str(obj, "spawn", spawn);
    host.register_module("@gary/exec", obj);
    Ok(())
}

pub(crate) fn bind_network(host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(1);
    let fetch = host.ctx().new_local_fn("fetch", move |ctx, args| {
        let url_val = args.get(0);
        let Some(valid_url) = ctx.with_str(url_val, |url| {
            url.starts_with("https://") || url.starts_with("http://")
        }) else {
            return Err(ctx.type_error("network.fetch expects a URL string"));
        };
        if !valid_url {
            return Err(ctx.error("network.fetch allows only http:// and https:// URLs"));
        }
        let opts = args.get(1);
        let method = ctx
            .obj_get_str(opts, "method")
            .and_then(|v| ctx.with_str(v, |s| s.to_owned()))
            .unwrap_or_else(|| "GET".to_owned());
        let mut cmd = Command::new("/usr/bin/curl");
        cmd.args([
            "--silent",
            "--show-error",
            "--max-time",
            "15",
            "--request",
            method.as_str(),
            "--write-out",
            "\n%{http_code}",
        ]);
        if let Some(headers) = ctx.obj_get_str(opts, "headers")
            && ctx.is_plain_object(headers)
        {
            ctx.obj_for_each(headers, |k, v| {
                ctx.with_str(v, |vs| {
                    cmd.arg("--header").arg(format!("{k}: {vs}"));
                });
            });
        }
        if let Some(body) = ctx.obj_get_str(opts, "body") {
            ctx.with_str(body, |body| {
                cmd.arg("--data-raw").arg(body);
            });
        }
        if ctx
            .with_str(url_val, |url| {
                cmd.arg(url);
            })
            .is_none()
        {
            return Err(ctx.type_error("network.fetch expects a URL string"));
        }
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
        let res = ctx.new_object(2);
        ctx.obj_set_str(res, "status", Val::from(i64::from(status)));
        let text_val = ctx.new_str(text);
        ctx.obj_set_str(res, "text", text_val);
        Ok(res)
    });
    host.ctx().obj_set_str(obj, "fetch", fetch);
    host.register_module("@gary/network", obj);
    Ok(())
}

pub(crate) fn bind_calendar(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(3);
    let p1 = Arc::clone(platform);
    let snap = host.ctx().new_local_fn("snapshot", move |ctx, _args| {
        serialize_to_val(ctx, &p1.calendar_snapshot())
    });
    let p2 = Arc::clone(platform);
    let calendars =
        host.ctx()
            .new_local_fn("calendars", move |ctx, _args| match p2.calendar_list() {
                Ok(list) => serialize_to_val(ctx, &list),
                Err(e) => Err(ctx.error(&e)),
            });
    let p3 = Arc::clone(platform);
    let events = host.ctx().new_local_fn("events", move |ctx, args| {
        let Some(start) = args.get(0).as_f64() else {
            return Err(ctx.type_error("calendar.events expects (startMs, endMs) numbers"));
        };
        let Some(end) = args.get(1).as_f64() else {
            return Err(ctx.type_error("calendar.events expects (startMs, endMs) numbers"));
        };
        if !start.is_finite() || !end.is_finite() {
            return Err(ctx.error("calendar.events timestamps must be finite"));
        }
        match p3.calendar_events(start.round() as i64, end.round() as i64) {
            Ok(list) => serialize_to_val(ctx, &list),
            Err(e) => Err(ctx.error(&e)),
        }
    });
    host.ctx().obj_set_str(obj, "snapshot", snap);
    host.ctx().obj_set_str(obj, "calendars", calendars);
    host.ctx().obj_set_str(obj, "events", events);
    host.register_module("@gary/calendar", obj);
    Ok(())
}

pub(crate) fn bind_tray(platform: &Arc<dyn Platform>, host: &mut Host<'_>) -> JsResult<()> {
    let obj = host.ctx().new_object(2);
    let p1 = Arc::clone(platform);
    let snap = host.ctx().new_local_fn("snapshot", move |ctx, _args| {
        serialize_to_val(ctx, &p1.tray_snapshot())
    });
    let p2 = Arc::clone(platform);
    let press = host.ctx().new_local_fn("press", move |ctx, args| {
        let id_val = args.get(0);
        let opts_val = args.get(1);
        let button = match ctx
            .obj_get_str(opts_val, "button")
            .and_then(|v| ctx.with_str(v, |raw| if raw == "right" { Some(()) } else { None }))
        {
            Some(Some(())) => TrayPressButton::Right,
            _ => TrayPressButton::Left,
        };
        let mut modifiers = Vec::new();
        if let Some(mods_val) = ctx.obj_get_str(opts_val, "modifiers")
            && ctx.is_array(mods_val)
        {
            let len = ctx.array_len(mods_val).unwrap_or(0);
            for index in 0..len {
                let item = ctx.array_get(mods_val, index).unwrap_or(Val::UNDEFINED);
                if let Some(modifier) = ctx.with_str(item, |s| s.to_owned()) {
                    modifiers.push(modifier);
                }
            }
        }
        let opts = TrayPressOptions { button, modifiers };
        let opened = match ctx.with_str(id_val, |id| p2.tray_press(id, &opts)) {
            Some(Ok(opened)) => opened,
            Some(Err(e)) => return Err(ctx.error(&e)),
            None => return Err(ctx.type_error("tray.press expects an item id string")),
        };
        let out = ctx.new_object(2);
        ctx.obj_set_str(out, "id", id_val);
        ctx.obj_set_str(out, "opened", Val::from(opened));
        Ok(out)
    });
    host.ctx().obj_set_str(obj, "snapshot", snap);
    host.ctx().obj_set_str(obj, "press", press);
    host.register_module("@gary/tray", obj);
    Ok(())
}
