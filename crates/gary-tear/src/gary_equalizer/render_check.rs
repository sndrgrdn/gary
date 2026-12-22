//! Headless Rune layout and offscreen Metal GPU checks for `gary-equalizer`.

use gary_equalizer::curve::{CURVE_HEIGHT, CURVE_WIDTH};
use gary_equalizer::{
    EQ_OVERLAY_WIDTH, EqMode, EqualizerEvent, EqualizerMachine, EqualizerStore, OutputState,
    render_equalizer_padded,
};
use gary_ui::ThemeTokens;
use rune::render::cpu_boot::attach_text;
use rune::{El, Env, FlexDirection, Runtime};
use tear_host::Failure;

use crate::ui_check::{
    SCALE, assert_near, assert_true, check_rect_sanity, check_row_siblings_non_overlap,
    dark_tokens, find_by_key, light_tokens, render_to_rgba,
};

const VIEW_W: f32 = EQ_OVERLAY_WIDTH;
const VIEW_H: f32 = 820.0;
const MAX_CARD_HEIGHT: f32 = 760.0;

struct EqRenderState {
    machine: EqualizerMachine,
    tokens: ThemeTokens,
}

fn eq_view(state: &EqRenderState, _cx: &mut rune::Cx<EqRenderState>) -> El {
    rune::col()
        .w_full()
        .items_start()
        .child(render_equalizer_padded(
            &state.machine,
            &state.tokens,
            None,
            None,
        ))
}

fn check_state(
    label: &str,
    machine: &EqualizerMachine,
    tokens: &ThemeTokens,
    expect_curve: bool,
) -> Result<(), Failure> {
    let state = EqRenderState {
        machine: machine.clone(),
        tokens: *tokens,
    };
    let mut rt = Runtime::new(state, eq_view, (VIEW_W, VIEW_H), Env::new(true, SCALE));
    rt.transparent = true;
    attach_text(&mut rt.text.atlas);
    rt.settle_all();
    let _ = rt.frame(0.0);

    let els = rt.elements();
    if expect_curve {
        check_rect_sanity(&els, "eq-rect", label)?;
        for (idx, el) in els.iter().enumerate() {
            if !el.exiting
                && el.key.as_deref() != Some("eq-curve")
                && el
                    .layout
                    .as_ref()
                    .is_some_and(|l| matches!(l.direction, FlexDirection::Row))
            {
                check_row_siblings_non_overlap(&els, idx, 0.75, 2.0, "eq-row-overlap", label)?;
            }
        }

        let curve = find_by_key(&els, "eq-curve").ok_or_else(|| {
            Failure::assert("eq-missing-curve", format!("{label}: missing eq-curve"))
        })?;
        assert_near(&format!("{label}.curve.w"), curve.rect[2], CURVE_WIDTH, 1.5)?;
        assert_near(
            &format!("{label}.curve.h"),
            curve.rect[3],
            CURVE_HEIGHT,
            1.5,
        )?;
        let max_bottom = els
            .iter()
            .filter(|e| !e.exiting && e.parent == Some(0) && e.rect[2] > 0.0 && e.rect[3] > 0.0)
            .map(|e| e.rect[1] + e.rect[3])
            .fold(0.0_f32, f32::max);
        assert_true(
            max_bottom <= MAX_CARD_HEIGHT,
            "eq-vertical-clip",
            format!("{label}: bottom {max_bottom:.1}pt exceeds MAX_CARD_HEIGHT {MAX_CARD_HEIGHT}"),
        )?;

        for el in &els {
            if el.exiting || el.rect[2] <= 0.0 || el.rect[3] <= 0.0 {
                continue;
            }
            if el.text_cut {
                return Err(Failure::assert(
                    "eq-text-cut",
                    format!("{label}: text_cut on {:?} (rect={:?})", el.label, el.rect),
                ));
            }
            if let Some(key) = el.key.as_deref()
                && key.starts_with("eq-node-")
            {
                let in_x = el.rect[0] >= curve.rect[0] - 1.0
                    && el.rect[0] + el.rect[2] <= curve.rect[0] + curve.rect[2] + 1.0;
                let in_y = el.rect[1] >= curve.rect[1] - 1.0
                    && el.rect[1] + el.rect[3] <= curve.rect[1] + curve.rect[3] + 1.0;
                assert_true(
                    in_x && in_y,
                    "eq-node-bounds",
                    format!(
                        "{label}: {key} {:?} outside curve {:?}",
                        el.rect, curve.rect
                    ),
                )?;
            }
        }

        let pw = (VIEW_W * SCALE) as u32;
        let ph = (VIEW_H * SCALE) as u32;
        let rgba = render_to_rgba(&mut rt, pw, ph)?;
        let non_transparent = rgba.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count();
        assert_true(
            non_transparent > 1_000,
            "eq-gpu-blank",
            format!("{label}: GPU render has only {non_transparent} visible pixels"),
        )?;
    } else {
        assert_true(
            find_by_key(&els, "eq-curve").is_none(),
            "eq-hidden-curve",
            format!("{label}: hidden state must not mount eq-curve"),
        )?;
    }
    Ok(())
}

