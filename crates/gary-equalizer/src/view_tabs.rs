//! Tab body builders (`Presets`, `10-Band`, `Parametric`) for the Equalizer view.

use std::sync::Arc;

use gary_types::EqualizerBandType;
use gary_ui::{ThemeTokens, hairline};
use rune::{Cursor, El, TextStyle, TxHandler, col, el, row, text};

use crate::dsp_math::{GRAPHIC_LABELS, format_db, format_freq, freq_to_norm, norm_to_freq};
use crate::presets::{EqPreset, suggested_preset_for_output};
use crate::state::{EqualizerEvent, EqualizerMachine, PresetFilter};
use crate::view::{
    EqDispatchFn, EqHostAction, EqHostFn, pill_button, render_compact_slider, render_tone_slider,
};

pub(super) fn render_presets_tab(
    machine: &EqualizerMachine,
    tokens: &ThemeTokens,
    preset_filter: PresetFilter,
    dispatch: Option<&EqDispatchFn>,
    host: Option<&EqHostFn>,
) -> El {
    let active_id = machine
        .active_profile()
        .map_or("off", |p| p.preset_id.as_str());
    let output_kind = machine.output_kind();
    let suggested = output_kind.and_then(suggested_preset_for_output);
    let all_presets_len = machine.all_presets().len();
    let presets = machine.visible_presets();
    let show_toggle = output_kind.is_some()
        && (preset_filter == PresetFilter::All || presets.len() < all_presets_len);
    let heading = match (preset_filter, output_kind) {
        (PresetFilter::Smart, Some(kind)) => format!("Presets for {}", kind.short_label()),
        (PresetFilter::All, Some(_)) => "All presets".to_owned(),
        (_, None) => "Presets".to_owned(),
    };
    let mut header_row = row()
        .w_full()
        .justify_between()
        .items_center()
        .gap(8.0)
        .child(inline_section_title(tokens, &heading));
    if show_toggle {
        let toggle_label = match preset_filter {
            PresetFilter::Smart => "Show all",
            PresetFilter::All => "For this output",
        };
        let mut toggle_btn = pill_button(tokens, toggle_label, false, dispatch.is_some());
        if let Some(d) = dispatch.cloned() {
            toggle_btn = toggle_btn.on_press(TxHandler::any(move |_| {
                d(EqualizerEvent::TogglePresetFilter)
            }));
        }
        header_row = header_row.child(toggle_btn);
    }
    let mut grid = col().w_full().gap(4.0);
    for pair in presets.chunks(2) {
        let mut r = row().w_full().gap(6.0);
        for preset in pair {
            let is_selected = preset.id == active_id;
            let is_match = suggested == Some(preset.id.as_str());
            r = r.child(render_preset_card(
                preset,
                is_selected,
                is_match,
                tokens,
                dispatch,
            ));
        }
        if pair.len() == 1 {
            r = r.child(el().grow(1.0).min_w(0.0));
        }
        grid = grid.child(r);
    }

    let bass = machine.active_profile().map_or(0.0, |p| p.extra_bass_db);
    let treble = machine.active_profile().map_or(0.0, |p| p.treble_db);
    let auto_preamp = machine.active_profile().is_none_or(|p| p.auto_preamp);

    let mut auto_btn = pill_button(
        tokens,
        if auto_preamp {
            "Auto-Preamp: On"
        } else {
            "Auto-Preamp: Off"
        },
        auto_preamp,
        dispatch.is_some(),
    );
    if let Some(d) = dispatch.cloned() {
        auto_btn = auto_btn.on_press(TxHandler::any(move |_| d(EqualizerEvent::ToggleAutoPreamp)));
    }

    let mut paste_btn = pill_button(tokens, "Paste AutoEQ", false, host.is_some());
    if let Some(h) = host.cloned() {
        paste_btn = paste_btn.on_press(TxHandler::any(move |_| h(EqHostAction::PasteAutoEq)));
    }

    let bass_cb = dispatch.cloned().map(|d| {
        Arc::new(move |val: f64| d(EqualizerEvent::SetExtraBass(val)))
            as Arc<dyn Fn(f64) + Send + Sync>
    });
    let treble_cb = dispatch.cloned().map(|d| {
        Arc::new(move |val: f64| d(EqualizerEvent::SetTreble(val)))
            as Arc<dyn Fn(f64) + Send + Sync>
    });

    col()
        .w_full()
        .gap(7.0)
        .child(header_row)
        .child(grid)
        .child(hairline(tokens))
        .child(render_tone_slider(
            "Extra bass",
            "100 Hz shelf",
            bass,
            0.0,
            12.0,
            tokens,
            bass_cb,
        ))
        .child(render_tone_slider(
            "Treble / air",
            "8 kHz shelf",
            treble,
            -6.0,
            6.0,
            tokens,
            treble_cb,
        ))
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(auto_btn)
                .child(paste_btn),
        )
}

