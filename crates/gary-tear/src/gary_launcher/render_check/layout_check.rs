//! Deep CPU layout, geometry, text-truncation, caret, swatch, and semantic checks.

use std::cell::RefCell;
use std::collections::BTreeMap;

use gary_launcher::{
    BuiltInCommand, CALC_ROW_KEY, LAUNCHER_WIDTH, LauncherPhase, LauncherRow, QuerySelection,
    SEARCH_BAR_HEIGHT, render_launcher, result_row_key,
};
use gary_ui::ThemeTokens;
use rune::render::cpu_boot::attach_text;
use rune::{El, ElementInfo, Env, Pixels, Runtime, col, row};
use tear_host::Failure;

use super::super::actions::AppsPreset;
use super::{
    ICON_SLOT_SIZE, MAX_CARD_HEIGHT, ROW_HEIGHT, RenderCtx, SCALE, SIZE_EPS, VIEWPORT_HEIGHT,
    assert_near, assert_subtree_text_not_cut, assert_true, count_by_key, dark_tokens,
    expected_calc_display, expected_footer_hints, find_by_key, find_subtree_text, has_text,
    icons_for_results, is_descendant_of, subtree_indices,
};

const FOOTER_CANDIDATES: [&str; 9] = [
    "Navigate", "Open", "Confirm", "Reveal", "Paste", "Pin", "Full", "Copy", "Close",
];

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

pub(super) fn with_rendered_elements<R>(
    phase: &LauncherPhase,
    tokens: &ThemeTokens,
    icons: &BTreeMap<String, Pixels>,
    f: impl FnOnce(&[ElementInfo]) -> Result<R, Failure>,
) -> Result<R, Failure> {
    ENGINE.with(|cell| {
        let mut slot = cell.borrow_mut();
        let rt = slot.get_or_insert_with(|| {
            let mut rt = Runtime::new(
                RenderState {
                    phase: LauncherPhase::Hidden,
                    tokens: *tokens,
                    icons: BTreeMap::new(),
                },
                render_view,
                (LAUNCHER_WIDTH, VIEWPORT_HEIGHT),
                Env::new(true, SCALE),
            );
            rt.transparent = true;
            attach_text(&mut rt.text.atlas);
            rt
        });
        rt.set_viewport((LAUNCHER_WIDTH, VIEWPORT_HEIGHT), SCALE);
        rt.state.tokens = *tokens;
        rt.state.icons = icons.clone();
        rt.state.phase = phase.clone();
        rt.settle_all();
        let _ = rt.step_headless(0.0);
        let _ = rt.step_headless(0.0);
        let out = f(&rt.elements());
        rt.state.phase = LauncherPhase::Hidden;
        rt.state.icons.clear();
        out
    })
}

fn check_rect_sanity(elements: &[ElementInfo]) -> Result<(), Failure> {
    crate::ui_check::check_rect_sanity(elements, "render-rect", "launcher")
}

fn check_containment(elements: &[ElementInfo], surface: &ElementInfo) -> Result<(), Failure> {
    let Some(surface_idx) = elements
        .iter()
        .position(|e| e.key.as_deref() == Some("launcher.surface") && !e.exiting)
    else {
        return Ok(());
    };
    let scroll_idx = elements
        .iter()
        .position(|e| e.key.as_deref() == Some("launcher.results.scroll") && !e.exiting);
    let [sx, sy, sw, sh] = surface.rect;
    for (idx, el) in elements.iter().enumerate() {
        if el.exiting || idx == surface_idx || !is_descendant_of(elements, idx, surface_idx) {
            continue;
        }
        let [x, y, w, h] = el.rect;
        if w <= 0.0 && h <= 0.0 {
            continue;
        }
        let in_scroll = scroll_idx.is_some_and(|si| is_descendant_of(elements, idx, si));
        let rel_x = x - sx;
        let rel_y = y - sy;
        assert_true(
            rel_x >= -SIZE_EPS && rel_x + w <= sw + SIZE_EPS,
            "render-child-contained-x",
            format!(
                "child {:?} ({}) x=[{rel_x:.1}..{:.1}] escapes surface width {sw:.1}",
                el.key,
                el.path,
                rel_x + w
            ),
        )?;
        if !in_scroll {
            assert_true(
                rel_y >= -SIZE_EPS && rel_y + h <= sh + SIZE_EPS,
                "render-child-contained-y",
                format!(
                    "child {:?} ({}) y=[{rel_y:.1}..{:.1}] escapes surface height {sh:.1}",
                    el.key,
                    el.path,
                    rel_y + h
                ),
            )?;
        }
    }
    Ok(())
}

