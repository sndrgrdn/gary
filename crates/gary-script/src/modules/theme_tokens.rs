//! Derived theme token snapshot built directly as [`Data`] without JSON intermediates, plus
//! registration for Gary's stateless read/write core host modules.

use std::collections::BTreeMap;
use std::sync::Arc;

use gary_config::Theme;
use gary_types::Rgba;
use rune_psychoscript::{Data, Host, JsResult, Val};

use super::{HostBinder, LogRecord};

fn rgba_hex(c: Rgba, alpha: f64) -> String {
    let ch = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let a = alpha.clamp(0.0, 1.0);
    if a >= 0.999 {
        format!("#{:02x}{:02x}{:02x}", ch(c.r()), ch(c.g()), ch(c.b()))
    } else {
        format!(
            "#{:02x}{:02x}{:02x}{:02x}",
            ch(c.r()),
            ch(c.g()),
            ch(c.b()),
            ch(a)
        )
    }
}

fn mix_rgba(a: Rgba, b: Rgba, t: f64) -> Rgba {
    let k = t.clamp(0.0, 1.0);
    let inv = 1.0 - k;
    Rgba::new(
        a.r() * inv + b.r() * k,
        a.g() * inv + b.g() * k,
        a.b() * inv + b.b() * k,
        1.0,
    )
}

/// Computes the token object exposed by `@gary/theme.tokens()` directly as [`Data::Map`].
pub(super) fn compute_theme_tokens(theme: &Theme) -> Data {
    let pick = |keys: &[&str], fallback: Rgba| -> Rgba {
        for key in keys {
            if let Some(c) = theme.colors.get(*key) {
                return *c;
            }
        }
        fallback
    };
    let bg = pick(&["background"], Rgba::from_u8(24, 22, 22, 255));
    let fg = pick(&["foreground"], Rgba::from_u8(218, 220, 224, 255));
    let accent = pick(&["accent"], fg);
    let good = pick(&["green", "good"], Rgba::from_u8(138, 154, 123, 255));
    let warn = pick(&["yellow", "warn"], Rgba::from_u8(196, 178, 138, 255));
    let bad = pick(&["red", "bad"], Rgba::from_u8(196, 116, 110, 255));
    let is_dark = bg.relative_luminance() < 0.45;
    let black = Rgba::from_u8(0, 0, 0, 255);
    let white = Rgba::from_u8(255, 255, 255, 255);

    let surface_base = if is_dark {
        mix_rgba(bg, fg, 0.035)
    } else {
        mix_rgba(bg, white, 0.35)
    };
    let surface_top = if is_dark {
        mix_rgba(bg, fg, 0.075)
    } else {
        mix_rgba(bg, white, 0.55)
    };
    let surface_bottom = if is_dark {
        mix_rgba(bg, black, 0.10)
    } else {
        mix_rgba(bg, fg, 0.025)
    };
    let surface_elevated = if is_dark {
        mix_rgba(bg, fg, 0.11)
    } else {
        mix_rgba(bg, white, 0.72)
    };
    let well_base = if is_dark {
        mix_rgba(bg, black, 0.34)
    } else {
        mix_rgba(bg, fg, 0.07)
    };
    let accent_text = if accent.relative_luminance() > 0.42 {
        Rgba::from_u8(16, 16, 20, 255)
    } else {
        Rgba::from_u8(250, 250, 252, 255)
    };

    let mut tokens = BTreeMap::new();
    let mut put = |key: &str, value: Data| {
        tokens.insert(key.to_owned(), value);
    };
    put("isDark", Data::Bool(is_dark));
    put("bg", Data::String(rgba_hex(bg, 1.0)));
    put(
        "surface",
        Data::String(rgba_hex(surface_base, if is_dark { 0.95 } else { 0.97 })),
    );
    put(
        "surfaceTop",
        Data::String(rgba_hex(surface_top, if is_dark { 0.96 } else { 0.98 })),
    );
    put(
        "surfaceBottom",
        Data::String(rgba_hex(surface_bottom, if is_dark { 0.97 } else { 0.98 })),
    );
    put(
        "surfaceElevated",
        Data::String(rgba_hex(surface_elevated, 1.0)),
    );
    put(
        "well",
        Data::String(rgba_hex(well_base, if is_dark { 0.82 } else { 0.92 })),
    );
    put(
        "hover",
        Data::String(rgba_hex(fg, if is_dark { 0.075 } else { 0.055 })),
    );
    put(
        "press",
        Data::String(rgba_hex(fg, if is_dark { 0.125 } else { 0.10 })),
    );
    put(
        "selected",
        Data::String(rgba_hex(fg, if is_dark { 0.115 } else { 0.085 })),
    );
    put(
        "selectedHover",
        Data::String(rgba_hex(fg, if is_dark { 0.155 } else { 0.12 })),
    );
    put(
        "borderSubtle",
        Data::String(rgba_hex(fg, if is_dark { 0.085 } else { 0.095 })),
    );
    put(
        "border",
        Data::String(rgba_hex(fg, if is_dark { 0.145 } else { 0.155 })),
    );
    put(
        "borderStrong",
        Data::String(rgba_hex(fg, if is_dark { 0.24 } else { 0.26 })),
    );
    put("borderAccent", Data::String(rgba_hex(accent, 0.55)));
    put("fg", Data::String(rgba_hex(fg, 0.96)));
    put("fgSecondary", Data::String(rgba_hex(fg, 0.68)));
    put("fgMuted", Data::String(rgba_hex(fg, 0.48)));
    put("fgFaint", Data::String(rgba_hex(fg, 0.30)));
    put("accent", Data::String(rgba_hex(accent, 1.0)));
    put(
        "accentSoft",
        Data::String(rgba_hex(accent, if is_dark { 0.18 } else { 0.14 })),
    );
    put(
        "accentHover",
        Data::String(rgba_hex(accent, if is_dark { 0.26 } else { 0.22 })),
    );
    put("accentText", Data::String(rgba_hex(accent_text, 1.0)));
    put("good", Data::String(rgba_hex(good, 1.0)));
    put("warn", Data::String(rgba_hex(warn, 1.0)));
    put("bad", Data::String(rgba_hex(bad, 1.0)));
    put("goodSoft", Data::String(rgba_hex(good, 0.16)));
    put("warnSoft", Data::String(rgba_hex(warn, 0.16)));
    put("badSoft", Data::String(rgba_hex(bad, 0.16)));
    put("thumb", Data::String(rgba_hex(white, 0.98)));
    put("thumbBorder", Data::String(rgba_hex(black, 0.22)));
    drop(put);
    Data::Map(tokens)
}

