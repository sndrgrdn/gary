//! Headless Rune render/layout checks for `gary_launcher::render_launcher`.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use gary_config::{Palette, Theme};
use gary_launcher::{
    BuiltInCommand, CALC_ROW_KEY, FrecencyStore, FxRates, LAUNCHER_WIDTH, LauncherEffect,
    LauncherEvent, LauncherMachine, LauncherPhase, LauncherRow, QuerySelection, SEARCH_BAR_HEIGHT,
    render_launcher, result_row_key,
};
use gary_ui::ThemeTokens;
use rune::render::cpu_boot::attach_text;
use rune::{El, ElementInfo, Env, Pixels, Runtime, col, row};
use tear_host::Failure;

use super::actions::{AppsPreset, apps_for_preset};
use super::{BASE_NOW_UNIX, SAMPLE_FX_JSON, utc_label};

const VIEWPORT_HEIGHT: f32 = 900.0;
const MAX_CARD_HEIGHT: f32 = 520.0;
const SIZE_EPS: f32 = 0.5;

const FOOTER_LABELS: [&str; 5] = ["Navigate", "Open", "Reveal", "Copy", "Close"];

struct RenderState {
    phase: LauncherPhase,
    tokens: ThemeTokens,
    icons: BTreeMap<String, Pixels>,
}

fn render_view(state: &RenderState, _cx: &mut rune::Cx<RenderState>) -> El {
    row().w_full().h_full().child(col().child(render_launcher(
        &state.phase,
        &state.tokens,
        &state.icons,
    )))
}

thread_local! {
    static ENGINE: RefCell<Option<Runtime<RenderState>>> = const { RefCell::new(None) };
}

static MATRIX_CHECKED: AtomicBool = AtomicBool::new(false);

fn with_rendered_elements<R>(
    phase: &LauncherPhase,
    f: impl FnOnce(&[ElementInfo]) -> Result<R, Failure>,
) -> Result<R, Failure> {
    ENGINE.with(|cell| {
        let mut slot = cell.borrow_mut();
        let rt = slot.get_or_insert_with(|| {
            let tokens = ThemeTokens::from_theme(&Theme::from_palette(&Palette::default()));
            let mut rt = Runtime::new(
                RenderState {
                    phase: LauncherPhase::Hidden,
                    tokens,
                    icons: BTreeMap::new(),
                },
                render_view,
                (LAUNCHER_WIDTH, VIEWPORT_HEIGHT),
                Env::new(true, 2.0),
            );
            rt.transparent = true;
            attach_text(&mut rt.text.atlas);
            rt
        });
        rt.set_viewport((LAUNCHER_WIDTH, VIEWPORT_HEIGHT), 2.0);
        rt.state.phase = phase.clone();
        rt.settle_all();
        let _ = rt.step_headless(0.0);
        let _ = rt.step_headless(0.0);
        let out = f(&rt.elements());
        rt.state.phase = LauncherPhase::Hidden;
        out
    })
}

fn assert_true(cond: bool, check: &str, msg: impl Into<String>) -> Result<(), Failure> {
    if cond {
        Ok(())
    } else {
        Err(Failure::assert(check, msg.into()))
    }
}

fn assert_near(check: &str, got: f32, want: f32, eps: f32) -> Result<(), Failure> {
    if got.is_finite() && (got - want).abs() <= eps {
        Ok(())
    } else {
        Err(Failure::mismatch(
            check,
            format!("{want} (±{eps})"),
            format!("{got}"),
        ))
    }
}

fn count_by_key(elements: &[ElementInfo], key: &str) -> usize {
    elements
        .iter()
        .filter(|e| e.key.as_deref() == Some(key))
        .count()
}

fn find_by_key<'a>(elements: &'a [ElementInfo], key: &str) -> Option<&'a ElementInfo> {
    elements.iter().find(|e| e.key.as_deref() == Some(key))
}

fn has_text(elements: &[ElementInfo], target: &str) -> bool {
    elements.iter().any(|e| e.text.as_deref() == Some(target))
}

