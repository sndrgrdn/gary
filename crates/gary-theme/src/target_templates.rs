//! Pure renderers for Ghostty, pi, Superego, and Cursor target files (pure Gary naming).

use crate::catalog::{NamedPalette, mix_hex};

fn hex<'a>(p: &'a NamedPalette, key: &str, fallback: &'a str) -> &'a str {
    p.hex(key).unwrap_or(fallback)
}

/// Renders `ghostty.conf` color palette definitions.
#[must_use]
pub fn render_ghostty_conf(p: &NamedPalette) -> String {
    let bg = hex(p, "background", "#1a1b26");
    let fg = hex(p, "foreground", "#c0caf5");
    let bright_fg = hex(p, "bright_foreground", fg);
    let sel_bg = hex(p, "selection_background", "#33467c");
    let sel_fg = hex(p, "selection_foreground", bright_fg);
    let red = hex(p, "red", "#f7768e");
    let green = hex(p, "green", "#9ece6a");
    let yellow = hex(p, "yellow", "#e0af68");
    let blue = hex(p, "blue", "#7aa2f7");
    let magenta = hex(p, "magenta", "#bb9af7");
    let cyan = hex(p, "cyan", "#7dcfff");
    let muted = hex(p, "muted", "#565f89");
    let b_red = hex(p, "bright_red", red);
    let b_green = hex(p, "bright_green", green);
    let b_yellow = hex(p, "bright_yellow", yellow);
    let b_blue = hex(p, "bright_blue", blue);
    let b_magenta = hex(p, "bright_magenta", magenta);
    let b_cyan = hex(p, "bright_cyan", cyan);

    format!(
        "background = {bg}\n\
foreground = {fg}\n\
cursor-color = {bright_fg}\n\
selection-background = {sel_bg}\n\
selection-foreground = {sel_fg}\n\
\n\
palette = 0={bg}\n\
palette = 1={red}\n\
palette = 2={green}\n\
palette = 3={yellow}\n\
palette = 4={blue}\n\
palette = 5={magenta}\n\
palette = 6={cyan}\n\
palette = 7={fg}\n\
palette = 8={muted}\n\
palette = 9={b_red}\n\
palette = 10={b_green}\n\
palette = 11={b_yellow}\n\
palette = 12={b_blue}\n\
palette = 13={b_magenta}\n\
palette = 14={b_cyan}\n\
palette = 15={bright_fg}\n"
    )
}

