//! Standalone CLI wrapper for `gary-theme`, delegating overlay hosting to
//! [`gary_theme::host`].

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::ExitCode;

use gary_client::default_socket_path;
use gary_theme::{
    EmbeddedThemeConfig, ExternalTargetPaths, run_headless_theme, run_standalone_theme,
};
use gary_types::Hotkey;

struct CliConfig {
    theme: EmbeddedThemeConfig,
    headless: bool,
}

fn parse_env_and_args() -> Result<Option<CliConfig>, String> {
    #[expect(
        clippy::disallowed_methods,
        reason = "reading optional runtime overrides once at the gary-theme binary boundary"
    )]
    let env_path = |key: &str| {
        std::env::var_os(key)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };

    let home = env_path("HOME").unwrap_or_else(|| PathBuf::from("/tmp"));
    let support_dir = home
        .join("Library")
        .join("Application Support")
        .join("Gary");

    let mut socket_path = env_path("GARYD_SOCKET").unwrap_or_else(default_socket_path);
    let theme_dirs = env_path("GARY_THEMES_DIR").map(|override_dir| vec![override_dir]);
    let palette_path = env_path("GARY_PALETTE_PATH");

    let ghostty_override = env_path("GARY_THEME_GHOSTTY_PATH");
    let neovim_override = env_path("GARY_THEME_NEOVIM_PATH");
    let targets = if ghostty_override.is_some() || neovim_override.is_some() {
        let mut discovered = ExternalTargetPaths::discover_defaults(&home, &support_dir);
        if let Some(p) = ghostty_override {
            discovered.ghostty = Some(p);
        }
        if let Some(p) = neovim_override {
            discovered.neovim = Some(p);
        }
        Some(discovered)
    } else {
        None
    };

    let mut hotkey_spec: Option<String> = None;
    let mut open = false;
    let mut headless = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "Usage: gary-theme [--hotkey <SPEC>] [--socket <PATH>] [--open] [--headless]\n\
                     \n\
                     Options:\n\
                       --hotkey <SPEC>  Optional global toggle hotkey\n\
                       --socket <PATH>  garyd Unix socket path\n\
                       --open           Open the floating theme picker immediately on startup\n\
                       --headless       Run without creating a native Rune overlay window"
                );
                return Ok(None);
            }
            "--hotkey" => {
                hotkey_spec = Some(
                    args.next()
                        .ok_or_else(|| "--hotkey requires a value".to_owned())?,
                );
            }
            "--socket" => {
                let raw = args
                    .next()
                    .ok_or_else(|| "--socket requires a path".to_owned())?;
                socket_path = PathBuf::from(raw);
            }
            "--open" => {
                open = true;
            }
            "--headless" => {
                headless = true;
            }
            other => {
                return Err(format!("unknown argument: {other}"));
            }
        }
    }

    let hotkey = hotkey_spec
        .map(|spec| Hotkey::parse(&spec).map_err(|err| format!("invalid --hotkey {spec:?}: {err}")))
        .transpose()?;

    let mut theme = EmbeddedThemeConfig::new(socket_path);
    theme.theme_dirs = theme_dirs;
    theme.palette_path = palette_path;
    theme.targets = targets;
    theme.hotkey = hotkey;
    theme.open = open;

    Ok(Some(CliConfig { theme, headless }))
}

fn main() -> ExitCode {
    let config = match parse_env_and_args() {
        Ok(Some(cfg)) => cfg,
        Ok(None) => return ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("gary-theme: {err}");
            return ExitCode::from(2);
        }
    };

    let result = if config.headless {
        run_headless_theme(config.theme)
    } else {
        run_standalone_theme(config.theme)
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("gary-theme: failed to spawn target sync worker: {err}");
            ExitCode::FAILURE
        }
    }
}
