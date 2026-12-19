//! Resident `gary-theme` client connecting to `garyd` over `BusTopic::Theme` and
//! `BusTopic::Actions`.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::ExitCode;

use gary_client::{BusMode, GaryClient, default_socket_path};
use gary_theme::{
    ExternalTargetPaths, TOGGLE_ACTION, ThemePickerEvent, ThemePickerState, dispatch_effects,
    load_catalog,
};
use gary_ui::ThemeTokens;
use garyd_core::{BusMessage, BusTopic};

struct RuntimeConfig {
    socket_path: PathBuf,
    themes_dir: Option<PathBuf>,
    palette_path: Option<PathBuf>,
    targets: ExternalTargetPaths,
}

impl RuntimeConfig {
    fn from_env() -> Self {
        #[expect(
            clippy::disallowed_methods,
            reason = "reading optional runtime overrides once at the gary-theme binary boundary"
        )]
        let env_path = |key: &str| {
            std::env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };

        let socket_path = env_path("GARYD_SOCKET").unwrap_or_else(default_socket_path);
        let themes_dir = env_path("GARY_THEMES_DIR");
        let palette_path = env_path("GARY_PALETTE_PATH");
        let targets = ExternalTargetPaths {
            ghostty: env_path("GARY_THEME_GHOSTTY_PATH"),
            neovim: env_path("GARY_THEME_NEOVIM_PATH"),
        };
        Self {
            socket_path,
            themes_dir,
            palette_path,
            targets,
        }
    }
}

fn main() -> ExitCode {
    let config = RuntimeConfig::from_env();
    let catalog = load_catalog(config.themes_dir.as_deref());
    let initial_id = catalog
        .first()
        .map_or_else(String::new, |entry| entry.id.clone());
    let mut state = ThemePickerState::new(initial_id);

    match GaryClient::connect_or_standalone(
        &config.socket_path,
        "gary-theme",
        config.palette_path.as_deref(),
    ) {
        BusMode::Connected(mut client) => {
            if let Err(err) = client.set_subscriptions(vec![BusTopic::Theme, BusTopic::Actions]) {
                eprintln!("gary-theme: failed to subscribe: {err}");
                return ExitCode::FAILURE;
            }
            let mut active_tokens = catalog
                .first()
                .map(|p| ThemeTokens::from_theme(&p.to_theme()));

            loop {
                match client.read_message() {
                    Ok(Some(BusMessage::Action { action })) if action == TOGGLE_ACTION => {
                        let effects = state.step(ThemePickerEvent::Toggle, &catalog);
                        if let Err(err) =
                            dispatch_effects(&effects, Some(&mut client), &config.targets)
                        {
                            eprintln!("gary-theme: dispatch error: {err}");
                            return ExitCode::FAILURE;
                        }
                        if let Some(tokens) = &active_tokens {
                            let _el = gary_theme::render_theme_picker(&state, &catalog, tokens);
                        }
                    }
                    Ok(Some(BusMessage::Theme { theme, preview: _ })) => {
                        active_tokens = Some(ThemeTokens::from_theme(&theme));
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(err) => {
                        eprintln!("gary-theme: bus read error: {err}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            ExitCode::SUCCESS
        }
        BusMode::Standalone { theme } => {
            let _tokens = ThemeTokens::from_theme(&theme);
            ExitCode::SUCCESS
        }
    }
}