fn render_preset_card(
    preset: &EqPreset,
    selected: bool,
    suggested: bool,
    tokens: &ThemeTokens,
    dispatch: Option<&EqDispatchFn>,
) -> El {
    let mut header = row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(6.0)
        .child(
            text(&preset.name)
                .grow(1.0)
                .min_w(0.0)
                .font(TextStyle::new(12.5, if selected { 600.0 } else { 500.0 }))
                .color(tokens.fg)
                .nowrap()
                .truncate(),
        );
    if suggested {
        header = header.child(
            el().px(5.0)
                .py(1.0)
                .radius(4.0)
                .fill(tokens.selected_hover)
                .shrink_by(0.0)
                .child(
                    text("Match")
                        .font(TextStyle::new(9.5, 600.0))
                        .color(tokens.accent)
                        .nowrap(),
                ),
        );
    }

    let mut card = col()
        .key(format!("eq-preset-{}", preset.id))
        .grow(1.0)
        .min_w(0.0)
        .px(10.0)
        .py(4.0)
        .gap(1.0)
        .radius(9.0)
        .fill(if selected {
            tokens.selected_hover
        } else {
            tokens.hover
        })
        .border(
            1.0,
            if selected {
                tokens.accent.alpha(0.65)
            } else {
                tokens.border_subtle
            },
        )
        .cursor(Cursor::Pointer)
        .child(header)
        .child(
            text(&preset.summary)
                .w_full()
                .font(TextStyle::new(10.5, 400.0))
                .color(tokens.fg_muted)
                .nowrap()
                .truncate(),
        );

    if !selected && dispatch.is_some() {
        card = card.hover(tokens.selected);
    }
    if let Some(d) = dispatch.cloned() {
        let id = preset.id.clone();
        card = card.on_press(TxHandler::any(move |_| {
            d(EqualizerEvent::SelectPreset(id.clone()))
        }));
    }
    card
}

fn inline_section_title(tokens: &ThemeTokens, label: &str) -> El {
    text(label)
        .grow(1.0)
        .min_w(0.0)
        .font(TextStyle::new(11.0, 500.0))
        .color(tokens.fg_muted)
        .nowrap()
        .truncate()
}

pub(super) fn render_graphic_tab(
    machine: &EqualizerMachine,
    tokens: &ThemeTokens,
    dispatch: Option<&EqDispatchFn>,
) -> El {
    let gains = machine
        .active_profile()
        .map_or([0.0; 10], |p| p.graphic_gains);

    let mut reset_btn = pill_button(tokens, "Reset Flat", false, dispatch.is_some());
    if let Some(d) = dispatch.cloned() {
        reset_btn =
            reset_btn.on_press(TxHandler::any(move |_| d(EqualizerEvent::ResetGraphicFlat)));
    }

    let mut rows = col().w_full().gap(5.0);
    for (idx, (label, &gain)) in GRAPHIC_LABELS.iter().zip(gains.iter()).enumerate() {
        let cb = dispatch.cloned().map(|d| {
            Arc::new(move |val: f64| {
                d(EqualizerEvent::SetGraphicBand {
                    index: idx,
                    gain_db: val,
                })
            }) as Arc<dyn Fn(f64) + Send + Sync>
        });
        rows = rows.child(render_compact_slider(
            label,
            gain,
            -12.0,
            12.0,
            format_db(gain),
            tokens,
            cb,
        ));
    }

    col()
        .w_full()
        .gap(8.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .gap(8.0)
                .child(inline_section_title(
                    tokens,
                    "10-Band ISO Graphic EQ (±12 dB)",
                ))
                .child(reset_btn),
        )
        .child(rows)
}