fn find_subtree_text<'a>(
    elements: &'a [ElementInfo],
    root_key: &str,
    target: &str,
) -> Option<&'a ElementInfo> {
    let root_idx = elements
        .iter()
        .position(|e| e.key.as_deref() == Some(root_key))?;
    let mut stack = vec![root_idx];
    while let Some(idx) = stack.pop() {
        if let Some(el) = elements.get(idx)
            && el.text.as_deref() == Some(target)
        {
            return Some(el);
        }
        for (child_idx, el) in elements.iter().enumerate() {
            if el.parent == Some(idx) {
                stack.push(child_idx);
            }
        }
    }
    None
}

fn subtree_has_text(elements: &[ElementInfo], root_key: &str, target: &str) -> bool {
    find_subtree_text(elements, root_key, target).is_some()
}

fn assert_subtree_text_not_cut(
    elements: &[ElementInfo],
    root_key: &str,
    target: &str,
    check: &str,
) -> Result<(), Failure> {
    let el = find_subtree_text(elements, root_key, target)
        .ok_or_else(|| Failure::assert(check, format!("expected {target:?} in {root_key}")))?;
    assert_true(
        !el.text_cut,
        check,
        format!("text {target:?} was truncated in {root_key}"),
    )
}

fn check_rect_sanity(elements: &[ElementInfo]) -> Result<(), Failure> {
    for el in elements {
        let [x, y, w, h] = el.rect;
        let ok = x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite();
        assert_true(ok, "render-rect-finite", format!("non-finite rect {el:?}"))?;
        assert_true(
            w >= 0.0 && h >= 0.0,
            "render-rect-non-negative",
            format!("negative size {w}x{h} on {:?} ({})", el.key, el.path),
        )?;
    }
    Ok(())
}

fn check_search_bar_geometry(elements: &[ElementInfo], label: &str) -> Result<(), Failure> {
    let search = find_by_key(elements, "launcher.search")
        .ok_or_else(|| Failure::assert("render-search-missing", label))?;
    let [_x, y, w, h] = search.rect;
    assert_near("render-search-y", y, 0.0, SIZE_EPS)?;
    assert_near("render-search-w", w, LAUNCHER_WIDTH, SIZE_EPS)?;
    assert_near("render-search-h", h, SEARCH_BAR_HEIGHT, SIZE_EPS)?;
    Ok(())
}

fn tokyo_clock_label(now_unix: u64) -> String {
    let tod_mins = i64::try_from(now_unix).unwrap_or(0).rem_euclid(86_400) / 60;
    let wrapped = (tod_mins + 9 * 60).rem_euclid(1_440);
    format!("{:02}:{:02} JST", wrapped / 60, wrapped % 60)
}

fn expected_calc_display(
    query: &str,
    now_unix: u64,
    utc_offset_secs: i32,
    fx_loaded: bool,
) -> Option<String> {
    let out = match query {
        "0.1 + 0.2" => "0.3".to_owned(),
        "15% of 240" => "36".to_owned(),
        "2^10" => "1024".to_owned(),
        "sqrt(144)" => "12".to_owned(),
        "0xFF + 1" => "256".to_owned(),
        "100 km to mi" => "62.1371 mi".to_owned(),
        "0 c to f" => "32 °F".to_owned(),
        "100 c to f" => "212 °F".to_owned(),
        "1024 mib to gib" => "1 GiB".to_owned(),
        "16 px to rem" => "1 rem".to_owned(),
        "255 to hex" => "0xFF".to_owned(),
        "#ff5500 to rgb" => "rgb(255, 85, 0)".to_owned(),
        "1700000000 to date" => {
            let offset = i64::from(utc_offset_secs);
            let local = 1_700_000_000_i64 + offset;
            let days = local.div_euclid(86_400);
            let sod = local.rem_euclid(86_400);
            let (year, month, day) = civil_from_days(days);
            format!(
                "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} {}",
                sod / 3_600,
                (sod % 3_600) / 60,
                sod % 60,
                utc_label(utc_offset_secs)
            )
        }
        "now in tokyo" => tokyo_clock_label(now_unix),
        "100 usd to eur" if fx_loaded => "90.91 EUR".to_owned(),
        _ => return None,
    };
    Some(out)
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d)
}

#[derive(Clone, Copy)]
pub(super) struct RenderCtx {
    pub(super) now_unix: u64,
    pub(super) utc_offset_secs: i32,
    pub(super) fx_loaded: bool,
    pub(super) apps_preset: AppsPreset,
}