impl HostBinder {
    pub(super) fn register_theme_module(&self, host: &mut Host<'_>) -> JsResult<()> {
        let bridge = Arc::clone(&self.bridge);
        let bridge_tokens = Arc::clone(&self.bridge);
        let obj = host.ctx().new_object(2);
        let get_fn = host.ctx().new_local_fn("get", move |ctx, _args| {
            let data = bridge
                .data
                .read()
                .map(|state| Arc::clone(&state.theme_data))
                .unwrap_or_else(|_| Arc::new(Data::Nil));
            Ok(data.to_val(ctx))
        });
        let tokens_fn = host.ctx().new_local_fn("tokens", move |ctx, _args| {
            let data = bridge_tokens
                .data
                .read()
                .map(|state| Arc::clone(&state.theme_tokens))
                .unwrap_or_else(|_| Arc::new(Data::Nil));
            Ok(data.to_val(ctx))
        });
        host.ctx().obj_set_str(obj, "get", get_fn);
        host.ctx().obj_set_str(obj, "tokens", tokens_fn);
        host.register_module("@gary/theme", obj);
        Ok(())
    }

    pub(super) fn register_config_module(&self, host: &mut Host<'_>) -> JsResult<()> {
        let bridge = Arc::clone(&self.bridge);
        let plugin1 = self.slot.plugin.clone();
        let obj = host.ctx().new_object(2);
        let get_all = host.ctx().new_local_fn("getAll", move |ctx, _args| {
            let out = ctx.new_object(4);
            if let Ok(guard) = bridge.data.read() {
                let map = guard
                    .per_plugin_settings
                    .get(&plugin1)
                    .unwrap_or(&guard.plugin_settings);
                for (key, value) in map {
                    let val = value.to_val(ctx);
                    ctx.obj_set_str(out, key, val);
                }
            }
            Ok(out)
        });
        let bridge2 = Arc::clone(&self.bridge);
        let plugin2 = self.slot.plugin.clone();
        let get_one = host.ctx().new_local_fn("get", move |ctx, args| {
            let found = ctx
                .with_str(args.get(0), |name| {
                    bridge2.data.read().ok().and_then(|state| {
                        let map = state
                            .per_plugin_settings
                            .get(&plugin2)
                            .unwrap_or(&state.plugin_settings);
                        map.get(name).cloned()
                    })
                })
                .flatten();
            match found {
                Some(data) => Ok(data.to_val(ctx)),
                None => Ok(Val::UNDEFINED),
            }
        });
        host.ctx().obj_set_str(obj, "getAll", get_all);
        host.ctx().obj_set_str(obj, "get", get_one);
        host.register_module("@gary/config", obj);
        Ok(())
    }