fn check_direct_siblings_non_overlap(
    elements: &[ElementInfo],
    parent_idx: usize,
    check: &str,
) -> Result<(), Failure> {
    crate::ui_check::check_row_siblings_non_overlap(
        elements,
        parent_idx,
        SIZE_EPS,
        f32::NEG_INFINITY,
        check,
        "launcher",
    )
}

fn check_search_bar_geometry(
    elements: &[ElementInfo],
    surface: &ElementInfo,
    query: &str,
    selection: QuerySelection,
) -> Result<(), Failure> {
    let search_idx = elements
        .iter()
        .position(|e| e.key.as_deref() == Some("launcher.search") && !e.exiting)
        .ok_or_else(|| Failure::assert("render-search-missing", query))?;
    let search = &elements[search_idx];
    let [sx, sy, _, _] = surface.rect;
    let [x, y, w, h] = search.rect;
    assert_near("render-search-x", x - sx, 0.0, SIZE_EPS)?;
    assert_near("render-search-y", y - sy, 0.0, SIZE_EPS)?;
    assert_near("render-search-w", w, LAUNCHER_WIDTH, SIZE_EPS)?;
    assert_near("render-search-h", h, SEARCH_BAR_HEIGHT, SIZE_EPS)?;
    check_direct_siblings_non_overlap(elements, search_idx, "render-search-sibling-overlap")?;
    let icon = find_by_key(elements, "launcher.search.icon")
        .ok_or_else(|| Failure::assert("render-search-icon-missing", query))?;
    assert_true(
        icon.rect[2] >= 19.0 && icon.rect[3] >= 19.0,
        "render-search-icon-size",
        format!(
            "search icon {}x{} is smaller than 19pt",
            icon.rect[2], icon.rect[3]
        ),
    )?;

    if query.is_empty() {
        let placeholder = find_by_key(elements, "launcher.query.placeholder")
            .ok_or_else(|| Failure::assert("render-empty-placeholder", "missing placeholder"))?;
        assert_true(
            !placeholder.text_cut,
            "render-placeholder-not-cut",
            "placeholder text was truncated",
        )?;
        let caret = find_by_key(elements, "launcher.query.caret").ok_or_else(|| {
            Failure::assert(
                "render-empty-caret-missing",
                "empty open state must render launcher.query.caret",
            )
        })?;
        let [cx, cy, cw, ch] = caret.rect;
        assert_true(
            cw >= 1.0 && ch >= 14.0,
            "render-empty-caret-size",
            format!("empty caret size {cw}x{ch} is too small"),
        )?;
        let search_mid_y = y + h * 0.5;
        let caret_mid_y = cy + ch * 0.5;
        assert_near("render-empty-caret-mid-y", caret_mid_y, search_mid_y, 2.0)?;
        assert_true(
            (cx - placeholder.rect[0]).abs() <= 4.0,
            "render-empty-caret-x",
            format!(
                "empty caret x={cx:.1} not aligned with placeholder x={:.1}",
                placeholder.rect[0]
            ),
        )?;
        return Ok(());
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
            let caret = find_by_key(elements, "launcher.query.caret").ok_or_else(|| {
                Failure::assert(
                    "render-selection-caret",
                    format!("expected caret for {query:?}"),
                )
            })?;
            assert_true(
                count_by_key(elements, "launcher.query.selected") == 0,
                "render-selection-caret-no-pill",
                format!("unexpected selected pill with caret for {query:?}"),
            )?;
            let [cx, cy, cw, ch] = caret.rect;
            assert_true(
                cw >= 1.0 && ch >= 14.0,
                "render-caret-size",
                format!("caret size {cw}x{ch} too small for {query:?}"),
            )?;
            assert_true(
                cx >= x - SIZE_EPS && cx + cw <= x + w + SIZE_EPS,
                "render-caret-inside-search",
                format!(
                    "caret x=[{cx:.1}..{:.1}] escapes search [{x:.1}..{:.1}] for len={}",
                    cx + cw,
                    x + w,
                    query.len()
                ),
            )?;
            assert_near("render-caret-mid-y", cy + ch * 0.5, y + h * 0.5, 2.0)?;
        }
    }

    if let Some(qt_idx) = elements
        .iter()
        .position(|e| e.key.as_deref() == Some("launcher.query.text") && !e.exiting)
    {
        let qt = &elements[qt_idx];
        assert_true(
            qt.rect[0] >= x - SIZE_EPS && qt.rect[0] + qt.rect[2] <= x + w + SIZE_EPS,
            "render-query-inside-search",
            format!("query text {:?} escapes search bar", qt.rect),
        )?;
        check_direct_siblings_non_overlap(elements, qt_idx, "render-query-sibling-overlap")?;
        if query.chars().count() <= 48 && matches!(selection, QuerySelection::Caret(_)) {
            for idx in subtree_indices(elements, "launcher.query.text") {
                if let Some(el) = elements.get(idx)
                    && el.text.is_some()
                {
                    assert_true(
                        !el.text_cut,
                        "render-short-query-not-cut",
                        format!("short query segment {:?} truncated for {query:?}", el.text),
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn check_row_geometry(
    elements: &[ElementInfo],
    row_key: &str,
    row_idx: usize,
    selected: usize,
) -> Result<(), Failure> {
    let row_pos = elements
        .iter()
        .position(|e| e.key.as_deref() == Some(row_key) && !e.exiting)
        .ok_or_else(|| Failure::assert("render-row-missing", format!("missing {row_key}")))?;
    let row_el = &elements[row_pos];
    assert_near("render-row-h", row_el.rect[3], ROW_HEIGHT, SIZE_EPS)?;
    check_direct_siblings_non_overlap(elements, row_pos, "render-row-sibling-overlap")?;

    let first_child = elements
        .iter()
        .find(|e| !e.exiting && e.parent == Some(row_pos));
    if let Some(slot) = first_child {
        assert_near("render-icon-slot-w", slot.rect[2], ICON_SLOT_SIZE, SIZE_EPS)?;
        assert_near("render-icon-slot-h", slot.rect[3], ICON_SLOT_SIZE, SIZE_EPS)?;
    }

    let is_selected = row_idx == selected;
    let has_sel_fill = row_el.effective_fill.is_some_and(|c| c.a > 0.01);
    assert_true(
        has_sel_fill == is_selected,
        "render-selected-exclusivity",
        format!(
            "row {row_key} selected={is_selected} but effective_fill={:?}",
            row_el.effective_fill
        ),
    )?;
    Ok(())
}

fn check_footer(
    elements: &[ElementInfo],
    results: &[LauncherRow],
    selected: usize,
    confirming: Option<BuiltInCommand>,
    query: &str,
) -> Result<(), Failure> {
    let want = expected_footer_hints(results, selected, confirming);
    for (keycap, label) in &want {
        let key_el = elements
            .iter()
            .find(|e| !e.exiting && e.text.as_deref() == Some(*keycap))
            .ok_or_else(|| {
                Failure::assert(
                    "render-footer-key-missing",
                    format!("missing keycap {keycap:?} for {query:?}"),
                )
            })?;
        assert_true(
            !key_el.text_cut,
            "render-footer-key-not-cut",
            format!("keycap {keycap:?} truncated for {query:?}"),
        )?;
        let label_el = elements
            .iter()
            .find(|e| !e.exiting && e.text.as_deref() == Some(*label))
            .ok_or_else(|| {
                Failure::assert(
                    "render-footer-label-missing",
                    format!("missing footer label {label:?} for {query:?}"),
                )
            })?;
        assert_true(
            !label_el.text_cut,
            "render-footer-label-not-cut",
            format!("footer label {label:?} truncated for {query:?}"),
        )?;
        if let Some(hint_row_idx) = label_el.parent {
            check_direct_siblings_non_overlap(
                elements,
                hint_row_idx,
                "render-footer-hint-overlap",
            )?;
            if let Some(footer_row_idx) = elements.get(hint_row_idx).and_then(|e| e.parent) {
                check_direct_siblings_non_overlap(
                    elements,
                    footer_row_idx,
                    "render-footer-row-overlap",
                )?;
            }
        }
    }
    let want_labels: Vec<&str> = want.iter().map(|(_, l)| *l).collect();
    for candidate in FOOTER_CANDIDATES {
        if !want_labels.contains(&candidate) {
            assert_true(
                !has_text(elements, candidate),
                "render-footer-unexpected-label",
                format!(
                    "unexpected footer label {candidate:?} for {query:?} (expected {want_labels:?})"
                ),
            )?;
        }
    }
    Ok(())
}

fn check_open_semantics(
    elements: &[ElementInfo],
    query: &str,
    results: &[LauncherRow],
    selected: usize,
    confirming: Option<BuiltInCommand>,
    ctx: RenderCtx,
) -> Result<(), Failure> {
    if results.is_empty() {
        assert_true(
            count_by_key(elements, "launcher.empty") == 1,
            "render-empty-present",
            format!("expected launcher.empty for {query:?}"),
        )?;
        let empty_el = find_subtree_text(elements, "launcher.empty", "No matching results")
            .ok_or_else(|| {
                Failure::assert(
                    "render-empty-text",
                    format!("missing empty text for {query:?}"),
                )
            })?;
        assert_true(
            !empty_el.text_cut,
            "render-empty-text-not-cut",
            "empty state message truncated",
        )?;
        assert_true(
            count_by_key(elements, "launcher.results") == 0,
            "render-empty-no-results",
            format!("unexpected launcher.results for {query:?}"),
        )?;
        return Ok(());
    }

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

    let has_meeting = results.iter().any(|r| matches!(r, LauncherRow::Meeting(_)));
    let has_calc = results.iter().any(|r| matches!(r, LauncherRow::Math(_)));
    let has_apps = results.iter().any(|r| matches!(r, LauncherRow::App(_)));
    let has_cmds = results.iter().any(|r| matches!(r, LauncherRow::Command(_)));
    let app_header = if query.trim().is_empty() {
        "Favorites & Recent"
    } else {
        "Applications"
    };
    for (present, header) in [
        (has_meeting, "Next Meeting"),
        (has_calc, "Calculator"),
        (has_apps, app_header),
        (has_cmds, "Commands"),
    ] {
        if present {
            assert_subtree_text_not_cut(
                elements,
                "launcher.results",
                header,
                "render-section-header-not-cut",
            )?;
        }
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

    let trimmed = query.trim();
    if let Some(expected) =
        expected_calc_display(trimmed, ctx.now_unix, ctx.utc_offset_secs, ctx.fx_loaded)
    {
        assert_true(
            count_by_key(elements, CALC_ROW_KEY) == 1,
            "render-calc-row",
            format!("expected {CALC_ROW_KEY} for {query:?}"),
        )?;
        assert_subtree_text_not_cut(elements, CALC_ROW_KEY, &expected, "render-calc-display")?;
        if trimmed.chars().count() <= 32 {
            assert_subtree_text_not_cut(elements, CALC_ROW_KEY, trimmed, "render-calc-meta")?;
        }
    } else if trimmed == "100 usd to eur" && !ctx.fx_loaded {
        assert_true(
            !has_text(elements, "Calculator") && count_by_key(elements, CALC_ROW_KEY) == 0,
            "render-fx-unloaded-no-calc",
            "100 usd to eur without FX rates must not render Calculator",
        )?;
    }

    if matches!(trimmed, "#ff5500 to rgb" | "#ff6b35 to rgb") {
        let swatch = find_by_key(elements, "launcher.calc.swatch").ok_or_else(|| {
            Failure::assert(
                "render-color-swatch-missing",
                format!("color query {trimmed:?} must render launcher.calc.swatch"),
            )
        })?;
        assert_near(
            "render-color-swatch-w",
            swatch.rect[2],
            ICON_SLOT_SIZE,
            SIZE_EPS,
        )?;
        assert_near(
            "render-color-swatch-h",
            swatch.rect[3],
            ICON_SLOT_SIZE,
            SIZE_EPS,
        )?;
    }

    for (idx, row) in results.iter().enumerate() {
        let row_key = match row {
            LauncherRow::Math(_) => CALC_ROW_KEY.to_owned(),
            LauncherRow::Meeting(_) | LauncherRow::App(_) | LauncherRow::Command(_) => {
                result_row_key(idx)
            }
        };
        check_row_geometry(elements, &row_key, idx, selected)?;
        match row {
            LauncherRow::Math(math_res) => {
                assert_subtree_text_not_cut(
                    elements,
                    &row_key,
                    &math_res.display,
                    "render-math-display-not-cut",
                )?;
            }
            LauncherRow::Meeting(ev) => {
                assert_subtree_text_not_cut(
                    elements,
                    &row_key,
                    &ev.title,
                    "render-meeting-title-not-cut",
                )?;
            }
            LauncherRow::App(app) => {
                assert_subtree_text_not_cut(
                    elements,
                    &row_key,
                    &app.name,
                    "render-app-name-not-cut",
                )?;
                assert_subtree_text_not_cut(
                    elements,
                    &row_key,
                    "Application",
                    "render-app-meta-not-cut",
                )?;
            }
            LauncherRow::Command(cmd) => {
                if confirming == Some(*cmd) {
                    assert_subtree_text_not_cut(
                        elements,
                        &row_key,
                        cmd.confirm_prompt(),
                        "render-cmd-confirm-prompt",
                    )?;
                    assert_subtree_text_not_cut(
                        elements,
                        &row_key,
                        "Confirm",
                        "render-cmd-confirm-badge",
                    )?;
                } else {
                    assert_subtree_text_not_cut(
                        elements,
                        &row_key,
                        cmd.title(),
                        "render-cmd-title",
                    )?;
                    assert_subtree_text_not_cut(
                        elements,
                        &row_key,
                        cmd.subtitle(),
                        "render-cmd-subtitle",
                    )?;
                }
            }
        }
    }
    Ok(())
}

pub(super) fn check_rendered_frame(phase: &LauncherPhase, ctx: RenderCtx) -> Result<(), Failure> {
    let tokens = dark_tokens();
    let icons = match phase {
        LauncherPhase::Hidden => BTreeMap::new(),
        LauncherPhase::Open { results, .. } => icons_for_results(results).0,
    };
    check_rendered_frame_with(phase, ctx, &tokens, &icons)
}

pub(super) fn check_rendered_frame_with(
    phase: &LauncherPhase,
    ctx: RenderCtx,
    tokens: &ThemeTokens,
    icons: &BTreeMap<String, Pixels>,
) -> Result<(), Failure> {
    with_rendered_elements(phase, tokens, icons, |elements| {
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
            }
            LauncherPhase::Open {
                query,
                selection,
                results,
                selected,
                confirming,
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

                let mut step_errs = Vec::new();
                let mut rec = |res: Result<(), Failure>| {
                    if let Err(err) = res {
                        step_errs.push(err.to_string());
                    }
                };
                rec(check_containment(elements, surface));
                rec(check_search_bar_geometry(
                    elements, surface, query, *selection,
                ));

                if query.trim().is_empty() && results.is_empty() {
                    rec(assert_near(
                        "render-blank-surface-h",
                        sh,
                        SEARCH_BAR_HEIGHT,
                        SIZE_EPS,
                    ));
                    if !query.is_empty() {
                        rec(assert_true(
                            count_by_key(elements, "launcher.query.placeholder") == 0,
                            "render-whitespace-no-placeholder",
                            "whitespace query rendered placeholder",
                        ));
                    }
                    for forbidden in [
                        "launcher.search.hairline",
                        "launcher.results",
                        "launcher.empty",
                    ] {
                        rec(assert_true(
                            count_by_key(elements, forbidden) == 0,
                            "render-empty-query-forbidden",
                            format!("blank query rendered {forbidden}"),
                        ));
                    }
                    for label in FOOTER_CANDIDATES {
                        rec(assert_true(
                            !has_text(elements, label),
                            "render-empty-query-no-footer",
                            format!("blank query rendered footer label {label:?}"),
                        ));
                    }
                } else {
                    if !query.is_empty() {
                        rec(assert_true(
                            count_by_key(elements, "launcher.query.placeholder") == 0,
                            "render-nonempty-no-placeholder",
                            "non-empty query rendered placeholder",
                        ));
                    }
                    rec(assert_true(
                        count_by_key(elements, "launcher.search.hairline") == 1,
                        "render-nonempty-hairline",
                        "expected exactly one launcher.search.hairline",
                    ));
                    rec(check_footer(
                        elements,
                        results,
                        *selected,
                        *confirming,
                        query,
                    ));
                    rec(check_open_semantics(
                        elements,
                        query,
                        results,
                        *selected,
                        *confirming,
                        ctx,
                    ));
                }
                if !step_errs.is_empty() {
                    return Err(Failure::assert("frame-checks", step_errs.join(" | ")));
                }
            }
        }
        Ok(())
    })
}