fn check_open_semantics(
    elements: &[ElementInfo],
    query: &str,
    results: &[LauncherRow],
    confirming: Option<BuiltInCommand>,
    ctx: RenderCtx,
) -> Result<(), Failure> {
    if results.is_empty() {
        assert_true(
            count_by_key(elements, "launcher.empty") == 1,
            "render-empty-present",
            format!("expected launcher.empty for {query:?}"),
        )?;
        assert_true(
            has_text(elements, "No matching results"),
            "render-empty-text",
            format!("missing empty text for {query:?}"),
        )?;
        assert_true(
            count_by_key(elements, "launcher.results") == 0,
            "render-empty-no-results",
            format!("unexpected launcher.results for {query:?}"),
        )?;
    } else {
        assert_true(
            count_by_key(elements, "launcher.results") == 1,
            "render-results-present",
            format!("expected launcher.results for {query:?}"),
        )?;
        assert_true(
            count_by_key(elements, "launcher.empty") == 0,
            "render-results-no-empty",
            format!("unexpected launcher.empty for {query:?}"),
        )?;
    }

    if query == "1" && ctx.apps_preset != AppsPreset::Empty {
        assert_true(
            has_text(elements, "Applications") && has_text(elements, "1Password"),
            "render-1password",
            "query '1' should render Applications with 1Password",
        )?;
        assert_true(
            !has_text(elements, "Calculator") && count_by_key(elements, CALC_ROW_KEY) == 0,
            "render-1-no-calc",
            "query '1' must not render Calculator",
        )?;
    }

    if let Some(expected) =
        expected_calc_display(query, ctx.now_unix, ctx.utc_offset_secs, ctx.fx_loaded)
    {
        assert_true(
            has_text(elements, "Calculator"),
            "render-calc-section",
            format!("expected Calculator section for {query:?}"),
        )?;
        assert_true(
            count_by_key(elements, CALC_ROW_KEY) == 1,
            "render-calc-row",
            format!("expected {CALC_ROW_KEY} for {query:?}"),
        )?;
        assert_true(
            subtree_has_text(elements, CALC_ROW_KEY, &expected),
            "render-calc-display",
            format!("expected {expected:?} inside {CALC_ROW_KEY} for {query:?}"),
        )?;
    } else if query == "100 usd to eur" && !ctx.fx_loaded {
        assert_true(
            !has_text(elements, "Calculator") && count_by_key(elements, CALC_ROW_KEY) == 0,
            "render-fx-unloaded-no-calc",
            "100 usd to eur without FX rates must not render Calculator",
        )?;
    }

    let has_commands = results
        .iter()
        .any(|row| matches!(row, LauncherRow::Command(_)));
    if has_commands {
        assert_true(
            has_text(elements, "Commands"),
            "render-commands-section",
            format!("expected Commands section for {query:?}"),
        )?;
    }
    for (idx, row) in results.iter().enumerate() {
        let LauncherRow::Command(cmd) = row else {
            continue;
        };
        let row_key = result_row_key(idx);
        if confirming == Some(*cmd) {
            assert_subtree_text_not_cut(
                elements,
                &row_key,
                cmd.confirm_prompt(),
                "render-cmd-confirm-prompt",
            )?;
            assert_subtree_text_not_cut(elements, &row_key, "Confirm", "render-cmd-confirm-badge")?;
        } else {
            assert_subtree_text_not_cut(elements, &row_key, cmd.title(), "render-cmd-title")?;
            assert_subtree_text_not_cut(elements, &row_key, cmd.subtitle(), "render-cmd-subtitle")?;
        }
    }
    Ok(())
}

