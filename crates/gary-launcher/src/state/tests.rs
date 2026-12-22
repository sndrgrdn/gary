use gary_types::{CalendarEvent, CalendarSnapshot, PermissionState};
use tear_pbt::prelude::*;

use super::{
    LauncherEffect, LauncherEvent, LauncherMachine, LauncherPhase, LauncherSubView, QuerySelection,
};
use crate::frecency::FrecencyStore;
use crate::search::{AppEntry, BuiltInCommand, LauncherRow};

fn sample_apps() -> Vec<AppEntry> {
    vec![
        AppEntry {
            name: "Safari".to_owned(),
            path: "/Applications/Safari.app".to_owned(),
            bundle_id: Some("com.apple.Safari".to_owned()),
        },
        AppEntry {
            name: "Firefox".to_owned(),
            path: "/Applications/Firefox.app".to_owned(),
            bundle_id: Some("org.mozilla.firefox".to_owned()),
        },
        AppEntry {
            name: "Slack".to_owned(),
            path: "/Applications/Slack.app".to_owned(),
            bundle_id: Some("com.tinyspeck.slackmacgap".to_owned()),
        },
    ]
}

fn sample_calendar(now: u64) -> CalendarSnapshot {
    CalendarSnapshot {
        permission: PermissionState::Granted,
        events: vec![CalendarEvent {
            id: "ev-1".to_owned(),
            title: "Design Review".to_owned(),
            calendar_name: "Work".to_owned(),
            calendar_color: Some([80, 140, 255]),
            start_unix: (now as i64) + 600,
            end_unix: (now as i64) + 2_400,
            all_day: false,
            location: None,
            meeting_url: Some("https://meet.google.com/abc-defg-hij".to_owned()),
        }],
    }
}

#[tear_pbt::test]
fn empty_state_learning_favorites_and_confirm_gate_hold() {
    property(gens::constant(()), |_cx, ()| {
        let now = 1_700_000_000u64;
        let mut machine = LauncherMachine::new(sample_apps(), FrecencyStore::new());
        drop(machine.step(LauncherEvent::SetCalendar(sample_calendar(now)), now));

        let show_fx = machine.step(LauncherEvent::Open, now);
        prop_assert_eq!(show_fx, vec![LauncherEffect::Show]);
        prop_assert!(machine.check_invariants().is_ok());
        if let LauncherPhase::Open { results, .. } = machine.phase() {
            prop_assert!(matches!(results.first(), Some(LauncherRow::Meeting(_))));
        } else {
            prop_assert!(false, "expected open");
        }

        // Submit meeting -> hides first and opens meeting URL.
        let join_fx = machine.step(LauncherEvent::Submit, now);
        prop_assert_eq!(join_fx.first(), Some(&LauncherEffect::Hide));
        prop_assert!(join_fx.contains(&LauncherEffect::OpenUrl(
            "https://meet.google.com/abc-defg-hij".to_owned()
        )));

        // Submitting "firefox" records a learned binding for "firefox".
        drop(machine.step(LauncherEvent::Open, now));
        drop(machine.step(LauncherEvent::SetQuery("firefox".to_owned()), now));
        let launch_fx = machine.step(LauncherEvent::Submit, now);
        prop_assert!(launch_fx.contains(&LauncherEffect::SavePrefs));
        prop_assert_eq!(
            machine
                .prefs()
                .learned
                .get("firefox")
                .map(|t| t.key.as_str()),
            Some("/Applications/Firefox.app")
        );
        // Explicit learned binding for shorthand "ff" promotes Firefox above alphabetical order.
        drop(machine.step(LauncherEvent::Open, now));
        drop(machine.step(LauncherEvent::SetQuery("ff".to_owned()), now));
        let mut prefs = machine.prefs().clone();
        prefs.learn_term("ff", "/Applications/Firefox.app", now);
        drop(machine.step(LauncherEvent::SetPrefs(prefs), now));
        if let LauncherPhase::Open { results, .. } = machine.phase() {
            prop_assert!(matches!(
                results.first(),
                Some(LauncherRow::App(a)) if a.name == "Firefox"
            ));
        }
        // Toggle favorite.
        let fav_fx = machine.step(LauncherEvent::ToggleFavorite, now);
        prop_assert_eq!(fav_fx, vec![LauncherEffect::SavePrefs]);
        prop_assert!(machine.prefs().is_favorite("/Applications/Firefox.app"));

        // Destructive confirm gate.
        drop(machine.step(LauncherEvent::SetQuery("restart".to_owned()), now));
        let first = machine.step(LauncherEvent::Submit, now);
        prop_assert!(first.is_empty());
        let second = machine.step(LauncherEvent::Submit, now);
        prop_assert_eq!(second.first(), Some(&LauncherEffect::Hide));
        prop_assert!(second.contains(&LauncherEffect::RunCommand(BuiltInCommand::Restart)));
        prop_assert!(machine.check_invariants().is_ok());
    })
    .check();
}

