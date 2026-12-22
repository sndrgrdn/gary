//! Exhaustive Dark/Light CPU layout matrix checks built on `layout_check`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gary_launcher::{
    ActivateRowFn, BuiltInCommand, FrecencyStore, FxRates, LauncherEffect, LauncherEvent,
    LauncherMachine, LauncherPhase, render_launcher_interactive, result_row_key,
};
use gary_ui::ThemeTokens;
use rune::render::cpu_boot::attach_text;
use rune::{El, ElementInfo, Env, Pixels, Runtime, col, row};
use tear_host::Failure;

use super::super::actions::{AppsPreset, apps_for_preset};
use super::super::{BASE_NOW_UNIX, SAMPLE_FX_JSON};
use super::layout_check::{check_rendered_frame_with, with_rendered_elements};
use super::{
    RenderCtx, SIZE_EPS, assert_near, assert_true, find_by_key, sample_app_icons, subtree_indices,
};

const LONG_QUERY_89: &str =
    "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_tail_end_marker!";
const REASONABLE_CALC_QUERIES: [&str; 17] = [
    "0.1 + 0.2",
    "15% of 240",
    "2^10",
    "sqrt(144)",
    "0xFF + 1",
    "1000000*123456789",
    "100 km to mi",
    "0 c to f",
    "100 c to f",
    "1024 mib to gib",
    "16 px to rem",
    "255 to hex",
    "0xff to bin",
    "#ff5500 to rgb",
    "#ff6b35 to rgb",
    "1700000000 to date",
    "now in tokyo",
];

fn surface_height(
    phase: &LauncherPhase,
    tokens: &ThemeTokens,
    icons: &BTreeMap<String, Pixels>,
) -> Result<f32, Failure> {
    with_rendered_elements(phase, tokens, icons, |elements| {
        find_by_key(elements, "launcher.surface")
            .map(|e| e.rect[3])
            .ok_or_else(|| Failure::assert("render-surface-missing", "height check"))
    })
}

fn query_text_left_x(
    phase: &LauncherPhase,
    tokens: &ThemeTokens,
    icons: &BTreeMap<String, Pixels>,
) -> Result<f32, Failure> {
    with_rendered_elements(phase, tokens, icons, |elements| {
        find_by_key(elements, "launcher.query.text")
            .map(|e| e.rect[0])
            .ok_or_else(|| Failure::assert("render-query-text-missing", "x check"))
    })
}

fn check_long_query_tail(
    machine: &mut LauncherMachine,
    tokens: &ThemeTokens,
    icons: &BTreeMap<String, Pixels>,
    query: &str,
    marker: &str,
) -> Result<(), Failure> {
    drop(machine.step(LauncherEvent::Open, BASE_NOW_UNIX));
    drop(machine.step(LauncherEvent::SetQuery(query.to_owned()), BASE_NOW_UNIX));
    with_rendered_elements(machine.phase(), tokens, icons, |elements| {
        let search = find_by_key(elements, "launcher.search")
            .ok_or_else(|| Failure::assert("render-search-missing", "long query"))?;
        let caret = find_by_key(elements, "launcher.query.caret")
            .ok_or_else(|| Failure::assert("render-long-caret-missing", "long query"))?;
        assert_true(
            caret.rect[0] >= search.rect[0]
                && caret.rect[0] + caret.rect[2] <= search.rect[0] + search.rect[2],
            "render-long-caret-inside",
            format!("caret {:?} escaped search {:?}", caret.rect, search.rect),
        )?;
        let before_texts: Vec<&ElementInfo> = subtree_indices(elements, "launcher.query.text")
            .into_iter()
            .filter_map(|i| elements.get(i))
            .filter(|e| !e.exiting && e.text.is_some() && e.rect[0] < caret.rect[0])
            .collect();
        let keeps_tail = before_texts
            .iter()
            .any(|el| el.text.as_deref().is_some_and(|t| t.contains(marker)) && !el.text_cut);
        assert_true(
            keeps_tail,
            "render-long-query-tail-visible",
            format!(
                "long query (len={}) truncated or hid tail marker {marker:?} before caret; segments={:?}",
                query.chars().count(),
                before_texts
                    .iter()
                    .map(|e| (e.text.as_deref(), e.text_cut))
                    .collect::<Vec<_>>()
            ),
        )?;
        Ok(())
    })
}

