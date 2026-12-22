//! Deep-water Tear model (20th) for the cover-flow `gary-theme` switcher.

mod bar_glass_check;
mod gpu_check;
mod preview_check;
mod render_check;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use gary_theme::{
    ExternalTargetPaths, NamedPalette, TargetSyncWorker, ThemePickerEffect, ThemePickerEvent,
    ThemePickerState, filter_catalog, load_catalog_from_dirs, load_theme_state, parse_colors_toml,
    save_theme_state, try_render_target_writes,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

static NEXT_THEME_DIR: AtomicU64 = AtomicU64::new(1);
static VISUAL_CHECKED: AtomicBool = AtomicBool::new(false);

const THEME_SPECS: [(&str, &str, &str); 18] = [
    (
        "tokyo-night",
        "dark",
        "#1a1b26\nforeground = \"#c0caf5\"\naccent = \"#7aa2f7\"\nred = \"#f7768e\"\ngreen = \"#9ece6a\"\nyellow = \"#e0af68\"\nblue = \"#7aa2f7\"\nmagenta = \"#bb9af7\"\ncyan = \"#7dcfff\"",
    ),
    (
        "nord",
        "dark",
        "#2e3440\nforeground = \"#d8dee9\"\naccent = \"#88c0d0\"\nred = \"#bf616a\"\ngreen = \"#a3be8c\"\nyellow = \"#ebcb8b\"\nblue = \"#81a1c1\"\nmagenta = \"#b48ead\"\ncyan = \"#88c0d0\"",
    ),
    (
        "catppuccin-latte",
        "light",
        "#eff1f5\nforeground = \"#4c4f69\"\naccent = \"#1e66f5\"\nred = \"#d20f39\"\ngreen = \"#40a02b\"\nyellow = \"#df8e1d\"\nblue = \"#1e66f5\"\nmagenta = \"#8839ef\"\ncyan = \"#179299\"",
    ),
    (
        "kanagawa-dragon",
        "dark",
        "#181616\nforeground = \"#c5c9c5\"\naccent = \"#8ba4b0\"\nred = \"#c4746e\"\ngreen = \"#87a987\"\nyellow = \"#c4b28a\"\nblue = \"#8ba4b0\"\nmagenta = \"#a292a3\"\ncyan = \"#8ea4a2\"",
    ),
    (
        "gruvbox-dark",
        "dark",
        "#282828\nforeground = \"#ebdbb2\"\naccent = \"#d79921\"\nred = \"#cc241d\"\ngreen = \"#98971a\"\nyellow = \"#d79921\"\nblue = \"#458588\"\nmagenta = \"#b16286\"\ncyan = \"#689d6a\"",
    ),
    (
        "solarized-light",
        "light",
        "#fdf6e3\nforeground = \"#657b83\"\naccent = \"#268bd2\"\nred = \"#dc322f\"\ngreen = \"#859900\"\nyellow = \"#b58900\"\nblue = \"#268bd2\"\nmagenta = \"#d33682\"\ncyan = \"#2aa198\"",
    ),
    (
        "rose-pine",
        "dark",
        "#191724\nforeground = \"#e0def4\"\naccent = \"#c4a7e7\"\nred = \"#eb6f92\"\ngreen = \"#31748f\"\nyellow = \"#f6c177\"\nblue = \"#9ccfd8\"\nmagenta = \"#c4a7e7\"\ncyan = \"#ebbcba\"",
    ),
    (
        "everforest",
        "dark",
        "#2d353b\nforeground = \"#d3c6aa\"\naccent = \"#a7c080\"\nred = \"#e67e80\"\ngreen = \"#a7c080\"\nyellow = \"#dbbc7f\"\nblue = \"#7fbbb3\"\nmagenta = \"#d699b6\"\ncyan = \"#83c092\"",
    ),
    (
        "dracula",
        "dark",
        "#282a36\nforeground = \"#f8f8f2\"\naccent = \"#bd93f9\"\nred = \"#ff5555\"\ngreen = \"#50fa7b\"\nyellow = \"#f1fa8c\"\nblue = \"#6272a4\"\nmagenta = \"#ff79c6\"\ncyan = \"#8be9fd\"",
    ),
    (
        "github-light",
        "light",
        "#ffffff\nforeground = \"#24292f\"\naccent = \"#0969da\"\nred = \"#cf222e\"\ngreen = \"#1a7f37\"\nyellow = \"#9a6700\"\nblue = \"#0969da\"\nmagenta = \"#8250df\"\ncyan = \"#1b7c83\"",
    ),
    (
        "amber-console",
        "dark",
        "#12100d\nforeground = \"#f2c57c\"\naccent = \"#e59a38\"\nred = \"#d65a4f\"\ngreen = \"#8ca868\"\nyellow = \"#e59a38\"\nblue = \"#6f8ea8\"\nmagenta = \"#b8829a\"\ncyan = \"#7aa6a1\"",
    ),
    (
        "cobalt-night",
        "dark",
        "#0e1929\nforeground = \"#d6e4f0\"\naccent = \"#3894ff\"\nred = \"#f06464\"\ngreen = \"#58c48a\"\nyellow = \"#f5c542\"\nblue = \"#3894ff\"\nmagenta = \"#b57dff\"\ncyan = \"#4cd3d3\"",
    ),
    (
        "forest-mist",
        "dark",
        "#18211c\nforeground = \"#dce5de\"\naccent = \"#7bc48a\"\nred = \"#d97373\"\ngreen = \"#7bc48a\"\nyellow = \"#d4b86a\"\nblue = \"#6da2c4\"\nmagenta = \"#b585b8\"\ncyan = \"#6bc2b5\"",
    ),
    (
        "graphite",
        "dark",
        "#1c1d20\nforeground = \"#e2e4e9\"\naccent = \"#7da2ff\"\nred = \"#e06c75\"\ngreen = \"#98c379\"\nyellow = \"#e5c07b\"\nblue = \"#61afef\"\nmagenta = \"#c678dd\"\ncyan = \"#56b6c2\"",
    ),
    (
        "linen",
        "light",
        "#f6f2ea\nforeground = \"#332e27\"\naccent = \"#8f5b3a\"\nred = \"#b84a39\"\ngreen = \"#557a46\"\nyellow = \"#a67b24\"\nblue = \"#3d6c8f\"\nmagenta = \"#84537c\"\ncyan = \"#3c7a78\"",
    ),
    (
        "obsidian",
        "dark",
        "#0f1012\nforeground = \"#e8e8ea\"\naccent = \"#8ab4f8\"\nred = \"#f28b82\"\ngreen = \"#81c995\"\nyellow = \"#fdd663\"\nblue = \"#8ab4f8\"\nmagenta = \"#c58af9\"\ncyan = \"#78d9ec\"",
    ),
    (
        "paper-ink",
        "light",
        "#faf9f6\nforeground = \"#1f1f1f\"\naccent = \"#2e5eaa\"\nred = \"#b3261e\"\ngreen = \"#2e6f40\"\nyellow = \"#996515\"\nblue = \"#2e5eaa\"\nmagenta = \"#7b3fa0\"\ncyan = \"#1c7c7c\"",
    ),
    (
        "vesper",
        "dark",
        "#101010\nforeground = \"#ffffff\"\naccent = \"#ffc799\"\nred = \"#ff8080\"\ngreen = \"#99ffe4\"\nyellow = \"#ffc799\"\nblue = \"#99ccff\"\nmagenta = \"#d6a3ff\"\ncyan = \"#99ffe4\"",
    ),
];

pub(super) fn build_fixture_catalog(root: &Path) -> Result<Vec<NamedPalette>, Failure> {
    let user_dir = root.join("config/gary/themes");
    let pristine_dir = root.join("support/theme/pristine");
    fs::create_dir_all(&user_dir).map_err(|e| Failure::assert("mkdir-user", e.to_string()))?;
    fs::create_dir_all(&pristine_dir)
        .map_err(|e| Failure::assert("mkdir-pristine", e.to_string()))?;

    for (id, mode, body) in THEME_SPECS {
        let dir = pristine_dir.join(id);
        let bg_dir = dir.join("backgrounds");
        fs::create_dir_all(&bg_dir).map_err(|e| Failure::assert("mkdir-bg", e.to_string()))?;
        let colors = format!("mode = \"{mode}\"\nbackground = {body}\n");
        fs::write(dir.join("colors.toml"), colors)
            .map_err(|e| Failure::assert("write-colors", e.to_string()))?;
        if id == "tokyo-night" {
            fs::write(dir.join("shell.toml"), "[bar]\nbackground-alpha = 0.65\n")
                .map_err(|e| Failure::assert("write-shell", e.to_string()))?;
        }
        fs::write(bg_dir.join("01.png"), b"bg1")
            .map_err(|e| Failure::assert("write-bg1", e.to_string()))?;
        fs::write(bg_dir.join("02.png"), b"bg2")
            .map_err(|e| Failure::assert("write-bg2", e.to_string()))?;
    }

    // Confirm user override replaces pristine entry cleanly.
    let override_dir = user_dir.join("nord");
    fs::create_dir_all(&override_dir).map_err(|e| Failure::assert("mkdir-ovr", e.to_string()))?;
    fs::write(
        override_dir.join("colors.toml"),
        "mode = \"dark\"\nbackground = \"#242933\"\nforeground = \"#eceff4\"\naccent = \"#88c0d0\"\nred = \"#bf616a\"\ngreen = \"#a3be8c\"\nyellow = \"#ebcb8b\"\nblue = \"#81a1c1\"\nmagenta = \"#b48ead\"\ncyan = \"#88c0d0\"\n",
    )
    .map_err(|e| Failure::assert("write-ovr", e.to_string()))?;

    let catalog = load_catalog_from_dirs(&[&user_dir, &pristine_dir]);
    if catalog.len() != THEME_SPECS.len() {
        return Err(Failure::mismatch(
            "catalog-len",
            THEME_SPECS.len(),
            catalog.len(),
        ));
    }
    let nord = catalog
        .iter()
        .find(|p| p.id == "nord")
        .ok_or_else(|| Failure::assert("missing-nord", "nord missing from catalog"))?;
    if nord.hex("background") != Some("#242933") {
        return Err(Failure::assert(
            "user-override-failed",
            format!(
                "expected user override #242933, got {:?}",
                nord.hex("background")
            ),
        ));
    }
    Ok(catalog)
}

fn check_targets_zero_forbidden_brand(root: &Path, palette: &NamedPalette) -> Result<(), Failure> {
    let support = root.join("support");
    let home = root.join("home");
    let ghostty_config_path = home.join(".config/ghostty/config");
    if let Some(parent) = ghostty_config_path.parent() {
        fs::create_dir_all(parent).map_err(|e| Failure::assert("mk-ghostty", e.to_string()))?;
    }
    fs::write(
        &ghostty_config_path,
        "theme-dark = \"ExistingDark\"\ntheme-light = \"ExistingLight\"\ntheme = \"Old\"\n",
    )
    .map_err(|e| Failure::assert("write-ghostty-seed", e.to_string()))?;

    let cursor_settings_path = home.join("Library/Application Support/Cursor/User/settings.json");
    let pi_settings_path = home.join(".pi/agent/settings.json");
    let superego_settings_path = home.join(".superego/app-settings.json");
    for (path, seed) in [
        (&cursor_settings_path, "{\"editor.fontSize\": 13}\n"),
        (&pi_settings_path, "{\"theme\": \"old-pi\"}\n"),
        (&superego_settings_path, "{\"app.theme\": \"old-se\"}\n"),
    ] {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| Failure::assert("mk-seed", e.to_string()))?;
        }
        fs::write(path, seed).map_err(|e| Failure::assert("write-seed", e.to_string()))?;
    }

    let backups_dir = support.join("theme/backups");
    let paths = ExternalTargetPaths {
        gary_palette: Some(home.join(".config/gary/palette.toml")),
        gary_theme_json: Some(home.join(".config/gary/theme.json")),
        ghostty_conf: Some(support.join("theme/current/ghostty.conf")),
        ghostty_config: Some(ghostty_config_path.clone()),
        cursor_ext_dir: Some(home.join(".cursor/extensions/gary-theme")),
        cursor_settings: Some(cursor_settings_path.clone()),
        pi_theme: Some(home.join(".pi/agent/themes/gary-system.json")),
        pi_settings: Some(pi_settings_path.clone()),
        superego_theme: Some(home.join(".superego/themes/gary.json")),
        superego_settings: Some(superego_settings_path.clone()),
        rex_dir: Some(support.join("theme/rex")),
        rex_bin: None,
        rex_backup: None,
        backups_dir: Some(backups_dir.clone()),
        state_path: Some(support.join("theme/state.json")),
        helium_helper: None,
    };
    let (writes, skip_errors) = try_render_target_writes(palette, &paths);
    if !skip_errors.is_empty() {
        return Err(Failure::assert(
            "unexpected-target-skip-errors",
            format!("unexpected skip errors on valid files: {skip_errors:?}"),
        ));
    }
    if writes.len() < 9 {
        return Err(Failure::assert(
            "target-writes-missing",
            format!("expected >= 9 target writes, got {}", writes.len()),
        ));
    }
    let forbidden = String::from_utf8(vec![b'o', b'm', b'a', b'r', b'c', b'h', b'y'])
        .map_err(|e| Failure::assert("utf8", e.to_string()))?;
    for w in &writes {
        let p_lower = w.path.to_string_lossy().to_ascii_lowercase();
        let c_lower = w.content.to_ascii_lowercase();
        if p_lower.contains(&forbidden) || c_lower.contains(&forbidden) {
            return Err(Failure::assert(
                "forbidden-legacy-name",
                format!(
                    "target output {} contained forbidden legacy name",
                    w.path.display()
                ),
            ));
        }
        // Validate every generated JSON and TOML artifact actually parses.
        match w.path.extension().and_then(|s| s.to_str()) {
            Some("json") => {
                let parsed: Value = serde_json::from_str(&w.content).map_err(|e| {
                    Failure::assert("target-invalid-json", format!("{}: {e}", w.path.display()))
                })?;
                if !parsed.is_object() {
                    return Err(Failure::assert(
                        "target-json-not-object",
                        format!("{} root must be object", w.path.display()),
                    ));
                }
            }
            Some("toml") => {
                let _: toml::Value = toml::from_str(&w.content).map_err(|e| {
                    Failure::assert("target-invalid-toml", format!("{}: {e}", w.path.display()))
                })?;
            }
            _ => {}
        }
    }

    // Run real TargetSyncWorker (no system hooks), drop to join synchronously.
    let worker = TargetSyncWorker::spawn(paths.clone(), false, None)
        .map_err(|e| Failure::assert("spawn-worker", e.to_string()))?;
    if !worker.submit_theme(palette.clone()) {
        return Err(Failure::assert(
            "submit-theme-failed",
            "worker rejected job",
        ));
    }
    drop(worker);

    // Verify Ghostty exact-key update preserved theme-dark and theme-light.
    let ghostty_after = fs::read_to_string(&ghostty_config_path)
        .map_err(|e| Failure::assert("read-ghostty-after", e.to_string()))?;
    if !ghostty_after.contains("theme-dark = \"ExistingDark\"")
        || !ghostty_after.contains("theme-light = \"ExistingLight\"")
        || ghostty_after.contains("theme = \"Old\"")
    {
        return Err(Failure::assert(
            "ghostty-clobbered-theme-variant",
            format!("unexpected ghostty config after sync:\n{ghostty_after}"),
        ));
    }

    // Verify backup_once keyed Cursor and pi settings.json separately (no collision).
    let cursor_bak = fs::read_to_string(backups_dir.join("cursor-settings.json"))
        .map_err(|e| Failure::assert("missing-cursor-backup", e.to_string()))?;
    let pi_bak = fs::read_to_string(backups_dir.join("pi-settings.json"))
        .map_err(|e| Failure::assert("missing-pi-backup", e.to_string()))?;
    if cursor_bak != "{\"editor.fontSize\": 13}\n" || pi_bak != "{\"theme\": \"old-pi\"}\n" {
        return Err(Failure::assert(
            "backup-collision",
            format!("backup mismatch cursor={cursor_bak:?} pi={pi_bak:?}"),
        ));
    }

    // Verify corrupt / JSONC settings.json is refused and original bytes remain untouched.
    let jsonc_bytes = "// user comment\n{\n  \"editor.fontSize\": 14,\n}\n";
    fs::write(&cursor_settings_path, jsonc_bytes)
        .map_err(|e| Failure::assert("write-jsonc", e.to_string()))?;
    let (jsonc_writes, jsonc_errs) = try_render_target_writes(palette, &paths);
    if jsonc_errs.is_empty() || jsonc_writes.iter().any(|w| w.path == cursor_settings_path) {
        return Err(Failure::assert(
            "jsonc-not-refused",
            format!("expected refusal for JSONC cursor settings, errs={jsonc_errs:?}"),
        ));
    }
    let after_refusal = fs::read_to_string(&cursor_settings_path)
        .map_err(|e| Failure::assert("read-jsonc-after", e.to_string()))?;
    if after_refusal != jsonc_bytes {
        return Err(Failure::assert(
            "jsonc-bytes-mutated",
            format!("JSONC file was modified: {after_refusal:?}"),
        ));
    }
    // Verify palette alias/derivation parity on minimal colors.toml input.
    let minimal =
        "bg = \"#20242c\"\nfg = \"#e0e4ec\"\ncolor1 = \"#ff5566\"\ncolor4 = \"#5599ff\"\n";
    let (derived, _mode) = parse_colors_toml(minimal, false)
        .ok_or_else(|| Failure::assert("parse-minimal", "failed to derive minimal palette"))?;
    for required in [
        "background",
        "foreground",
        "red",
        "accent",
        "dark_background",
        "bright_red",
    ] {
        if !derived.contains_key(required) {
            return Err(Failure::assert(
                "palette-derivation-missing",
                format!("missing derived token {required}"),
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum ThemeAction {
    Toggle,
    Open,
    Dismiss,
    Move { delta: i32 },
    InsertText { text: String },
    Backspace,
    Escape,
    Commit,
    FinishClose,
    StaleClose,
    Hover { id: Option<String> },
    ClickCard { id: String },
    ClickOutside,
    NextWallpaper,
}

pub struct ThemeApp {
    root: PathBuf,
    state_path: PathBuf,
    catalog: Vec<NamedPalette>,
    state: ThemePickerState,
    last_wallpaper_idx: usize,
    last_close_token: u64,
}

impl Drop for ThemeApp {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.root));
    }
}

fn check_preview_never_mutates_wallpaper(catalog: &[NamedPalette]) -> Result<(), Failure> {
    use gary_types::Platform;
    use gary_types::platform::fake::{FakeMutation, FakePlatform};

    let platform = FakePlatform::new();
    let mut state = ThemePickerState::new(catalog[0].id.clone());
    let mut all_fx = Vec::new();
    for ev in [
        ThemePickerEvent::Open,
        ThemePickerEvent::Move(1),
        ThemePickerEvent::Move(1),
        ThemePickerEvent::Escape,
    ] {
        let (next, fx) = state.step(ev, catalog);
        state = next;
        all_fx.extend(fx);
    }
    if all_fx
        .iter()
        .any(|fx| matches!(fx, ThemePickerEffect::SyncTargets(_)))
    {
        return Err(Failure::assert(
            "preview-emitted-sync-targets",
            format!("Open -> Move -> Escape must not sync targets/wallpaper, got {all_fx:?}"),
        ));
    }
    let has_wp_preview = platform
        .take_mutations()
        .iter()
        .any(|m| matches!(m, FakeMutation::SetWallpaper(_)));
    if has_wp_preview {
        return Err(Failure::assert(
            "preview-mutated-wallpaper",
            "Open -> Move -> Escape unexpectedly invoked SetWallpaper",
        ));
    }

    let (next, _) = state.step(ThemePickerEvent::Open, catalog);
    let (next, _) = next.step(ThemePickerEvent::Move(1), catalog);
    let (_closed, commit_fx) = next.step(ThemePickerEvent::Commit, catalog);
    let mut synced_wp = false;
    for fx in commit_fx {
        if let ThemePickerEffect::SyncTargets(palette) = fx
            && let Some(bg) = palette.background_at(0)
        {
            platform
                .set_wallpaper(&bg.to_string_lossy())
                .map_err(|e| Failure::assert("commit-set-wallpaper-err", e.to_string()))?;
            synced_wp = true;
        }
    }
    let wp_count = platform
        .take_mutations()
        .iter()
        .filter(|m| matches!(m, FakeMutation::SetWallpaper(_)))
        .count();
    if !synced_wp || wp_count != 1 {
        return Err(Failure::assert(
            "commit-missing-set-wallpaper",
            format!("expected Commit to trigger exactly 1 SetWallpaper, got {wp_count}"),
        ));
    }
    Ok(())
}

impl ThemeApp {
    fn open() -> Result<Self, Failure> {
        let id = NEXT_THEME_DIR.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("gary-tear-theme-{}-{id}", std::process::id()));
        let catalog = build_fixture_catalog(&root)?;
        let state_path = root.join("support/theme/state.json");

        if !VISUAL_CHECKED.load(Ordering::Relaxed) {
            preview_check::check_display_names()?;
            preview_check::check_prewarm_plan(&catalog)?;
            preview_check::check_retina_preview_decode()?;
            preview_check::check_backdrop_decode()?;
            check_preview_never_mutates_wallpaper(&catalog)?;
            render_check::check_render_suite(&catalog)?;
            gpu_check::check_gpu_suite(&catalog)?;
            if let Some(tokyo) = catalog.iter().find(|p| p.id == "tokyo-night") {
                bar_glass_check::verify_all_themes_glassy_bar(&root, tokyo)?;
                check_targets_zero_forbidden_brand(&root, tokyo)?;
            }
            VISUAL_CHECKED.store(true, Ordering::Relaxed);
        }

        let initial_id = catalog[0].id.clone();
        Ok(Self {
            root,
            state_path,
            catalog,
            state: ThemePickerState::new(initial_id),
            last_wallpaper_idx: 0,
            last_close_token: 0,
        })
    }

    fn apply(&mut self, action: ThemeAction) -> Result<Value, Failure> {
        let was_open = self.state.is_open();
        let prev = std::mem::replace(&mut self.state, ThemePickerState::new(String::new()));
        let prev_query = match &prev {
            ThemePickerState::Open { query, .. } | ThemePickerState::Closing { query, .. } => {
                query.clone()
            }
            ThemePickerState::Hidden { .. } => String::new(),
        };
        let ev = match action.clone() {
            ThemeAction::Toggle => ThemePickerEvent::Toggle,
            ThemeAction::Open => ThemePickerEvent::Open,
            ThemeAction::Dismiss => ThemePickerEvent::Dismiss,
            ThemeAction::Move { delta } => ThemePickerEvent::Move(delta),
            ThemeAction::InsertText { text } => ThemePickerEvent::InsertText(text),
            ThemeAction::Backspace => ThemePickerEvent::Backspace,
            ThemeAction::Escape => ThemePickerEvent::Escape,
            ThemeAction::Commit => ThemePickerEvent::Commit,
            ThemeAction::FinishClose => ThemePickerEvent::CloseFinished {
                token: self.last_close_token,
            },
            ThemeAction::StaleClose => ThemePickerEvent::CloseFinished {
                token: self.last_close_token.saturating_sub(1),
            },
            ThemeAction::Hover { id } => ThemePickerEvent::Hover(id),
            ThemeAction::ClickCard { id } => {
                let target_idx = match &prev {
                    ThemePickerState::Open { query, .. } => filter_catalog(&self.catalog, query)
                        .iter()
                        .position(|(_, p)| p.id == id),
                    ThemePickerState::Hidden { .. } | ThemePickerState::Closing { .. } => None,
                };
                let prev_selected = match &prev {
                    ThemePickerState::Open { selected, .. } => Some(*selected),
                    ThemePickerState::Hidden { .. } | ThemePickerState::Closing { .. } => None,
                };
                let prev_active = prev.active_id().to_owned();
                let (s1, _) = prev.step(ThemePickerEvent::Press(Some(id.clone())), &self.catalog);
                let (s2, fx) = s1.step(
                    ThemePickerEvent::Release {
                        id: Some(id.clone()),
                    },
                    &self.catalog,
                );
                self.state = s2;
                let cur_sel = match &self.state {
                    ThemePickerState::Open { selected, .. } => Some(*selected),
                    ThemePickerState::Hidden { .. } | ThemePickerState::Closing { .. } => None,
                };
                match (was_open, target_idx, prev_selected) {
                    (true, Some(idx), Some(sel)) if idx == sel => {
                        if self.state.is_open()
                            || !self.state.is_visible()
                            || self.state.active_id() != id
                        {
                            return Err(Failure::assert(
                                "click-selected-card-did-not-commit",
                                format!(
                                    "ClickCard({id}) on selected card: open={}, visible={}, active={:?}",
                                    self.state.is_open(),
                                    self.state.is_visible(),
                                    self.state.active_id()
                                ),
                            ));
                        }
                    }
                    (true, Some(idx), Some(_)) => {
                        if !self.state.is_open() || cur_sel != Some(idx) {
                            return Err(Failure::assert(
                                "click-unselected-card-did-not-select",
                                format!(
                                    "ClickCard({id}) expected open with selected={idx}, got open={}, selected={cur_sel:?}",
                                    self.state.is_open()
                                ),
                            ));
                        }
                    }
                    (true, None, Some(sel)) => {
                        if !self.state.is_open() || cur_sel != Some(sel) {
                            return Err(Failure::assert(
                                "click-filtered-out-card-mutated",
                                format!(
                                    "ClickCard({id}) not in filter mutated state: open={}, selected={cur_sel:?}",
                                    self.state.is_open()
                                ),
                            ));
                        }
                    }
                    (false, _, _)
                        if self.state.is_open() || self.state.active_id() != prev_active =>
                    {
                        return Err(Failure::assert(
                            "click-card-while-hidden-mutated",
                            format!("ClickCard({id}) while hidden changed state"),
                        ));
                    }
                    _ => {}
                }
                return self.verify_effects(&action, was_open, &prev_query, &fx);
            }
            ThemeAction::ClickOutside => {
                let (s1, _) = prev.step(ThemePickerEvent::Press(None), &self.catalog);
                let (s2, fx) = s1.step(ThemePickerEvent::Release { id: None }, &self.catalog);
                self.state = s2;
                return self.verify_effects(&action, was_open, &prev_query, &fx);
            }
            ThemeAction::NextWallpaper => ThemePickerEvent::NextWallpaper,
        };
        let (next, fx) = prev.step(ev, &self.catalog);
        self.state = next;
        self.verify_effects(&action, was_open, &prev_query, &fx)
    }

    fn verify_effects(
        &mut self,
        action: &ThemeAction,
        was_open: bool,
        prev_query: &str,
        effects: &[ThemePickerEffect],
    ) -> Result<Value, Failure> {
        // Commit MUST emit ReleaseInput + BeginFadeOut BEFORE CommitTheme (and never Hide).
        if let Some(commit_pos) = effects
            .iter()
            .position(|fx| matches!(fx, ThemePickerEffect::CommitTheme(_)))
        {
            let release_pos = effects
                .iter()
                .position(|fx| matches!(fx, ThemePickerEffect::ReleaseInput));
            let fade_pos = effects
                .iter()
                .position(|fx| matches!(fx, ThemePickerEffect::BeginFadeOut { .. }));
            let has_hide = effects
                .iter()
                .any(|fx| matches!(fx, ThemePickerEffect::Hide));
            if has_hide
                || release_pos.is_none_or(|rp| rp >= commit_pos)
                || fade_pos.is_none_or(|fp| fp >= commit_pos)
            {
                return Err(Failure::assert(
                    "theme-commit-fade-out-first",
                    format!(
                        "Commit must emit ReleaseInput + BeginFadeOut (no Hide) before CommitTheme, got {effects:?}"
                    ),
                ));
            }
        }
        // Escape with non-empty query clears query and stays open.
        if matches!(action, ThemeAction::Escape)
            && was_open
            && !prev_query.is_empty()
            && !self.state.is_open()
        {
            return Err(Failure::assert(
                "escape-should-clear-query-first",
                "Escape closed picker instead of clearing non-empty query",
            ));
        }
        for fx in effects {
            match fx {
                ThemePickerEffect::BeginFadeOut { token } => {
                    self.last_close_token = *token;
                }
                ThemePickerEffect::SyncTargets(palette) => {
                    let mut st = load_theme_state(&self.state_path);
                    st.theme = Some(palette.id.clone());
                    save_theme_state(&self.state_path, &st)
                        .map_err(|e| Failure::assert("save-state", e.to_string()))?;
                }
                ThemePickerEffect::NextWallpaper(palette) if !palette.backgrounds.is_empty() => {
                    let mut st = load_theme_state(&self.state_path);
                    let cur_idx = st.backgrounds.get(&palette.id).copied().unwrap_or(0);
                    let next_idx = (cur_idx + 1) % palette.backgrounds.len();
                    self.last_wallpaper_idx = next_idx;
                    st.theme = Some(palette.id.clone());
                    st.backgrounds.insert(palette.id.clone(), next_idx);
                    let prior_count = st.backgrounds.len();
                    save_theme_state(&self.state_path, &st)
                        .map_err(|e| Failure::assert("save-bg-state", e.to_string()))?;
                    let reloaded = load_theme_state(&self.state_path);
                    if reloaded.backgrounds.len() < prior_count {
                        return Err(Failure::assert(
                            "next-wallpaper-dropped-other-themes",
                            format!(
                                "expected >= {prior_count} background entries, got {}",
                                reloaded.backgrounds.len()
                            ),
                        ));
                    }
                }
                _ => {}
            }
        }
        let filtered_count = match &self.state {
            ThemePickerState::Hidden { .. } => self.catalog.len(),
            ThemePickerState::Open { query, .. } | ThemePickerState::Closing { query, .. } => {
                filter_catalog(&self.catalog, query).len()
            }
        };
        Ok(json!({
            "open": self.state.is_open(),
            "active": self.state.active_id(),
            "matching": filtered_count,
            "effects": effects.len(),
        }))
    }
}

