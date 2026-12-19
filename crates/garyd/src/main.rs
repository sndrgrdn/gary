#![forbid(unsafe_code)]

//! `garyd` binary entrypoint: headless Hyper key, global hotkey, and live theme bus daemon.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gary_config::{Palette, Theme};
use gary_macos::MacosPlatform;
use gary_types::Platform;
use garyd::{PlatformEffectsSink, start_daemon};
use garyd_core::KeysConfig;

#[expect(
    clippy::disallowed_methods,
    reason = "daemon entrypoint resolves HOME/TMPDIR at the OS process boundary"
)]
fn resolve_paths() -> (PathBuf, PathBuf) {
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    let config_dir = home.join(".config").join("gary");
    let tmp = std::env::var_os("TMPDIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    (config_dir, tmp.join("garyd.sock"))
}

fn main() {
    let (config_dir, sock) = resolve_paths();
    let palette_path = config_dir.join("palette.toml");
    let palette = std::fs::read_to_string(&palette_path)
        .ok()
        .and_then(|raw| Palette::parse_toml(&raw).ok())
        .unwrap_or_default();
    let theme = Theme::from_palette(&palette);

    let keys_path = config_dir.join("keys.toml");
    let keys = std::fs::read_to_string(&keys_path)
        .ok()
        .and_then(|raw| match KeysConfig::parse_toml(&raw) {
            Ok(cfg) => Some(cfg),
            Err(err) => {
                eprintln!("garyd: {err}");
                None
            }
        })
        .unwrap_or_default();

    let platform: Arc<dyn Platform> = Arc::new(MacosPlatform::new());
    let sink = Arc::new(PlatformEffectsSink::new(platform, Some(palette_path)));
    let _handle = match start_daemon(sock.clone(), theme, keys, sink) {
        Ok(h) => h,
        Err(err) => {
            eprintln!("garyd: {err}");
            std::process::exit(1);
        }
    };
    eprintln!("garyd listening on {}", sock.display());
    loop {
        #[expect(
            clippy::disallowed_methods,
            reason = "headless daemon main thread parks until signal termination"
        )]
        std::thread::sleep(Duration::from_secs(3600));
    }
}