struct ClickState {
    phase: LauncherPhase,
    tokens: ThemeTokens,
    icons: BTreeMap<String, Pixels>,
    on_activate: ActivateRowFn,
}

fn render_click_view(state: &ClickState, _cx: &mut rune::Cx<ClickState>) -> El {
    row()
        .w_full()
        .h_full()
        .child(col().child(render_launcher_interactive(
            &state.phase,
            &state.tokens,
            &state.icons,
            Some(&state.on_activate),
        )))
}

fn check_subviews_layout(tokens: &ThemeTokens) -> Result<(), Failure> {
    use gary_launcher::{
        CalcHistoryStore, EmojiPrefsStore, LAUNCHER_SHADOW_PAD, LAUNCHER_WIDTH, QuerySelection,
        render_calc_history_view, render_emoji_view, render_schedule_view,
    };
    use gary_types::{CalendarEvent, CalendarSnapshot, PermissionState};
    use rune::render::cpu_boot::attach_text;
    use rune::{El, Env, Runtime};

    use crate::ui_check::SCALE;

    let w = LAUNCHER_WIDTH + LAUNCHER_SHADOW_PAD * 2.0;
    let h = 520.0;

    struct EmojiSt {
        prefs: EmojiPrefsStore,
        tokens: ThemeTokens,
    }
    fn emoji_v(st: &EmojiSt, _cx: &mut rune::Cx<EmojiSt>) -> El {
        col()
            .w_full()
            .h_full()
            .items_start()
            .child(render_emoji_view(
                "",
                QuerySelection::Caret(0),
                0,
                &st.prefs,
                &st.tokens,
                None,
            ))
    }

    let mut emoji_prefs = EmojiPrefsStore::new();
    let _ = emoji_prefs.toggle_pin("🚀");
    emoji_prefs.record_recent("🔥");
    let mut rt_emoji = Runtime::new(
        EmojiSt {
            prefs: emoji_prefs,
            tokens: *tokens,
        },
        emoji_v,
        (w, h),
        Env::new(true, SCALE),
    );
    attach_text(&mut rt_emoji.text.atlas);
    rt_emoji.settle_all();
    let _ = rt_emoji.frame(0.0);
    let emoji_els = rt_emoji.elements();
    let surface = emoji_els
        .iter()
        .find(|e| e.key.as_deref() == Some("launcher.surface"))
        .ok_or_else(|| Failure::assert("emoji-surface-missing", "no surface"))?;
    assert_true(
        (surface.rect[2] - LAUNCHER_WIDTH).abs() <= 1.0,
        "emoji-surface-width",
        format!("w={}", surface.rect[2]),
    )?;
    for el in &emoji_els {
        if el.text_cut {
            return Err(Failure::assert(
                "emoji-text-cut",
                format!("key={:?}", el.key),
            ));
        }
    }

    struct SchedSt {
        cal: CalendarSnapshot,
        tokens: ThemeTokens,
    }
    fn sched_v(st: &SchedSt, _cx: &mut rune::Cx<SchedSt>) -> El {
        col()
            .w_full()
            .h_full()
            .items_start()
            .child(render_schedule_view(
                "",
                QuerySelection::Caret(0),
                0,
                &st.cal,
                BASE_NOW_UNIX,
                0,
                &st.tokens,
                None,
            ))
    }

    let cal = CalendarSnapshot {
        permission: PermissionState::Granted,
        events: vec![CalendarEvent {
            id: "ev-1".to_owned(),
            title: "Design Sync".to_owned(),
            calendar_name: "Work".to_owned(),
            calendar_color: Some([90, 150, 255]),
            start_unix: (BASE_NOW_UNIX as i64) + 1_200,
            end_unix: (BASE_NOW_UNIX as i64) + 3_000,
            all_day: false,
            location: None,
            meeting_url: Some("https://meet.google.com/abc-defg-hij".to_owned()),
        }],
    };
    let mut rt_sched = Runtime::new(
        SchedSt {
            cal,
            tokens: *tokens,
        },
        sched_v,
        (w, h),
        Env::new(true, SCALE),
    );
    attach_text(&mut rt_sched.text.atlas);
    rt_sched.settle_all();
    let _ = rt_sched.frame(0.0);
    let sched_els = rt_sched.elements();
    let sched_surface = sched_els
        .iter()
        .find(|e| e.key.as_deref() == Some("launcher.surface"))
        .ok_or_else(|| Failure::assert("schedule-surface-missing", "no surface"))?;
    assert_true(
        (sched_surface.rect[2] - LAUNCHER_WIDTH).abs() <= 1.0,
        "schedule-surface-width",
        format!("w={}", sched_surface.rect[2]),
    )?;
    for el in &sched_els {
        if el.text_cut {
            return Err(Failure::assert(
                "schedule-text-cut",
                format!("key={:?}", el.key),
            ));
        }
    }

    let mut rt_sched_denied = Runtime::new(
        SchedSt {
            cal: CalendarSnapshot {
                permission: PermissionState::NotDetermined,
                events: Vec::new(),
            },
            tokens: *tokens,
        },
        sched_v,
        (w, h),
        Env::new(true, SCALE),
    );
    attach_text(&mut rt_sched_denied.text.atlas);
    rt_sched_denied.settle_all();
    let _ = rt_sched_denied.frame(0.0);
    let denied_els = rt_sched_denied.elements();
    let denied_surface = denied_els
        .iter()
        .find(|e| e.key.as_deref() == Some("launcher.surface"))
        .ok_or_else(|| Failure::assert("schedule-denied-surface-missing", "no surface"))?;
    assert_true(
        (denied_surface.rect[2] - LAUNCHER_WIDTH).abs() <= 1.0,
        "schedule-denied-surface-width",
        format!("w={}", denied_surface.rect[2]),
    )?;
    assert_true(
        denied_els
            .iter()
            .any(|e| e.key.as_deref() == Some("launcher.schedule.grant")),
        "schedule-denied-grant-missing",
        "expected grant button",
    )?;
    for el in &denied_els {
        if el.text_cut {
            return Err(Failure::assert(
                "schedule-denied-text-cut",
                format!("key={:?}", el.key),
            ));
        }
    }

    struct HistSt {
        hist: CalcHistoryStore,
        tokens: ThemeTokens,
    }
    fn hist_v(st: &HistSt, _cx: &mut rune::Cx<HistSt>) -> El {
        col()
            .w_full()
            .h_full()
            .items_start()
            .child(render_calc_history_view(
                "",
                QuerySelection::Caret(0),
                0,
                &st.hist,
                &st.tokens,
                None,
            ))
    }

    let mut hist = CalcHistoryStore::new();
    hist.record("sin(30°)", "0.5", "0.5", BASE_NOW_UNIX);
    let mut rt_hist = Runtime::new(
        HistSt {
            hist,
            tokens: *tokens,
        },
        hist_v,
        (w, h),
        Env::new(true, SCALE),
    );
    attach_text(&mut rt_hist.text.atlas);
    rt_hist.settle_all();
    let _ = rt_hist.frame(0.0);
    let hist_els = rt_hist.elements();
    let hist_surface = hist_els
        .iter()
        .find(|e| e.key.as_deref() == Some("launcher.surface"))
        .ok_or_else(|| Failure::assert("calc-history-surface-missing", "no surface"))?;
    assert_true(
        (hist_surface.rect[2] - LAUNCHER_WIDTH).abs() <= 1.0,
        "calc-history-surface-width",
        format!("w={}", hist_surface.rect[2]),
    )?;
    for el in &hist_els {
        if el.text_cut {
            return Err(Failure::assert(
                "calc-history-text-cut",
                format!("key={:?}", el.key),
            ));
        }
    }
    Ok(())
}