pub(super) fn render_parametric_tab(
    machine: &EqualizerMachine,
    tokens: &ThemeTokens,
    selected_band: Option<usize>,
    dispatch: Option<&EqDispatchFn>,
    host: Option<&EqHostFn>,
) -> El {
    let bands = machine
        .active_profile()
        .map_or(&[][..], |p| p.custom_bands.as_slice());
    let sel_idx = selected_band.filter(|&i| i < bands.len());
    let preamp = machine.active_profile().map_or(0.0, |p| p.custom_preamp_db);

    let mut add_btn = pill_button(tokens, "+ Band", false, dispatch.is_some());
    if let Some(d) = dispatch.cloned() {
        add_btn = add_btn.on_press(TxHandler::any(move |_| d(EqualizerEvent::AddBand)));
    }
    let mut paste_btn = pill_button(tokens, "Paste AutoEQ", false, host.is_some());
    if let Some(h) = host.cloned() {
        paste_btn = paste_btn.on_press(TxHandler::any(move |_| h(EqHostAction::PasteAutoEq)));
    }
    let mut copy_btn = pill_button(tokens, "Copy AutoEQ", false, host.is_some());
    if let Some(h) = host.cloned() {
        copy_btn = copy_btn.on_press(TxHandler::any(move |_| h(EqHostAction::CopyAutoEq)));
    }

    let mut band_chips = col().w_full().gap(4.0);
    for (row_idx, chunk) in bands.chunks(8).enumerate() {
        let mut chip_row = row().w_full().gap(4.0).items_center();
        for (offset, band) in chunk.iter().enumerate() {
            let idx = row_idx * 8 + offset;
            let is_sel = sel_idx == Some(idx);
            let mut chip = pill_button(
                tokens,
                &format!("{} {}", idx + 1, band.kind.short_label()),
                is_sel,
                dispatch.is_some(),
            );
            if let Some(d) = dispatch.cloned() {
                chip = chip.on_press(TxHandler::any(move |_| d(EqualizerEvent::SelectBand(idx))));
            }
            chip_row = chip_row.child(chip);
        }
        band_chips = band_chips.child(chip_row);
    }

    let inspector = if let Some(idx) = sel_idx {
        let band = bands[idx];
        let mut types = row().gap(4.0).items_center();
        for kind in EqualizerBandType::ALL {
            let mut b = pill_button(
                tokens,
                kind.short_label(),
                band.kind == kind,
                dispatch.is_some(),
            );
            if let Some(d) = dispatch.cloned() {
                b = b.on_press(TxHandler::any(move |_| {
                    d(EqualizerEvent::SetBandType { index: idx, kind })
                }));
            }
            types = types.child(b);
        }

        let mut en_btn = pill_button(
            tokens,
            if band.enabled { "On" } else { "Off" },
            band.enabled,
            dispatch.is_some(),
        );
        if let Some(d) = dispatch.cloned() {
            en_btn = en_btn.on_press(TxHandler::any(move |_| {
                d(EqualizerEvent::ToggleBandEnabled(idx))
            }));
        }

        let mut del_btn = pill_button(tokens, "Delete", false, dispatch.is_some());
        if let Some(d) = dispatch.cloned() {
            del_btn = del_btn.on_press(TxHandler::any(move |_| {
                d(EqualizerEvent::RemoveSelectedBand)
            }));
        }

        let freq_norm = f64::from(freq_to_norm(band.frequency));
        let freq_cb = dispatch.cloned().map(|d| {
            Arc::new(move |val: f64| {
                d(EqualizerEvent::SetBandFreq {
                    index: idx,
                    freq_hz: norm_to_freq(val as f32),
                })
            }) as Arc<dyn Fn(f64) + Send + Sync>
        });
        let gain_cb = dispatch.cloned().map(|d| {
            Arc::new(move |val: f64| {
                d(EqualizerEvent::SetBandGain {
                    index: idx,
                    gain_db: val,
                })
            }) as Arc<dyn Fn(f64) + Send + Sync>
        });
        let q_cb = dispatch.cloned().map(|d| {
            Arc::new(move |val: f64| d(EqualizerEvent::SetBandQ { index: idx, q: val }))
                as Arc<dyn Fn(f64) + Send + Sync>
        });
        col()
            .w_full()
            .px(10.0)
            .py(10.0)
            .gap(8.0)
            .radius(10.0)
            .fill(tokens.hover)
            .border(1.0, tokens.border_subtle)
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(types)
                    .child(row().gap(6.0).child(en_btn).child(del_btn)),
            )
            .child(render_compact_slider(
                "Freq",
                freq_norm,
                0.0,
                1.0,
                format_freq(band.frequency),
                tokens,
                freq_cb,
            ))
            .child(render_compact_slider(
                "Gain",
                band.gain,
                -18.0,
                18.0,
                format_db(band.gain),
                tokens,
                gain_cb,
            ))
            .child(render_compact_slider(
                "Q",
                band.q,
                0.2,
                12.0,
                format!("{:.2}", band.q),
                tokens,
                q_cb,
            ))
    } else {
        el().w_full().py(10.0).center().child(
            text("Select a band node or click + Band to edit")
                .font(TextStyle::new(11.5, 400.0))
                .color(tokens.fg_muted),
        )
    };

    col()
        .w_full()
        .gap(8.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .gap(8.0)
                .child(inline_section_title(
                    tokens,
                    "Drag curve nodes or edit selected band",
                ))
                .child(
                    row()
                        .gap(6.0)
                        .shrink_by(0.0)
                        .child(add_btn)
                        .child(paste_btn)
                        .child(copy_btn),
                ),
        )
        .child(band_chips)
        .child(inspector)
        .child(render_compact_slider(
            "Preamp",
            preamp,
            -18.0,
            12.0,
            format_db(preamp),
            tokens,
            dispatch.cloned().map(|d| {
                Arc::new(move |val: f64| d(EqualizerEvent::SetPreamp(val)))
                    as Arc<dyn Fn(f64) + Send + Sync>
            }),
        ))
}