/// Renders `~/.pi/agent/themes/gary-system.json`.
#[must_use]
pub fn render_pi_json(p: &NamedPalette) -> String {
    let bg = hex(p, "background", "#1a1b26");
    let fg = hex(p, "foreground", "#c0caf5");
    let accent = hex(p, "accent", "#7aa2f7");
    let sel_bg = hex(p, "selection_background", "#33467c");
    let sel_fg = hex(p, "selection_foreground", fg);
    let red = hex(p, "red", "#f7768e");
    let green = hex(p, "green", "#9ece6a");
    let yellow = hex(p, "yellow", "#e0af68");
    let blue = hex(p, "blue", "#7aa2f7");
    let magenta = hex(p, "magenta", "#bb9af7");
    let cyan = hex(p, "cyan", "#7dcfff");
    let muted = hex(p, "muted", "#565f89");
    let b_red = hex(p, "bright_red", red);
    let b_green = hex(p, "bright_green", green);
    let b_yellow = hex(p, "bright_yellow", yellow);
    let b_blue = hex(p, "bright_blue", blue);
    let b_magenta = hex(p, "bright_magenta", magenta);
    let b_cyan = hex(p, "bright_cyan", cyan);
    let b_fg = hex(p, "bright_foreground", fg);

    let vars = serde_json::json!({
        "background": bg,
        "foreground": fg,
        "accent": accent,
        "selectionBackground": sel_bg,
        "selectionForeground": sel_fg,
        "selectedBackground": mix_hex(bg, accent, 0.22),
        "color0": bg,
        "color1": red,
        "color2": green,
        "color3": yellow,
        "color4": blue,
        "color5": magenta,
        "color6": cyan,
        "color7": fg,
        "color8": muted,
        "color9": b_red,
        "color10": b_green,
        "color11": b_yellow,
        "color12": b_blue,
        "color13": b_magenta,
        "color14": b_cyan,
        "color15": b_fg,
        "panel": mix_hex(bg, fg, 0.06),
        "panelAlt": mix_hex(bg, fg, 0.10),
        "panelPending": mix_hex(bg, accent, 0.12),
        "panelSuccess": mix_hex(bg, green, 0.12),
        "panelError": mix_hex(bg, red, 0.12),
        "border": mix_hex(bg, fg, 0.30),
        "borderMuted": mix_hex(bg, fg, 0.20),
        "mutedText": mix_hex(fg, bg, 0.34),
        "dimText": mix_hex(fg, bg, 0.52),
    });
    let color_pairs = [
        ("accent", "accent"),
        ("border", "border"),
        ("borderAccent", "accent"),
        ("borderMuted", "borderMuted"),
        ("success", "color2"),
        ("error", "color1"),
        ("warning", "color3"),
        ("muted", "mutedText"),
        ("dim", "dimText"),
        ("text", "foreground"),
        ("thinkingText", "dimText"),
        ("selectedBg", "selectedBackground"),
        ("userMessageBg", "panel"),
        ("userMessageText", "foreground"),
        ("customMessageBg", "panel"),
        ("customMessageText", "foreground"),
        ("customMessageLabel", "accent"),
        ("toolPendingBg", "panelPending"),
        ("toolSuccessBg", "panelSuccess"),
        ("toolErrorBg", "panelError"),
        ("toolTitle", "accent"),
        ("toolOutput", "foreground"),
        ("mdHeading", "color5"),
        ("mdLink", "accent"),
        ("mdLinkUrl", "color6"),
        ("mdCode", "color6"),
        ("mdCodeBlock", "foreground"),
        ("mdCodeBlockBorder", "borderMuted"),
        ("mdQuote", "mutedText"),
        ("mdQuoteBorder", "borderMuted"),
        ("mdHr", "borderMuted"),
        ("mdListBullet", "color5"),
        ("toolDiffAdded", "color2"),
        ("toolDiffRemoved", "color1"),
        ("toolDiffContext", "mutedText"),
        ("syntaxComment", "dimText"),
        ("syntaxKeyword", "color5"),
        ("syntaxFunction", "color4"),
        ("syntaxVariable", "accent"),
        ("syntaxString", "color2"),
        ("syntaxNumber", "color3"),
        ("syntaxType", "color4"),
        ("syntaxOperator", "color5"),
        ("syntaxPunctuation", "mutedText"),
        ("thinkingOff", "borderMuted"),
        ("thinkingMinimal", "accent"),
        ("thinkingLow", "color4"),
        ("thinkingMedium", "color5"),
        ("thinkingHigh", "color3"),
        ("thinkingXhigh", "color1"),
        ("bashMode", "color3"),
    ];
    let mut colors = serde_json::Map::with_capacity(color_pairs.len());
    for (k, v) in color_pairs {
        colors.insert(k.to_owned(), serde_json::Value::String(v.to_owned()));
    }
    let val = serde_json::json!({
        "name": "gary-system",
        "vars": vars,
        "colors": colors,
        "export": {
            "pageBg": bg,
            "cardBg": mix_hex(bg, fg, 0.06),
            "infoBg": mix_hex(bg, fg, 0.10),
        }
    });
    serde_json::to_string_pretty(&val).unwrap_or_default() + "\n"
}

/// Renders `~/.superego/themes/gary.json`.
#[must_use]
pub fn render_superego_json(p: &NamedPalette) -> String {
    let bg = hex(p, "background", "#1a1b26");
    let fg = hex(p, "foreground", "#c0caf5");
    let accent = hex(p, "accent", "#7aa2f7");
    let bright_fg = hex(p, "bright_foreground", fg);
    let sel_bg = hex(p, "selection_background", "#33467c");
    let red = hex(p, "red", "#f7768e");
    let green = hex(p, "green", "#9ece6a");
    let yellow = hex(p, "yellow", "#e0af68");
    let blue = hex(p, "blue", "#7aa2f7");
    let magenta = hex(p, "magenta", "#bb9af7");
    let cyan = hex(p, "cyan", "#7dcfff");
    let orange = hex(p, "orange", yellow);
    let muted = hex(p, "muted", "#565f89");
    let b_red = hex(p, "bright_red", red);
    let b_green = hex(p, "bright_green", green);
    let b_yellow = hex(p, "bright_yellow", yellow);
    let b_blue = hex(p, "bright_blue", blue);
    let b_magenta = hex(p, "bright_magenta", magenta);
    let b_cyan = hex(p, "bright_cyan", cyan);

    let val = serde_json::json!({
        "name": "Gary",
        "appearance": p.mode.as_str(),
        "accent": accent,
        "ui": { "bg": bg, "fg": fg, "link": blue },
        "syntax": {
            "keyword": b_magenta,
            "string": green,
            "number": orange,
            "comment": muted,
            "function": blue,
            "type": yellow,
            "tag": yellow,
            "attribute": cyan,
            "definition": fg,
            "meta": cyan,
            "inserted": green,
            "deleted": red,
            "invalid": red,
        },
        "terminal": {
            "fg": fg,
            "bg": bg,
            "cursor": bright_fg,
            "selection": sel_bg,
            "black": bg,
            "red": red,
            "green": green,
            "yellow": yellow,
            "blue": blue,
            "magenta": magenta,
            "cyan": cyan,
            "white": fg,
            "bright-black": muted,
            "bright-red": b_red,
            "bright-green": b_green,
            "bright-yellow": b_yellow,
            "bright-blue": b_blue,
            "bright-magenta": b_magenta,
            "bright-cyan": b_cyan,
            "bright-white": bright_fg,
        }
    });
    serde_json::to_string_pretty(&val).unwrap_or_default() + "\n"
}