fn check_interactive_callback(tokens: &ThemeTokens) -> Result<(), Failure> {
    let clicked = Arc::new(AtomicUsize::new(usize::MAX));
    let clicked_cb = Arc::clone(&clicked);
    let cb: ActivateRowFn = Arc::new(move |idx| {
        clicked_cb.store(idx, Ordering::Relaxed);
    });
    let apps = apps_for_preset(AppsPreset::Many);
    let (icons, _) = sample_app_icons(&apps);
    let mut machine = LauncherMachine::new(apps, FrecencyStore::new());
    drop(machine.step(LauncherEvent::Open, BASE_NOW_UNIX));
    drop(machine.step(LauncherEvent::SetQuery("safari".to_owned()), BASE_NOW_UNIX));
    let mut rt = Runtime::new(
        ClickState {
            phase: machine.phase().clone(),
            tokens: *tokens,
            icons,
            on_activate: cb,
        },
        render_click_view,
        (gary_launcher::LAUNCHER_WIDTH, 400.0),
        Env::new(true, 2.0),
    );
    rt.transparent = true;
    attach_text(&mut rt.text.atlas);
    let _ = rt.frame(1.0 / 60.0);
    assert_true(
        clicked.load(Ordering::Relaxed) == usize::MAX,
        "render-interactive-no-spurious-click",
        "rendering interactive launcher fired click callback",
    )?;
    rt.click(&result_row_key(0));
    let _ = rt.frame(1.0 / 60.0);
    assert_true(
        clicked.load(Ordering::Relaxed) == 0,
        "render-interactive-click-fires",
        format!(
            "clicking row 0 expected callback index 0, got {}",
            clicked.load(Ordering::Relaxed)
        ),
    )?;
    Ok(())
}