pub(super) fn check_rendered_frame(phase: &LauncherPhase, ctx: RenderCtx) -> Result<(), Failure> {
    with_rendered_elements(phase, |elements| {
        check_rect_sanity(elements)?;
        match phase {
            LauncherPhase::Hidden => {
                assert_true(
                    count_by_key(elements, "launcher.hidden") == 1,
                    "render-hidden-key",
                    "expected exactly one launcher.hidden",
                )?;
                for forbidden in [
                    "launcher.surface",
                    "launcher.search",
                    "launcher.search.hairline",
                    "launcher.results",
                    "launcher.empty",
                ] {
                    assert_true(
                        count_by_key(elements, forbidden) == 0,
                        "render-hidden-forbidden",
                        format!("hidden phase rendered {forbidden}"),
                    )?;
                }
                assert_true(
                    !has_text(elements, "Navigate"),
                    "render-hidden-no-footer",
                    "hidden phase rendered action footer",
                )?;
            }
            LauncherPhase::Open {
                query,
                selection,
                results,
                confirming,
                ..
            } => {
                assert_true(
                    count_by_key(elements, "launcher.hidden") == 0,
                    "render-open-no-hidden",
                    "open phase rendered launcher.hidden",
                )?;
                let surface = find_by_key(elements, "launcher.surface")
                    .ok_or_else(|| Failure::assert("render-surface-missing", "open phase"))?;
                let [_, _, sw, sh] = surface.rect;
                assert_near("render-surface-w", sw, LAUNCHER_WIDTH, SIZE_EPS)?;
                assert_true(
                    sh <= MAX_CARD_HEIGHT + SIZE_EPS,
                    "render-surface-max-h",
                    format!("surface height {sh} exceeds {MAX_CARD_HEIGHT}"),
                )?;

                check_search_bar_geometry(elements, query)?;

                if query.trim().is_empty() {
                    assert_near("render-blank-surface-h", sh, SEARCH_BAR_HEIGHT, SIZE_EPS)?;
                    if query.is_empty() {
                        assert_true(
                            count_by_key(elements, "launcher.query.placeholder") == 1,
                            "render-empty-placeholder",
                            "expected launcher.query.placeholder",
                        )?;
                    } else {
                        assert_true(
                            count_by_key(elements, "launcher.query.placeholder") == 0,
                            "render-whitespace-no-placeholder",
                            "whitespace query rendered placeholder",
                        )?;
                    }
                    for forbidden in [
                        "launcher.search.hairline",
                        "launcher.results",
                        "launcher.empty",
                    ] {
                        assert_true(
                            count_by_key(elements, forbidden) == 0,
                            "render-empty-query-forbidden",
                            format!("blank query rendered {forbidden}"),
                        )?;
                    }
                    for label in FOOTER_LABELS {
                        assert_true(
                            !has_text(elements, label),
                            "render-empty-query-no-footer",
                            format!("blank query rendered footer label {label:?}"),
                        )?;
                    }
                } else {
                    assert_true(
                        count_by_key(elements, "launcher.query.placeholder") == 0,
                        "render-nonempty-no-placeholder",
                        "non-empty query rendered placeholder",
                    )?;
                    assert_true(
                        count_by_key(elements, "launcher.search.hairline") == 1,
                        "render-nonempty-hairline",
                        "expected exactly one launcher.search.hairline",
                    )?;
                    if results.is_empty() {
                        assert_true(
                            has_text(elements, "Esc") && has_text(elements, "Close"),
                            "render-empty-results-footer-esc",
                            format!("empty results footer missing Esc/Close for {query:?}"),
                        )?;
                        for absent in ["Navigate", "Open", "Reveal", "Copy"] {
                            assert_true(
                                !has_text(elements, absent),
                                "render-empty-results-footer-absent",
                                format!("empty results footer rendered {absent:?} for {query:?}"),
                            )?;
                        }
                    } else {
                        for label in FOOTER_LABELS {
                            assert_true(
                                has_text(elements, label),
                                "render-nonempty-footer",
                                format!("missing footer label {label:?}"),
                            )?;
                        }
                    }
                    match selection {
                        QuerySelection::All => {
                            assert_true(
                                count_by_key(elements, "launcher.query.selected") == 1
                                    && count_by_key(elements, "launcher.query.caret") == 0,
                                "render-selection-all",
                                format!("expected selected pill without caret for {query:?}"),
                            )?;
                        }
                        QuerySelection::Caret(_) => {
                            assert_true(
                                count_by_key(elements, "launcher.query.caret") == 1
                                    && count_by_key(elements, "launcher.query.selected") == 0,
                                "render-selection-caret",
                                format!("expected caret without selected pill for {query:?}"),
                            )?;
                        }
                    }
                    check_open_semantics(elements, query, results, *confirming, ctx)?;
                }
            }
        }
        Ok(())
    })
}