    pub(super) fn register_log_module(&self, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(3);
        for level in ["info", "warn", "error"] {
            let bridge = Arc::clone(&self.bridge);
            let slot = self.slot.clone();
            let f = host.ctx().new_local_fn(level, move |ctx, args| {
                let msg = ctx
                    .with_str(args.get(0), |text| text.to_owned())
                    .unwrap_or_else(|| ctx.format_val(args.get(0)));
                bridge.push_log(LogRecord {
                    slot: slot.clone(),
                    level,
                    message: msg,
                });
                Ok(Val::UNDEFINED)
            });
            host.ctx().obj_set_str(obj, level, f);
        }
        host.register_module("@gary/log", obj);
        Ok(())
    }

    pub(super) fn register_storage_module(&self, host: &mut Host<'_>) -> JsResult<()> {
        let obj = host.ctx().new_object(6);

        let b_get = Arc::clone(&self.bridge);
        let p_get = self.slot.plugin.clone();
        let get_fn = host.ctx().new_local_fn("get", move |ctx, args| {
            match ctx.with_str(args.get(0), |key| b_get.storage_get(&p_get, key)) {
                Some(Ok(Some(data))) => Ok(data.to_val(ctx)),
                Some(Ok(None)) | None => Ok(Val::UNDEFINED),
                Some(Err(error)) => Err(ctx.error(&error)),
            }
        });

        let b_set = Arc::clone(&self.bridge);
        let p_set = self.slot.plugin.clone();
        let set_fn = host.ctx().new_local_fn("set", move |ctx, args| {
            if !args.get(0).is_str() {
                return Err(ctx.type_error("storage.set expects a string key"));
            }
            let value = Arc::new(Data::from_val(ctx, args.get(1)));
            match ctx.with_str(args.get(0), |key| {
                if key.is_empty() || key.len() > 256 {
                    return Err("storage key must be 1..=256 characters".to_owned());
                }
                b_set.storage_set(&p_set, key, Arc::clone(&value))
            }) {
                Some(Ok(())) => Ok(Val::UNDEFINED),
                Some(Err(error)) => Err(ctx.error(&error)),
                None => Err(ctx.type_error("storage.set expects a string key")),
            }
        });

        let b_rem = Arc::clone(&self.bridge);
        let p_rem = self.slot.plugin.clone();
        let remove_fn = host.ctx().new_local_fn("remove", move |ctx, args| {
            match ctx.with_str(args.get(0), |key| b_rem.storage_remove(&p_rem, key)) {
                Some(Ok(removed)) => Ok(Val::from(removed)),
                Some(Err(error)) => Err(ctx.error(&error)),
                None => Ok(Val::from(false)),
            }
        });

        let b_clr = Arc::clone(&self.bridge);
        let p_clr = self.slot.plugin.clone();
        let clear_fn = host.ctx().new_local_fn("clear", move |ctx, _args| {
            b_clr
                .storage_clear(&p_clr)
                .map(|()| Val::UNDEFINED)
                .map_err(|error| ctx.error(&error))
        });

        let b_keys = Arc::clone(&self.bridge);
        let p_keys = self.slot.plugin.clone();
        let keys_fn = host.ctx().new_local_fn("keys", move |ctx, _args| {
            match b_keys.storage_keys(&p_keys) {
                Ok(keys) => {
                    let arr = ctx.new_array(keys.len());
                    for key in &keys {
                        let val = ctx.new_str(key);
                        ctx.array_push(arr, val);
                    }
                    Ok(arr)
                }
                Err(error) => Err(ctx.error(&error)),
            }
        });

        let b_all = Arc::clone(&self.bridge);
        let p_all = self.slot.plugin.clone();
        let get_all_fn = host.ctx().new_local_fn("getAll", move |ctx, _args| {
            match b_all.storage_get_all(&p_all) {
                Ok(all) => {
                    let out = ctx.new_object(all.len());
                    for (key, data) in &all {
                        let val = data.to_val(ctx);
                        ctx.obj_set_str(out, key, val);
                    }
                    Ok(out)
                }
                Err(error) => Err(ctx.error(&error)),
            }
        });

        host.ctx().obj_set_str(obj, "get", get_fn);
        host.ctx().obj_set_str(obj, "set", set_fn);
        host.ctx().obj_set_str(obj, "remove", remove_fn);
        host.ctx().obj_set_str(obj, "clear", clear_fn);
        host.ctx().obj_set_str(obj, "keys", keys_fn);
        host.ctx().obj_set_str(obj, "getAll", get_all_fn);
        host.register_module("@gary/storage", obj);
        Ok(())
    }
}
