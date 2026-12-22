//! Pure Tinted Glass Rune view builder for the Equalizer Gary App.

use std::sync::Arc;

use gary_ui::{GlassKind, ThemeTokens, glass_surface_with_kind};
use rune::{Align, Color, Cursor, El, Phase, Shadow, TextStyle, TxHandler, col, el, row, text};

use crate::curve::{CURVE_HEIGHT, CURVE_WIDTH, render_curve_image};
use crate::dsp_math::{format_db, freq_to_norm, gain_to_norm, norm_to_freq, norm_to_gain};
use crate::state::{
    AbSlot, EqualizerEvent, EqualizerMachine, EqualizerPhase, FeedbackBanner, OutputState,
};
use crate::storage::EqMode;
use crate::view_tabs::{render_graphic_tab, render_parametric_tab, render_presets_tab};

pub const EQ_WINDOW_WIDTH: f32 = 640.0;
pub const EQ_SHADOW_PAD: f32 = 16.0;
pub const EQ_OVERLAY_WIDTH: f32 = EQ_WINDOW_WIDTH + EQ_SHADOW_PAD * 2.0;

pub type EqDispatchFn = Arc<dyn Fn(EqualizerEvent) + Send + Sync>;

/// Actions outside pure state transitions wired directly from view buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EqHostAction {
    PasteAutoEq,
    CopyAutoEq,
    OpenAudioCaptureSettings,
}

pub type EqHostFn = Arc<dyn Fn(EqHostAction) + Send + Sync>;

const HANDLE_SIZE: f32 = 18.0;

/// Renders the Equalizer window padded for outer shadow clearance.
#[must_use]
pub fn render_equalizer_padded(
    machine: &EqualizerMachine,
    tokens: &ThemeTokens,
    dispatch: Option<&EqDispatchFn>,
    host: Option<&EqHostFn>,
) -> El {
    let inner = render_equalizer(machine, tokens, dispatch, host);
    el().w(EQ_OVERLAY_WIDTH)
        .px(EQ_SHADOW_PAD)
        .py(EQ_SHADOW_PAD)
        .child(inner)
}

/// Renders the `640px` Tinted Glass Equalizer card.
#[must_use]
pub fn render_equalizer(
    machine: &EqualizerMachine,
    tokens: &ThemeTokens,
    dispatch: Option<&EqDispatchFn>,
    host: Option<&EqHostFn>,
) -> El {
    let EqualizerPhase::Open {
        tab,
        preset_filter,
        selected_band,
        ab_slot,
        feedback,
    } = machine.phase()
    else {
        return el().w(EQ_WINDOW_WIDTH).h(1.0);
    };

    let mut children = Vec::with_capacity(8);
    children.push(render_header(machine, tokens, *ab_slot, dispatch));
    children.push(render_curve_panel(
        machine,
        tokens,
        *tab,
        *selected_band,
        dispatch,
    ));
    children.push(render_tabs(tokens, *tab, dispatch));

    let body = match tab {
        EqMode::Preset => render_presets_tab(machine, tokens, *preset_filter, dispatch, host),
        EqMode::Graphic => render_graphic_tab(machine, tokens, dispatch),
        EqMode::Parametric => {
            render_parametric_tab(machine, tokens, *selected_band, dispatch, host)
        }
    };
    children.push(body);

    if let Some(prob) = machine.problem() {
        children.push(render_problem_banner(prob, tokens, host));
    } else if let Some(banner) = feedback {
        children.push(render_feedback_banner(banner, tokens));
    }

    children.push(render_footer(tokens));

    glass_surface_with_kind(
        tokens,
        GlassKind::Glass,
        EQ_WINDOW_WIDTH,
        16.0,
        24.0,
        14.0,
        10.0,
        children,
    )
}