pub(super) fn check_render_matrix_once() -> Result<(), Failure> {
    if MATRIX_CHECKED.load(Ordering::Relaxed) {
        return Ok(());
    }
    let ctx = RenderCtx {
        now_unix: BASE_NOW_UNIX,
        utc_offset_secs: 0,
        fx_loaded: true,
        apps_preset: AppsPreset::Many,
    };
    let fx = FxRates::parse_frankfurter_json(SAMPLE_FX_JSON, BASE_NOW_UNIX)
        .map_err(|e| Failure::assert("matrix-fx", e))?;
    let mut machine = LauncherMachine::new(apps_for_preset(AppsPreset::Many), FrecencyStore::new());
    drop(machine.step(LauncherEvent::SetFxRates(fx), BASE_NOW_UNIX));
    drop(machine.step(LauncherEvent::SetUtcOffset(0), BASE_NOW_UNIX));
    check_rendered_frame(machine.phase(), ctx)?;

    drop(machine.step(LauncherEvent::Open, BASE_NOW_UNIX));
    check_rendered_frame(machine.phase(), ctx)?;

    let math_and_conv = [
        ("0.1 + 0.2", "0.3"),
        ("15% of 240", "36"),
        ("2^10", "1024"),
        ("sqrt(144)", "12"),
        ("0xFF + 1", "256"),
        ("100 km to mi", "62.1371"),
        ("0 c to f", "32"),
        ("100 c to f", "212"),
        ("1024 mib to gib", "1"),
        ("16 px to rem", "1"),
        ("255 to hex", "0xFF"),
        ("#ff5500 to rgb", "rgb(255, 85, 0)"),
        ("1700000000 to date", "2023-11-14 22:13:20 UTC"),
        ("now in tokyo", "07:13 JST"),
        ("100 usd to eur", "90.91"),
    ];
    for (query, want_copy) in math_and_conv {
        drop(machine.step(LauncherEvent::Open, BASE_NOW_UNIX));
        drop(machine.step(LauncherEvent::SetQuery(query.to_owned()), BASE_NOW_UNIX));
        check_rendered_frame(machine.phase(), ctx)?;
        let effects = machine.step(LauncherEvent::CopySelected, BASE_NOW_UNIX);
        let want = vec![
            LauncherEffect::Hide,
            LauncherEffect::CopyClipboard(want_copy.to_owned()),
        ];
        if effects != want {
            return Err(Failure::mismatch(
                "matrix-copy-value",
                format!("{want:?}"),
                format!("{effects:?}"),
            ));
        }
    }

    drop(machine.step(LauncherEvent::Open, BASE_NOW_UNIX));
    for ev in [
        LauncherEvent::SetQuery("1".to_owned()),
        LauncherEvent::SetQuery(String::new()),
        LauncherEvent::SetQuery("   \t ".to_owned()),
        LauncherEvent::SetQuery(
            "café résumé 日本語 — super long launcher query to verify zero bounce".to_owned(),
        ),
        LauncherEvent::SelectAll,
        LauncherEvent::MoveCaretLeft,
        LauncherEvent::InsertText("€".to_owned()),
        LauncherEvent::Backspace,
        LauncherEvent::SetQuery("zzzznonexistent".to_owned()),
    ] {
        drop(machine.step(ev, BASE_NOW_UNIX));
        check_rendered_frame(machine.phase(), ctx)?;
    }

    for cmd in BuiltInCommand::ALL {
        drop(machine.step(LauncherEvent::Open, BASE_NOW_UNIX));
        drop(machine.step(
            LauncherEvent::SetQuery(cmd.title().to_owned()),
            BASE_NOW_UNIX,
        ));
        check_rendered_frame(machine.phase(), ctx)?;
        if cmd.needs_confirm() {
            let first = machine.step(LauncherEvent::Submit, BASE_NOW_UNIX);
            assert_true(
                first.is_empty(),
                "matrix-confirm-first-no-effects",
                format!("{cmd:?} emitted {first:?} on first Enter"),
            )?;
            check_rendered_frame(machine.phase(), ctx)?;
            let second = machine.step(LauncherEvent::Submit, BASE_NOW_UNIX);
            assert_true(
                second.contains(&LauncherEffect::RunCommand(cmd)),
                "matrix-confirm-second-runs",
                format!("{cmd:?} did not run on second Enter: {second:?}"),
            )?;
        }
    }

    MATRIX_CHECKED.store(true, Ordering::Relaxed);
    Ok(())
}
