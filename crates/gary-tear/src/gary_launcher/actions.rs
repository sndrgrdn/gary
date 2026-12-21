//! Action enum, app presets, and Tear choice schedule for `gary-launcher`.

use gary_launcher::AppEntry;
use serde::{Deserialize, Serialize};
use tear_host::Choice;

use super::edit_ref::INSERTS;

const ALL_APPS: [(&str, &str); 13] = [
    ("Safari", "/Applications/Safari.app"),
    ("Slack", "/Applications/Slack.app"),
    ("Visual Studio Code", "/Applications/Visual Studio Code.app"),
    ("Mail", "/Applications/Mail.app"),
    ("1Password", "/Applications/1Password.app"),
    ("Calendar", "/System/Applications/Calendar.app"),
    ("Calculator", "/System/Applications/Calculator.app"),
    ("Contacts", "/System/Applications/Contacts.app"),
    (
        "System Settings",
        "/System/Applications/System Settings.app",
    ),
    (
        "System Information",
        "/System/Applications/Utilities/System Information.app",
    ),
    ("Sublime Text", "/Applications/Sublime Text.app"),
    ("Spotify", "/Applications/Spotify.app"),
    ("Signal", "/Applications/Signal.app"),
];

const QUERIES: [&str; 31] = [
    "",
    "   \t ",
    "sa",
    "vsc",
    "1",
    "0.1 + 0.2",
    "15% of 240",
    "2^10",
    "sqrt(144)",
    "0xFF + 1",
    "100 km to mi",
    "0 c to f",
    "100 c to f",
    "1024 mib to gib",
    "16 px to rem",
    "255 to hex",
    "#ff5500 to rgb",
    "1700000000 to date",
    "now in tokyo",
    "100 usd to eur",
    "zzzznonexistent",
    "café résumé 日本語 — super long launcher query to verify zero bounce",
    "restart",
    "shut down",
    "quit gary",
    "lock screen",
    "sleep",
    "stay awake: system",
    "stay awake: display",
    "stay awake: off",
    "reload gary",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppsPreset {
    Empty,
    Sample,
    Many,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum LauncherAction {
    Toggle,
    Open,
    Dismiss,
    SetApps { preset: AppsPreset },
    SetFxRates { loaded: bool },
    SetUtcOffset { offset_secs: i32 },
    TypeQuery { query: String },
    InsertText { text: String },
    Backspace,
    DeleteWordBackward,
    SelectAll,
    MoveCaretLeft,
    MoveCaretRight,
    MoveSelection { delta: i32 },
    SelectIndex { index: usize },
    Submit,
    RevealSelected,
    CopySelected,
    ReloadFrecency,
}

pub(super) fn apps_for_preset(preset: AppsPreset) -> Vec<AppEntry> {
    let slice = match preset {
        AppsPreset::Empty => &ALL_APPS[..0],
        AppsPreset::Sample => &ALL_APPS[..5],
        AppsPreset::Many => &ALL_APPS[..],
    };
    slice
        .iter()
        .map(|&(name, path)| AppEntry {
            name: name.to_owned(),
            path: path.to_owned(),
            bundle_id: None,
        })
        .collect()
}

pub(super) fn launcher_choices() -> Vec<Choice<LauncherAction>> {
    let mut out = vec![
        Choice::exact(LauncherAction::Open).weight(4),
        Choice::exact(LauncherAction::Toggle).weight(3),
        Choice::exact(LauncherAction::Dismiss).weight(2),
        Choice::exact(LauncherAction::Backspace).weight(2),
        Choice::exact(LauncherAction::DeleteWordBackward).weight(2),
        Choice::exact(LauncherAction::SelectAll).weight(2),
        Choice::exact(LauncherAction::MoveCaretLeft).weight(2),
        Choice::exact(LauncherAction::MoveCaretRight).weight(2),
        Choice::exact(LauncherAction::Submit).weight(4),
        Choice::exact(LauncherAction::RevealSelected).weight(2),
        Choice::exact(LauncherAction::CopySelected).weight(3),
        Choice::exact(LauncherAction::ReloadFrecency).weight(2),
        Choice::exact(LauncherAction::SetApps {
            preset: AppsPreset::Empty,
        }),
        Choice::exact(LauncherAction::SetApps {
            preset: AppsPreset::Sample,
        }),
        Choice::exact(LauncherAction::SetApps {
            preset: AppsPreset::Many,
        })
        .weight(2),
        Choice::exact(LauncherAction::SetFxRates { loaded: false }),
        Choice::exact(LauncherAction::SetFxRates { loaded: true }).weight(2),
    ];
    out.extend(
        [0, 3_600, -18_000, 32_400]
            .into_iter()
            .map(|o| Choice::exact(LauncherAction::SetUtcOffset { offset_secs: o })),
    );
    out.extend(
        [
            (-1, 2),
            (1, 2),
            (-100, 1),
            (100, 1),
            (i32::MIN, 1),
            (i32::MAX, 1),
        ]
        .into_iter()
        .map(|(d, w)| Choice::exact(LauncherAction::MoveSelection { delta: d }).weight(w)),
    );
    out.extend(
        [0, 1, 7, 9]
            .into_iter()
            .map(|i| Choice::exact(LauncherAction::SelectIndex { index: i })),
    );
    out.extend(QUERIES.into_iter().map(|q| {
        Choice::exact(LauncherAction::TypeQuery {
            query: q.to_owned(),
        })
        .weight(2)
    }));
    out.extend(
        INSERTS
            .into_iter()
            .map(|t| Choice::exact(LauncherAction::InsertText { text: t.to_owned() }).weight(2)),
    );
    out
}