pub(super) fn check_layout_matrix(theme_name: &str, tokens: &ThemeTokens) -> Result<(), Failure> {
    let apps = apps_for_preset(AppsPreset::Many);
    let (icons, _) = sample_app_icons(&apps);
    let ctx = RenderCtx {
        now_unix: BASE_NOW_UNIX,
        utc_offset_secs: 0,
        fx_loaded: true,
        apps_preset: AppsPreset::Many,
    };
    let fx = FxRates::parse_frankfurter_json(SAMPLE_FX_JSON, BASE_NOW_UNIX)
        .map_err(|e| Failure::assert("matrix-fx", e))?;
    let mut machine = LauncherMachine::new(apps, FrecencyStore::new());
    drop(machine.step(LauncherEvent::SetFxRates(fx), BASE_NOW_UNIX));
    drop(machine.step(LauncherEvent::SetUtcOffset(0), BASE_NOW_UNIX));

    let mut errors = Vec::new();
    let mut record = |label: &str, res: Result<(), Failure>| {
        if let Err(err) = res {
            errors.push(format!("{label}: {err}"));
        }
    };

    record(
        "hidden",
        check_rendered_frame_with(machine.phase(), ctx, tokens, &icons),
    );
    drop(machine.step(LauncherEvent::Open, BASE_NOW_UNIX));
    record(
        "empty_open",
        check_rendered_frame_with(machine.phase(), ctx, tokens, &icons),
    );

    drop(machine.step(LauncherEvent::SetQuery("2+2".to_owned()), BASE_NOW_UNIX));
    let calc_h = surface_height(machine.phase(), tokens, &icons)?;
    drop(machine.step(LauncherEvent::SetQuery("safari".to_owned()), BASE_NOW_UNIX));
    let app_h = surface_height(machine.phase(), tokens, &icons)?;
    drop(machine.step(
        LauncherEvent::SetQuery("lock screen".to_owned()),
        BASE_NOW_UNIX,
    ));
    let cmd_h = surface_height(machine.phase(), tokens, &icons)?;
    record(
        "height_calc_eq_app",
        assert_near(
            &format!("{theme_name}-1row-calc-eq-app-h"),
            calc_h,
            app_h,
            SIZE_EPS,
        ),
    );
    record(
        "height_calc_eq_cmd",
        assert_near(
            &format!("{theme_name}-1row-calc-eq-cmd-h"),
            calc_h,
            cmd_h,
            SIZE_EPS,
        ),
    );

    for query in REASONABLE_CALC_QUERIES {
        drop(machine.step(LauncherEvent::Open, BASE_NOW_UNIX));
        drop(machine.step(LauncherEvent::SetQuery(query.to_owned()), BASE_NOW_UNIX));
        record(
            query,
            check_rendered_frame_with(machine.phase(), ctx, tokens, &icons),
        );
    }

    drop(machine.step(LauncherEvent::Open, BASE_NOW_UNIX));
    drop(machine.step(LauncherEvent::SetQuery("restart".to_owned()), BASE_NOW_UNIX));
    let x_caret = query_text_left_x(machine.phase(), tokens, &icons)?;
    drop(machine.step(LauncherEvent::SelectAll, BASE_NOW_UNIX));
    let x_all = query_text_left_x(machine.phase(), tokens, &icons)?;
    record(
        "cmd_a_no_shift",
        assert_near(
            &format!("{theme_name}-cmd-a-no-shift"),
            x_all,
            x_caret,
            SIZE_EPS,
        ),
    );

    let marker_512 = "TAIL_512_END!";
    let q512 = format!("{}{marker_512}", "a".repeat(512 - marker_512.len()));
    record(
        "long_query_89",
        check_long_query_tail(&mut machine, tokens, &icons, LONG_QUERY_89, "marker!"),
    );
    record(
        "long_query_512",
        check_long_query_tail(&mut machine, tokens, &icons, &q512, marker_512),
    );

    let unicode_tail = "日本語€!";
    let q_uni = format!("{}{unicode_tail}", "é".repeat(85));
    record(
        "long_query_unicode",
        check_long_query_tail(&mut machine, tokens, &icons, &q_uni, unicode_tail),
    );

    let wide_tail = "WMwm!";
    let q_wide = format!("{}{wide_tail}", "W".repeat(75));
    record(
        "long_query_wide_w",
        check_long_query_tail(&mut machine, tokens, &icons, &q_wide, wide_tail),
    );

    drop(machine.step(LauncherEvent::Open, BASE_NOW_UNIX));
    drop(machine.step(LauncherEvent::SetQuery("W".repeat(80)), BASE_NOW_UNIX));
    for _ in 0..40 {
        drop(machine.step(LauncherEvent::MoveCaretLeft, BASE_NOW_UNIX));
    }
    record(
        "long_query_wide_mid_caret",
        with_rendered_elements(machine.phase(), tokens, &icons, |elements| {
            let search = find_by_key(elements, "launcher.search")
                .ok_or_else(|| Failure::assert("render-search-missing", "mid caret"))?;
            let caret = find_by_key(elements, "launcher.query.caret")
                .ok_or_else(|| Failure::assert("render-mid-caret-missing", "mid caret"))?;
            assert_true(
                caret.rect[0] >= search.rect[0]
                    && caret.rect[0] + caret.rect[2] <= search.rect[0] + search.rect[2],
                "render-mid-caret-inside",
                format!("caret {:?} escaped search {:?}", caret.rect, search.rect),
            )?;
            for idx in subtree_indices(elements, "launcher.query.text") {
                if let Some(el) = elements.get(idx)
                    && el.text.is_some()
                {
                    assert_true(
                        !el.text_cut,
                        "render-mid-caret-not-cut",
                        format!("mid-caret segment truncated: {:?}", el.text),
                    )?;
                }
            }
            Ok(())
        }),
    );

    for q in ["1", "a", "s", "   \t ", "zzzznonexistent"] {
        drop(machine.step(LauncherEvent::Open, BASE_NOW_UNIX));
        drop(machine.step(LauncherEvent::SetQuery(q.to_owned()), BASE_NOW_UNIX));
        record(
            q,
            check_rendered_frame_with(machine.phase(), ctx, tokens, &icons),
        );
    }

    for cmd in BuiltInCommand::ALL {
        drop(machine.step(LauncherEvent::Open, BASE_NOW_UNIX));
        drop(machine.step(
            LauncherEvent::SetQuery(cmd.title().to_owned()),
            BASE_NOW_UNIX,
        ));
        record(
            cmd.title(),
            check_rendered_frame_with(machine.phase(), ctx, tokens, &icons),
        );
        if cmd.needs_confirm() {
            let first = machine.step(LauncherEvent::Submit, BASE_NOW_UNIX);
            record(
                "confirm_first",
                assert_true(
                    first.is_empty(),
                    "matrix-confirm-first-no-effects",
                    format!("{cmd:?} emitted {first:?} on first Enter"),
                ),
            );
            record(
                "confirm_gate",
                check_rendered_frame_with(machine.phase(), ctx, tokens, &icons),
            );
            let second = machine.step(LauncherEvent::Submit, BASE_NOW_UNIX);
            record(
                "confirm_second",
                assert_true(
                    second.contains(&LauncherEffect::RunCommand(cmd)),
                    "matrix-confirm-second-runs",
                    format!("{cmd:?} did not run on second Enter: {second:?}"),
                ),
            );
        }
    }

    record("subviews_layout", check_subviews_layout(tokens));
    record("interactive_callback", check_interactive_callback(tokens));
    if !errors.is_empty() {
        return Err(Failure::assert("layout-matrix", errors.join("\n")));
    }
    Ok(())
}