struct ThemeHost;

impl Host for ThemeHost {
    type App = ThemeApp;
    type Action = ThemeAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<ThemeApp, Failure> {
        ThemeApp::open()
    }

    fn act(
        &self,
        app: &mut ThemeApp,
        action: ThemeAction,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &ThemeApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "open": app.state.is_open(),
            "active": app.state.active_id(),
            "wallpaperIdx": app.last_wallpaper_idx,
        }))
    }
}

pub struct GaryThemeTest;

impl Test for GaryThemeTest {
    type State = ();
    type Action = ThemeAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "gary-theme".to_owned(),
            description: Some(
                "gary-theme cover-flow switcher: Spring(0.35,0) animation, Dark+Light Metal GPU checks, catalog override, approved target sync with zero legacy branding"
                    .to_owned(),
            ),
            max_steps: Some(20),
            bug: None,
            services: None,
            hosts: vec!["theme".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("theme", ThemeHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<ThemeAction>> {
        vec![
            Choice::exact(ThemeAction::Toggle).weight(2),
            Choice::exact(ThemeAction::Open).weight(2),
            Choice::exact(ThemeAction::Dismiss),
            Choice::exact(ThemeAction::Move { delta: 1 }).weight(3),
            Choice::exact(ThemeAction::Move { delta: -1 }).weight(3),
            Choice::exact(ThemeAction::InsertText {
                text: "n".to_owned(),
            }),
            Choice::exact(ThemeAction::InsertText {
                text: "light".to_owned(),
            }),
            Choice::exact(ThemeAction::InsertText {
                text: "zzz".to_owned(),
            }),
            Choice::exact(ThemeAction::Backspace),
            Choice::exact(ThemeAction::Escape).weight(2),
            Choice::exact(ThemeAction::Commit).weight(2),
            Choice::exact(ThemeAction::FinishClose).weight(2),
            Choice::exact(ThemeAction::StaleClose),
            Choice::exact(ThemeAction::Hover {
                id: Some("nord".to_owned()),
            }),
            Choice::exact(ThemeAction::ClickCard {
                id: "nord".to_owned(),
            }),
            Choice::exact(ThemeAction::ClickOutside),
            Choice::exact(ThemeAction::NextWallpaper),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: ThemeAction) -> Result<(), Failure> {
        w.send("theme", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<ThemeApp>("theme");
        app.state
            .check_invariants(&app.catalog)
            .map_err(|v| Failure::assert("theme-invariants", v.to_string()))
    }
}