pub(super) fn verify_all_visual_states() -> Result<(), Failure> {
    let dark = dark_tokens();
    let light = light_tokens()?;

    for (theme_name, tokens) in [("dark", &dark), ("light", &light)] {
        let mut m = EqualizerMachine::new(EqualizerStore::default());
        check_state(&format!("{theme_name}.hidden"), &m, tokens, false)?;

        let _ = m.step(EqualizerEvent::Open);
        let _ = m.step(EqualizerEvent::SetOutput(OutputState::Connected {
            id: "hd6xx".to_owned(),
            name: "Sennheiser HD 6XX".to_owned(),
            transport: "usb".to_owned(),
        }));
        let _ = m.step(EqualizerEvent::SelectPreset("hd6xx-harman".to_owned()));
        let _ = m.step(EqualizerEvent::SetExtraBass(3.5));
        check_state(&format!("{theme_name}.presets"), &m, tokens, true)?;

        let _ = m.step(EqualizerEvent::SetOutput(OutputState::Connected {
            id: "mbp".to_owned(),
            name: "MacBook Pro Speakers".to_owned(),
            transport: "builtin".to_owned(),
        }));
        let _ = m.step(EqualizerEvent::SelectPreset("macbook-balanced".to_owned()));
        check_state(&format!("{theme_name}.presets.macbook"), &m, tokens, true)?;

        let _ = m.step(EqualizerEvent::TogglePresetFilter);
        check_state(&format!("{theme_name}.presets.all"), &m, tokens, true)?;

        let _ = m.step(EqualizerEvent::SetOutput(OutputState::Connected {
            id: "hd6xx".to_owned(),
            name: "Sennheiser HD 6XX".to_owned(),
            transport: "usb".to_owned(),
        }));
        let _ = m.step(EqualizerEvent::SelectPreset("hd6xx-harman".to_owned()));
        let _ = m.step(EqualizerEvent::SetTab(EqMode::Graphic));
        let _ = m.step(EqualizerEvent::SetGraphicBand {
            index: 0,
            gain_db: 4.0,
        });
        let _ = m.step(EqualizerEvent::SetGraphicBand {
            index: 6,
            gain_db: -2.5,
        });
        check_state(&format!("{theme_name}.graphic"), &m, tokens, true)?;

        let _ = m.step(EqualizerEvent::SetTab(EqMode::Parametric));
        check_state(&format!("{theme_name}.parametric"), &m, tokens, true)?;

        let _ = m.step(EqualizerEvent::SetProblem(Some(
            "System Audio Recording permission denied for audio.setEqualizer".to_owned(),
        )));
        check_state(&format!("{theme_name}.problem"), &m, tokens, true)?;
    }
    Ok(())
}