fn render_header(
    machine: &EqualizerMachine,
    tokens: &ThemeTokens,
    ab_slot: AbSlot,
    dispatch: Option<&EqDispatchFn>,
) -> El {
    let (device_title, subtitle) = match machine.output() {
        OutputState::Connected { name, .. } => (
            name.as_str(),
            if machine.active_profile().is_some_and(|p| p.bypass) {
                "Bypassed · changes wait until enabled"
            } else if machine.compose_equalizer().is_some() {
                "Active · auto-switched per output"
            } else {
                "Flat · unchanged output"
            },
        ),
        OutputState::Disconnected => ("No output device", "Connect speakers or headphones"),
    };
    let bypassed = machine.active_profile().is_some_and(|p| p.bypass);
    let active = machine.compose_equalizer().is_some();

    let mut toggle = pill_button(
        tokens,
        if bypassed {
            "Bypassed"
        } else if active {
            "Active"
        } else {
            "Off"
        },
        !bypassed && active,
        dispatch.is_some(),
    );
    if let Some(d) = dispatch.cloned() {
        toggle = toggle.on_press(TxHandler::any(move |_| d(EqualizerEvent::ToggleBypass)));
    }

    let ab_label = match ab_slot {
        AbSlot::A => "A / B",
        AbSlot::B => "B / A",
    };
    let mut ab_btn = pill_button(tokens, ab_label, ab_slot == AbSlot::B, dispatch.is_some());
    if let Some(d) = dispatch.cloned() {
        ab_btn = ab_btn.on_press(TxHandler::any(move |_| d(EqualizerEvent::ToggleAb)));
    }

    let mut close_btn = pill_button(tokens, "Done", false, dispatch.is_some());
    if let Some(d) = dispatch.cloned() {
        close_btn = close_btn.on_press(TxHandler::any(move |_| d(EqualizerEvent::Close)));
    }

    row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(12.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text("Equalizer")
                        .font(TextStyle::new(15.0, 600.0))
                        .color(tokens.fg)
                        .nowrap()
                        .truncate(),
                )
                .child(
                    text(format!("{device_title} · {subtitle}"))
                        .font(TextStyle::new(11.5, 400.0))
                        .color(tokens.fg_muted)
                        .nowrap()
                        .truncate(),
                ),
        )
        .child(
            row()
                .gap(6.0)
                .items_center()
                .shrink_by(0.0)
                .child(ab_btn)
                .child(toggle)
                .child(close_btn),
        )
}

fn render_curve_panel(
    machine: &EqualizerMachine,
    tokens: &ThemeTokens,
    tab: EqMode,
    selected_band: Option<usize>,
    dispatch: Option<&EqDispatchFn>,
) -> El {
    let preview = machine.preview_equalizer();
    let bypassed = machine.active_profile().is_some_and(|p| p.bypass);
    let curve_img = render_curve_image(
        preview.as_ref(),
        tokens.accent,
        tokens.fg_muted,
        tokens.fg_secondary,
        bypassed,
    );

    let mut graph = el()
        .key("eq-curve")
        .size(CURVE_WIDTH, CURVE_HEIGHT)
        .radius(10.0)
        .clip_rounded(10.0)
        .fill(tokens.hover)
        .border(1.0, tokens.border_subtle)
        .child(curve_img);

    if tab == EqMode::Parametric
        && let Some(profile) = machine.active_profile()
    {
        for (idx, band) in profile.custom_bands.iter().enumerate() {
            let is_sel = selected_band == Some(idx);
            let x = (freq_to_norm(band.frequency) * CURVE_WIDTH - HANDLE_SIZE * 0.5)
                .clamp(2.0, CURVE_WIDTH - HANDLE_SIZE - 2.0);
            let y = (gain_to_norm(band.gain) * CURVE_HEIGHT - HANDLE_SIZE * 0.5)
                .clamp(2.0, CURVE_HEIGHT - HANDLE_SIZE - 2.0);
            let fill = if !band.enabled {
                tokens.fg_faint
            } else if is_sel {
                tokens.accent
            } else {
                tokens.bg
            };
            let border = if is_sel { tokens.thumb } else { tokens.accent };
            let txt_color = if is_sel && band.enabled {
                tokens.bg
            } else {
                tokens.fg
            };
            let mut handle = el()
                .key(format!("eq-node-{idx}"))
                .absolute(x, y)
                .size(HANDLE_SIZE, HANDLE_SIZE)
                .radius(HANDLE_SIZE * 0.5)
                .fill(fill)
                .border(1.5, border)
                .center()
                .cursor(Cursor::Pointer)
                .child(
                    text(format!("{}", idx + 1))
                        .font(TextStyle::new(9.5, 600.0))
                        .color(txt_color)
                        .nowrap(),
                );
            if let Some(d) = dispatch.cloned() {
                handle = handle.on_drag_any(move |drag, _| {
                    if matches!(drag.phase, Phase::Down) {
                        d(EqualizerEvent::SelectBand(idx));
                    }
                    let px = (x + drag.x).clamp(0.0, CURVE_WIDTH);
                    let py = (y + drag.y).clamp(0.0, CURVE_HEIGHT);
                    let freq = norm_to_freq(px / CURVE_WIDTH);
                    let gain = norm_to_gain(py / CURVE_HEIGHT);
                    d(EqualizerEvent::SetBandFreq {
                        index: idx,
                        freq_hz: freq,
                    });
                    d(EqualizerEvent::SetBandGain {
                        index: idx,
                        gain_db: gain,
                    });
                });
            }
            graph = graph.child(handle);
        }
    }

    let preamp_text = preview.as_ref().map_or_else(
        || "Preamp 0.0 dB".to_owned(),
        |eq| format!("Preamp {}", format_db(eq.preamp)),
    );

    let freq_labels = ["20", "100", "500", "1k", "5k", "20k"]
        .into_iter()
        .map(|lbl| {
            text(lbl)
                .font(TextStyle::new(10.0, 400.0).features("'tnum' 1"))
                .color(tokens.fg_muted)
                .nowrap()
        });

    col().w_full().gap(4.0).child(graph).child(
        row()
            .w_full()
            .justify_between()
            .items_center()
            .child(
                row()
                    .grow(1.0)
                    .pr(16.0)
                    .justify_between()
                    .children(freq_labels),
            )
            .child(
                text(preamp_text)
                    .shrink_by(0.0)
                    .font(TextStyle::new(10.5, 500.0).features("'tnum' 1"))
                    .color(tokens.fg_muted)
                    .nowrap(),
            ),
    )
}