#[tear_pbt::test]
fn subviews_emoji_schedule_and_calc_history_behave_correctly() {
    property(gens::constant(()), |_cx, ()| {
        let now = 1_700_000_000u64;
        let mut machine = LauncherMachine::new(sample_apps(), FrecencyStore::new());

        // Direct Emoji hotkey opens Emoji sub-view and Esc closes directly.
        let open_fx = machine.step(LauncherEvent::OpenEmojiDirect, now);
        prop_assert_eq!(open_fx, vec![LauncherEffect::Show]);
        prop_assert_eq!(machine.sub_view(), LauncherSubView::Emoji);
        drop(machine.step(LauncherEvent::SetQuery("lol".to_owned()), now));
        let pin_fx = machine.step(LauncherEvent::TogglePinEmoji, now);
        prop_assert_eq!(pin_fx, vec![LauncherEffect::SaveEmojiPrefs]);
        let tone_fx = machine.step(LauncherEvent::CycleSkinTone, now);
        prop_assert_eq!(tone_fx, vec![LauncherEffect::SaveEmojiPrefs]);
        let paste_fx = machine.step(LauncherEvent::Submit, now);
        prop_assert_eq!(paste_fx.first(), Some(&LauncherEffect::Hide));
        prop_assert!(
            paste_fx
                .iter()
                .any(|f| matches!(f, LauncherEffect::PasteText(_)))
        );
        prop_assert_eq!(machine.sub_view(), LauncherSubView::Root);

        // Math submission saves to calculator history and PasteSelected emits PasteText.
        drop(machine.step(LauncherEvent::Open, now));
        drop(machine.step(LauncherEvent::SetQuery("sin(30°)".to_owned()), now));
        let paste_math = machine.step(LauncherEvent::PasteSelected, now);
        prop_assert!(paste_math.contains(&LauncherEffect::SaveCalcHistory));
        prop_assert!(paste_math.contains(&LauncherEffect::PasteText("0.5".to_owned())));
        prop_assert_eq!(machine.calc_history().entries().len(), 1);

        // UTF-8 caret + SelectAll invariants hold.
        drop(machine.step(LauncherEvent::Open, now));
        drop(machine.step(LauncherEvent::InsertText("café 🚀".to_owned()), now));
        drop(machine.step(LauncherEvent::SelectAll, now));
        if let LauncherPhase::Open { selection, .. } = machine.phase() {
            prop_assert_eq!(*selection, QuerySelection::All);
        }
        drop(machine.step(LauncherEvent::MoveCaretLeft, now));
        prop_assert!(machine.check_invariants().is_ok());

        // Schedule direct without permission requests calendar access on Enter.
        drop(machine.step(LauncherEvent::OpenScheduleDirect, now));
        prop_assert_eq!(machine.sub_view(), LauncherSubView::Schedule);
        let auth_fx = machine.step(LauncherEvent::Submit, now);
        prop_assert_eq!(auth_fx, vec![LauncherEffect::RequestCalendarAccess]);
        let esc_fx = machine.step(LauncherEvent::Dismiss, now);
        prop_assert_eq!(esc_fx, vec![LauncherEffect::Hide]);
        prop_assert!(machine.check_invariants().is_ok());
    })
    .check();
}