/// Renders the generated Cursor color theme JSON (`gary-color-theme.json`).
#[must_use]
pub fn render_cursor_theme_json(p: &NamedPalette) -> String {
    let bg = hex(p, "background", "#1a1b26");
    let fg = hex(p, "foreground", "#c0caf5");
    let accent = hex(p, "accent", "#7aa2f7");
    let sel_bg = hex(p, "selection_background", "#33467c");
    let panel = mix_hex(bg, fg, 0.06);
    let border = mix_hex(bg, fg, 0.18);
    let muted = hex(p, "muted", "#565f89");
    let red = hex(p, "red", "#f7768e");
    let green = hex(p, "green", "#9ece6a");
    let yellow = hex(p, "yellow", "#e0af68");
    let blue = hex(p, "blue", "#7aa2f7");
    let magenta = hex(p, "magenta", "#bb9af7");
    let cyan = hex(p, "cyan", "#7dcfff");
    let theme_type = match p.mode {
        crate::catalog::ThemeMode::Dark => "dark",
        crate::catalog::ThemeMode::Light => "light",
    };
    let val = serde_json::json!({
        "name": "Gary",
        "type": theme_type,
        "colors": {
            "editor.background": bg,
            "editor.foreground": fg,
            "editor.selectionBackground": sel_bg,
            "sideBar.background": panel,
            "sideBar.border": border,
            "activityBar.background": panel,
            "statusBar.background": panel,
            "statusBar.foreground": fg,
            "titleBar.activeBackground": panel,
            "titleBar.activeForeground": fg,
            "focusBorder": accent,
            "terminal.ansiBlack": bg,
            "terminal.ansiRed": red,
            "terminal.ansiGreen": green,
            "terminal.ansiYellow": yellow,
            "terminal.ansiBlue": blue,
            "terminal.ansiMagenta": magenta,
            "terminal.ansiCyan": cyan,
            "terminal.ansiWhite": fg,
            "terminal.ansiBrightBlack": muted,
        },
        "tokenColors": [
            { "scope": "comment", "settings": { "foreground": muted, "fontStyle": "italic" } },
            { "scope": "keyword", "settings": { "foreground": magenta } },
            { "scope": "string", "settings": { "foreground": green } },
            { "scope": "constant.numeric", "settings": { "foreground": yellow } },
            { "scope": "entity.name.function", "settings": { "foreground": blue } },
            { "scope": "entity.name.type", "settings": { "foreground": cyan } },
            { "scope": "invalid", "settings": { "foreground": red } },
        ]
    });
    serde_json::to_string_pretty(&val).unwrap_or_default() + "\n"
}

/// Renders the Gary `palette.toml` configuration file for `p`.
#[must_use]
pub fn render_gary_palette_toml(p: &NamedPalette) -> String {
    let bg = hex(p, "background", "#1a1b26");
    let fg = hex(p, "foreground", "#c0caf5");
    let accent = hex(p, "accent", "#7aa2f7");
    let good = hex(p, "green", "#9ece6a");
    let warn = hex(p, "yellow", "#e0af68");
    let bad = hex(p, "red", "#f7768e");
    let muted = hex(p, "muted", "#565f89");
    let surface = hex(p, "lighter_background", bg);
    format!(
        "mode = \"{}\"\nbackground = \"{bg}\"\nforeground = \"{fg}\"\naccent = \"{accent}\"\ngood = \"{good}\"\nwarn = \"{warn}\"\nbad = \"{bad}\"\nmuted = \"{muted}\"\nsurface = \"{surface}\"\n",
        p.mode.as_str()
    )
}