fn render_tabs(tokens: &ThemeTokens, active_tab: EqMode, dispatch: Option<&EqDispatchFn>) -> El {
    let mut bar = row()
        .w_full()
        .px(3.0)
        .py(3.0)
        .gap(3.0)
        .radius(9.0)
        .fill(tokens.hover)
        .border(1.0, tokens.border_subtle);
    for tab in EqMode::ALL {
        let selected = tab == active_tab;
        let mut item = el()
            .grow(1.0)
            .h(26.0)
            .radius(6.5)
            .center()
            .cursor(Cursor::Pointer)
            .fill(if selected {
                tokens.selected_hover
            } else {
                Color::TRANSPARENT
            })
            .child(
                text(tab.label())
                    .font(TextStyle::new(12.0, if selected { 600.0 } else { 400.0 }))
                    .color(if selected {
                        tokens.fg
                    } else {
                        tokens.fg_secondary
                    })
                    .nowrap(),
            );
        if !selected && dispatch.is_some() {
            item = item.hover(tokens.hover);
        }
        if let Some(d) = dispatch.cloned() {
            item = item.on_press(TxHandler::any(move |_| d(EqualizerEvent::SetTab(tab))));
        }
        bar = bar.child(item);
    }
    bar
}

pub(super) fn render_tone_slider(
    label: &str,
    sub: &str,
    value: f64,
    min: f64,
    max: f64,
    tokens: &ThemeTokens,
    on_change: Option<Arc<dyn Fn(f64) + Send + Sync>>,
) -> El {
    let pct = if max > min {
        ((value - min) / (max - min)).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    col()
        .w_full()
        .gap(4.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(
                    row()
                        .gap(6.0)
                        .items_center()
                        .child(
                            text(label)
                                .font(TextStyle::new(12.0, 500.0))
                                .color(tokens.fg)
                                .nowrap(),
                        )
                        .child(
                            text(sub)
                                .font(TextStyle::new(10.5, 400.0))
                                .color(tokens.fg_muted)
                                .nowrap(),
                        ),
                )
                .child(
                    text(format_db(value))
                        .font(TextStyle::new(11.5, 500.0).features("'tnum' 1"))
                        .color(tokens.fg_secondary)
                        .nowrap(),
                ),
        )
        .child(horizontal_slider(pct, min, max, tokens, on_change))
}

pub(super) fn render_compact_slider(
    label: &str,
    value: f64,
    min: f64,
    max: f64,
    readout: String,
    tokens: &ThemeTokens,
    on_change: Option<Arc<dyn Fn(f64) + Send + Sync>>,
) -> El {
    let pct = if max > min {
        ((value - min) / (max - min)).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    row()
        .w_full()
        .h(20.0)
        .gap(10.0)
        .items_center()
        .child(
            text(label)
                .w(44.0)
                .shrink_by(0.0)
                .font(TextStyle::new(11.0, 500.0).features("'tnum' 1"))
                .color(tokens.fg_secondary)
                .nowrap(),
        )
        .child(horizontal_slider(pct, min, max, tokens, on_change))
        .child(
            text(readout)
                .w(56.0)
                .shrink_by(0.0)
                .align(Align::End)
                .font(TextStyle::new(11.0, 500.0).features("'tnum' 1"))
                .color(tokens.fg_muted)
                .nowrap(),
        )
}

fn horizontal_slider(
    pct: f32,
    min: f64,
    max: f64,
    tokens: &ThemeTokens,
    on_change: Option<Arc<dyn Fn(f64) + Send + Sync>>,
) -> El {
    let thumb = 10.0;
    let fill_color = tokens.accent;
    let rem_color = if tokens.is_dark {
        Color::srgba_u8(255, 255, 255, 38)
    } else {
        Color::srgba_u8(0, 0, 0, 28)
    };
    let mut s = row()
        .grow(1.0)
        .min_w(0.0)
        .h(18.0)
        .items_center()
        .cursor(Cursor::Pointer);
    if pct > 0.001 {
        let fg = if pct >= 0.999 { 1.0 } else { pct };
        s = s.child(el().grow(fg).h(4.0).radius(2.0).fill(fill_color));
    }
    s = s.child(
        el().size(thumb, thumb)
            .shrink_by(0.0)
            .radius(thumb * 0.5)
            .fill(tokens.thumb)
            .border(0.75, tokens.border)
            .box_shadow(Shadow {
                x: 0.0,
                y: 1.0,
                blur: 2.5,
                spread: 0.0,
                color: Color::srgba_u8(0, 0, 0, if tokens.is_dark { 100 } else { 55 }),
                inset: false,
            }),
    );
    if pct < 0.999 {
        let rg = if pct <= 0.001 { 1.0 } else { 1.0 - pct };
        s = s.child(el().grow(rg).h(4.0).radius(2.0).fill(rem_color));
    }
    if let Some(cb) = on_change {
        s = s.on_drag_any(move |drag, _| {
            let usable = (drag.w - thumb).max(1.0);
            let t = f64::from(((drag.x - thumb * 0.5) / usable).clamp(0.0, 1.0));
            cb(min + (max - min) * t);
        });
    }
    s
}

pub(super) fn pill_button(
    tokens: &ThemeTokens,
    label: &str,
    active: bool,
    interactive: bool,
) -> El {
    let mut btn = el()
        .h(24.0)
        .px(9.0)
        .radius(6.5)
        .shrink_by(0.0)
        .center()
        .fill(if active {
            tokens.selected_hover
        } else {
            tokens.hover
        })
        .border(
            1.0,
            if active {
                tokens.accent.alpha(0.65)
            } else {
                tokens.border_subtle
            },
        )
        .child(
            text(label)
                .font(TextStyle::new(11.0, if active { 600.0 } else { 500.0 }))
                .color(if active {
                    tokens.fg
                } else {
                    tokens.fg_secondary
                })
                .nowrap(),
        );
    if interactive {
        btn = btn.hover(tokens.selected).cursor(Cursor::Pointer);
    }
    btn
}

fn render_problem_banner(problem: &str, tokens: &ThemeTokens, host: Option<&EqHostFn>) -> El {
    let mut settings_btn = pill_button(tokens, "Open Settings", false, host.is_some());
    if let Some(h) = host.cloned() {
        settings_btn = settings_btn.on_press(TxHandler::any(move |_| {
            h(EqHostAction::OpenAudioCaptureSettings)
        }));
    }
    row()
        .w_full()
        .px(10.0)
        .py(8.0)
        .gap(10.0)
        .radius(8.0)
        .items_center()
        .justify_between()
        .fill(tokens.bad.alpha(0.14))
        .border(1.0, tokens.bad.alpha(0.35))
        .child(
            text(problem)
                .grow(1.0)
                .min_w(0.0)
                .font(TextStyle::new(11.5, 500.0))
                .color(tokens.bad)
                .wrap(),
        )
        .child(settings_btn)
}

fn render_feedback_banner(banner: &FeedbackBanner, tokens: &ThemeTokens) -> El {
    let (msg, color) = match banner {
        FeedbackBanner::Info(s) => (s.as_str(), tokens.fg_secondary),
        FeedbackBanner::Error(s) => (s.as_str(), tokens.bad),
    };
    el().w_full()
        .px(10.0)
        .py(6.0)
        .radius(8.0)
        .fill(color.alpha(0.12))
        .border(1.0, color.alpha(0.28))
        .child(
            text(msg)
                .font(TextStyle::new(11.5, 500.0))
                .color(color)
                .wrap(),
        )
}

fn render_footer(tokens: &ThemeTokens) -> El {
    row()
        .w_full()
        .pt(2.0)
        .justify_between()
        .items_center()
        .child(
            text("Limiter protects output below -1 dBFS")
                .font(TextStyle::new(10.5, 400.0))
                .color(tokens.fg_muted)
                .nowrap(),
        )
        .child(
            text("Esc to close")
                .font(TextStyle::new(10.5, 400.0))
                .color(tokens.fg_muted)
                .nowrap(),
        )
}
