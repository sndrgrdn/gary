//! Built-in `gary.now-playing` plugin: menu bar track indicator and playback control panel.

use gary_plugin_sdk::{
    Align, CapabilityName, DragPhase, Effect, GaryPlugin, Icon, IconButton, Input, Justify, Label,
    MediaCommand, MenuBarItem, Millis, NonNegF64, NowPlayingSnapshot, Percent, PluginPresence,
    Slider, Stack, Surface, SurfaceEvent, Symbol, Tone, TopicCapability, Topics, Ui, Weight,
};

const NOW_PLAYING_TOPIC: TopicCapability =
    match TopicCapability::try_new(CapabilityName::NowPlaying) {
        Some(cap) => cap,
        None => panic!("nowplaying publishes a topic"),
    };

const SEEK_SETTLE_MS: u64 = 1500;
const SEEK_SETTLE_TOLERANCE_MS: f64 = 2000.0;

/// Timer keys scheduled by [`NowPlayingPlugin`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NowPlayingTimer {
    SeekSettle,
}

/// Explicit interaction state for [`NowPlayingPlugin`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum NowPlayingState {
    #[default]
    Idle,
    Scrubbing(Percent),
    Seeking {
        target: Percent,
        target_ms: u64,
    },
}

/// UI actions emitted by [`NowPlayingPlugin`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NowPlayingEvent {
    TogglePanel,
    Control(MediaCommand),
    Scrub(Percent, DragPhase),
}

/// Menu bar item and panel displaying active media playback with transport and seek controls.
pub struct NowPlayingPlugin;

impl GaryPlugin for NowPlayingPlugin {
    type State = NowPlayingState;
    type Event = NowPlayingEvent;
    type Timer = NowPlayingTimer;

    const ID: &'static str = "gary.now-playing";
    const NAME: &'static str = "Now Playing";
    const CAPABILITIES: &'static [CapabilityName] = &[CapabilityName::NowPlaying];
    const SUBSCRIBES: &'static [TopicCapability] = &[NOW_PLAYING_TOPIC];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        (NowPlayingState::Idle, Vec::new())
    }

    fn step(
        state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        match input {
            Input::Action(NowPlayingEvent::TogglePanel) => {
                (state, vec![Effect::SurfaceToggle(Surface::Panel)])
            }
            Input::Action(NowPlayingEvent::Control(cmd)) => match cmd {
                MediaCommand::Previous | MediaCommand::Next => {
                    let mut effects = vec![Effect::NowPlayingControl(cmd)];
                    if let Some(cancel) = cancel_seek_effect(&state) {
                        effects.push(cancel);
                    }
                    (NowPlayingState::Idle, effects)
                }
                MediaCommand::Play | MediaCommand::Pause | MediaCommand::Toggle => {
                    (state, vec![Effect::NowPlayingControl(cmd)])
                }
            },
            Input::Action(NowPlayingEvent::Scrub(pct, phase)) => match phase {
                DragPhase::Start | DragPhase::Move => (
                    NowPlayingState::Scrubbing(pct),
                    cancel_seek_effect(&state).into_iter().collect(),
                ),
                DragPhase::Cancel => (
                    NowPlayingState::Idle,
                    cancel_seek_effect(&state).into_iter().collect(),
                ),
                DragPhase::Commit => match valid_duration(topics.now_playing.as_deref()) {
                    Some(duration) => {
                        let target_secs = f64::from(pct.value()) * duration;
                        let target_ms = (target_secs * 1000.0).round() as u64;
                        (
                            NowPlayingState::Seeking {
                                target: pct,
                                target_ms,
                            },
                            vec![
                                Effect::NowPlayingSeek(NonNegF64::clamped(target_secs)),
                                Effect::TimerSet {
                                    key: NowPlayingTimer::SeekSettle,
                                    delay: Millis::from_clamped(SEEK_SETTLE_MS),
                                },
                            ],
                        )
                    }
                    None => (
                        NowPlayingState::Idle,
                        cancel_seek_effect(&state).into_iter().collect(),
                    ),
                },
            },
            Input::Surface(SurfaceEvent::Closed(Surface::Panel)) => (
                NowPlayingState::Idle,
                cancel_seek_effect(&state).into_iter().collect(),
            ),
            Input::Surface(
                SurfaceEvent::Opened(_) | SurfaceEvent::Closed(Surface::MenuBarItem | Surface::Osd),
            ) => (state, Vec::new()),
            Input::Topic(_) => {
                let has_valid_dur = valid_duration(topics.now_playing.as_deref()).is_some();
                match state {
                    NowPlayingState::Idle => (NowPlayingState::Idle, Vec::new()),
                    NowPlayingState::Scrubbing(pct) => {
                        let next = if has_valid_dur {
                            NowPlayingState::Scrubbing(pct)
                        } else {
                            NowPlayingState::Idle
                        };
                        (next, Vec::new())
                    }
                    NowPlayingState::Seeking { target, target_ms } => {
                        let settled = !has_valid_dur
                            || topics
                                .now_playing
                                .as_deref()
                                .and_then(|snap| snap.elapsed)
                                .filter(|el| el.is_finite() && *el >= 0.0)
                                .is_some_and(|el| {
                                    (el * 1000.0 - target_ms as f64).abs()
                                        <= SEEK_SETTLE_TOLERANCE_MS
                                });
                        if settled {
                            (
                                NowPlayingState::Idle,
                                vec![Effect::TimerCancel(NowPlayingTimer::SeekSettle)],
                            )
                        } else {
                            (NowPlayingState::Seeking { target, target_ms }, Vec::new())
                        }
                    }
                }
            }
            Input::AsyncCompleted { .. } | Input::MediaKey(_) => (state, Vec::new()),
            Input::TimerFired(NowPlayingTimer::SeekSettle) => (NowPlayingState::Idle, Vec::new()),
        }
    }

    fn render(state: &Self::State, surface: Surface, topics: &Topics, ui: &mut Ui<Self::Event>) {
        match surface {
            Surface::MenuBarItem => {
                let Some(snap) = topics.now_playing.as_deref() else {
                    return;
                };
                let Some(label) = bar_label(snap) else {
                    return;
                };
                let (icon_tone, text_tone) = if snap.is_playing {
                    (Tone::Fg, Tone::Fg)
                } else {
                    (Tone::FgMuted, Tone::FgSecondary)
                };
                ui.menu_bar_item(
                    MenuBarItem::new("Now Playing")
                        .px(7.0)
                        .gap(6.0)
                        .on_press(NowPlayingEvent::TogglePanel)
                        .on_middle_press(NowPlayingEvent::Control(MediaCommand::Toggle)),
                    |ui| {
                        ui.symbol(Symbol::new(Icon::MusicNote).size(13.0).tone(icon_tone));
                        ui.label(
                            Label::new(label)
                                .size(12.5)
                                .max_width(200.0)
                                .marquee()
                                .tone(text_tone),
                        );
                    },
                );
            }
            Surface::Panel => {
                ui.panel(296.0, |ui| {
                    let Some(snap) = topics.now_playing.as_deref() else {
                        ui.empty_state(Icon::MusicNote, "Nothing playing");
                        return;
                    };
                    let Some(title) = active_title(snap) else {
                        ui.empty_state(Icon::MusicNote, "Nothing playing");
                        return;
                    };
                    ui.row(Stack::gap(12.0).align(Align::Center), |ui| {
                        ui.now_playing_artwork(56.0, Some(8.0));
                        ui.col(Stack::gap(2.0), |ui| {
                            ui.label(
                                Label::new(title)
                                    .size(14.0)
                                    .weight(Weight::Semibold)
                                    .tone(Tone::Fg)
                                    .max_width(200.0)
                                    .marquee(),
                            );
                            if let Some(sub) = subtitle(snap) {
                                ui.label(
                                    Label::new(sub)
                                        .size(12.5)
                                        .tone(Tone::FgSecondary)
                                        .max_width(200.0)
                                        .marquee(),
                                );
                            }
                        });
                    });
                    if let Some(duration) = valid_duration(Some(snap)) {
                        let (progress, shown_elapsed) = match *state {
                            NowPlayingState::Scrubbing(pct)
                            | NowPlayingState::Seeking { target: pct, .. } => {
                                (pct, f64::from(pct.value()) * duration)
                            }
                            NowPlayingState::Idle => {
                                let elapsed = snap
                                    .elapsed
                                    .filter(|v| v.is_finite() && *v >= 0.0)
                                    .unwrap_or(0.0)
                                    .min(duration);
                                (Percent::clamped((elapsed / duration) as f32), elapsed)
                            }
                        };
                        ui.col(Stack::gap(4.0), |ui| {
                            ui.slider(
                                Slider::new(progress, "Playback position")
                                    .on_drag(NowPlayingEvent::Scrub),
                            );
                            ui.row(Stack::gap(8.0).justify(Justify::Between), |ui| {
                                ui.label(
                                    Label::new(format_duration(shown_elapsed))
                                        .size(11.5)
                                        .tabular()
                                        .tone(Tone::FgMuted),
                                );
                                ui.label(
                                    Label::new(format_duration(duration))
                                        .size(11.5)
                                        .tabular()
                                        .tone(Tone::FgMuted),
                                );
                            });
                        });
                    }
                    let (toggle_icon, toggle_label) = if snap.is_playing {
                        (Icon::Pause, "Pause")
                    } else {
                        (Icon::Play, "Play")
                    };
                    ui.row(
                        Stack::gap(12.0)
                            .align(Align::Center)
                            .justify(Justify::Center),
                        |ui| {
                            ui.icon_button(
                                IconButton::new(Icon::Backward, "Previous")
                                    .size(32.0)
                                    .icon_size(16.0)
                                    .round(true)
                                    .on_press(NowPlayingEvent::Control(MediaCommand::Previous)),
                            );
                            ui.icon_button(
                                IconButton::new(toggle_icon, toggle_label)
                                    .size(36.0)
                                    .icon_size(18.0)
                                    .round(true)
                                    .tone(Tone::Fg)
                                    .on_press(NowPlayingEvent::Control(MediaCommand::Toggle)),
                            );
                            ui.icon_button(
                                IconButton::new(Icon::Forward, "Next")
                                    .size(32.0)
                                    .icon_size(16.0)
                                    .round(true)
                                    .on_press(NowPlayingEvent::Control(MediaCommand::Next)),
                            );
                        },
                    );
                });
            }
            Surface::Osd => {}
        }
    }
}

fn cancel_seek_effect(state: &NowPlayingState) -> Option<Effect<NowPlayingTimer>> {
    match state {
        NowPlayingState::Seeking { .. } => Some(Effect::TimerCancel(NowPlayingTimer::SeekSettle)),
        NowPlayingState::Idle | NowPlayingState::Scrubbing(_) => None,
    }
}

fn trimmed_non_empty(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|s| !s.is_empty())
}

fn active_title(snap: &NowPlayingSnapshot) -> Option<&str> {
    trimmed_non_empty(snap.title.as_deref())
}

fn bar_label(snap: &NowPlayingSnapshot) -> Option<String> {
    let title = active_title(snap)?;
    Some(match trimmed_non_empty(snap.artist.as_deref()) {
        Some(artist) => format!("{artist} · {title}"),
        None => title.to_owned(),
    })
}

fn valid_duration(snap: Option<&NowPlayingSnapshot>) -> Option<f64> {
    snap.and_then(|s| s.duration)
        .filter(|d| d.is_finite() && *d > 0.0)
}

fn subtitle(snap: &NowPlayingSnapshot) -> Option<String> {
    let artist = trimmed_non_empty(snap.artist.as_deref());
    let album = trimmed_non_empty(snap.album.as_deref());
    match (artist, album) {
        (Some(a), Some(b)) => Some(format!("{a} · {b}")),
        (Some(a), None) => Some(a.to_owned()),
        (None, Some(b)) => Some(b.to_owned()),
        (None, None) => None,
    }
}

fn format_duration(secs: f64) -> String {
    let clamped = if secs.is_finite() && secs > 0.0 {
        secs.min(359_999.0)
    } else {
        0.0
    };
    let total = clamped.floor() as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use gary_plugin_sdk::testing::Harness;
    use gary_plugin_sdk::{HostEffect, TopicPayload, UiEvent, UiNode};
    use tear_pbt::prelude::*;

    fn find_icon_button(tree: &UiNode, label: &str) -> Option<gary_plugin_sdk::ActionId> {
        tree.find_map(&mut |n| {
            if let UiNode::IconButton(btn) = n
                && btn.label == label
            {
                btn.on_press
            } else {
                None
            }
        })
    }

    fn observe_optional_cancel(h: &mut Harness<NowPlayingPlugin>, active_token: &mut Option<u64>) {
        if let Some(tok) = active_token.take() {
            h.observe(&[HostEffect::TimerCancel(tok)]);
        } else {
            h.observe(&[]);
        }
    }

    fn assert_seeking_panel(
        h: &mut Harness<NowPlayingPlugin>,
        expected_pct: Percent,
        dur: f64,
    ) -> Result<(), String> {
        let rendered = h.render(Surface::Panel).expect("panel");
        let shown_val = rendered.find_map(&mut |n| {
            if let UiNode::Slider(s) = n {
                Some(s.value)
            } else {
                None
            }
        });
        if shown_val != Some(expected_pct) {
            return Err(format!(
                "slider mismatch: {shown_val:?} != {expected_pct:?}"
            ));
        }
        let expected_elapsed = format_duration(f64::from(expected_pct.value()) * dur);
        let has_elapsed = rendered
            .find_map(&mut |n| {
                if let UiNode::Label(l) = n
                    && l.tabular
                    && l.text == expected_elapsed
                {
                    Some(())
                } else {
                    None
                }
            })
            .is_some();
        if !has_elapsed {
            return Err(format!(
                "missing seeking elapsed label {expected_elapsed:?}"
            ));
        }
        Ok(())
    }

    #[derive(Clone, Copy, Debug)]
    enum StepEvent {
        Scrub(DragPhase, Percent),
        ClosePanel,
        TimerFired,
        Topic { elapsed: Option<f64>, has_dur: bool },
        Control(MediaCommand),
    }

    #[tear_pbt::test]
    fn bar_visibility_panel_transport_and_scrub_machine_hold() {
        let title_gen = gens::constant_from([None, Some(""), Some("   "), Some("Duality")]);
        let artist_gen = gens::constant_from([None, Some(""), Some("   "), Some("Waywell")]);
        let album_gen = gens::constant_from([None, Some(""), Some("   "), Some("Duality LP")]);
        let dur_gen =
            gens::constant_from([None, Some(-5.0), Some(0.0), Some(f64::NAN), Some(187.0)]);
        let el_gen = gens::constant_from([None, Some(-1.0), Some(f64::INFINITY), Some(135.0)]);
        let pct_gen = gens::u32_range(0..=255).map(|n| Percent::clamped(n as f32 / 255.0));
        let event_gen = gens::one_of([
            gens::tuple((
                gens::constant_from([
                    DragPhase::Start,
                    DragPhase::Move,
                    DragPhase::Cancel,
                    DragPhase::Commit,
                ]),
                pct_gen,
            ))
            .map(|(p, pct)| StepEvent::Scrub(p, pct)),
            gens::constant(StepEvent::ClosePanel),
            gens::constant(StepEvent::TimerFired),
            gens::tuple((
                gens::constant_from([
                    None,
                    Some(-1.0),
                    Some(f64::NAN),
                    Some(0.0),
                    Some(93.5),
                    Some(180.0),
                ]),
                gens::bool(),
            ))
            .map(|(elapsed, has_dur)| StepEvent::Topic { elapsed, has_dur }),
            gens::constant_from([
                MediaCommand::Toggle,
                MediaCommand::Previous,
                MediaCommand::Next,
            ])
            .map(StepEvent::Control),
        ]);
        let seq_gen = gens::vec(event_gen, 0..=24);

        property(
            gens::tuple((
                title_gen,
                artist_gen,
                album_gen,
                gens::bool(),
                dur_gen,
                el_gen,
                seq_gen,
            )),
            |_cx, (title, artist, album, is_playing, duration, elapsed, seq)| {
                let mut h = Harness::<NowPlayingPlugin>::new();
                prop_assert_eq!(h.render(Surface::MenuBarItem), None);

                let snap = NowPlayingSnapshot {
                    title: title.map(str::to_owned),
                    artist: artist.map(str::to_owned),
                    album: album.map(str::to_owned),
                    is_playing,
                    duration,
                    elapsed,
                    artwork: None,
                };
                h.try_topic(TopicPayload::NowPlaying(Arc::new(snap.clone())))
                    .expect("topic");

                let expected_active = active_title(&snap).is_some();
                let bar = h.render(Surface::MenuBarItem);
                prop_assert_eq!(bar.is_some(), expected_active);

                let panel = h.render(Surface::Panel).expect("panel always renders");
                let has_empty = panel
                    .find_map(&mut |n| {
                        if let UiNode::EmptyState(e) = n {
                            Some(e.message.as_str() == "Nothing playing")
                        } else {
                            None
                        }
                    })
                    .unwrap_or(false);
                prop_assert_eq!(has_empty, !expected_active);

                if !expected_active {
                    return;
                }

                let expected_bar_label = match (trimmed_non_empty(artist), trimmed_non_empty(title))
                {
                    (Some(a), Some(t)) => format!("{a} · {t}"),
                    (None, Some(t)) => t.to_owned(),
                    (_, None) => {
                        prop_assert!(false, "expected active title");
                        return;
                    }
                };
                let bar_tree = bar.expect("bar tree");
                let actual_bar_label = bar_tree.find_map(&mut |n| {
                    if let UiNode::Label(l) = n {
                        prop_assert!(l.marquee);
                        prop_assert_eq!(l.max_width, Some(200.0));
                        Some(l.text.clone())
                    } else {
                        None
                    }
                });
                prop_assert_eq!(actual_bar_label, Some(expected_bar_label));

                let expected_title = trimmed_non_empty(title).map(str::to_owned);
                let actual_title = panel.find_map(&mut |n| {
                    if let UiNode::Label(l) = n
                        && l.weight == Some(Weight::Semibold)
                    {
                        prop_assert!(l.marquee);
                        prop_assert_eq!(l.max_width, Some(200.0));
                        Some(l.text.clone())
                    } else {
                        None
                    }
                });
                prop_assert_eq!(actual_title, expected_title);

                let expected_subtitle = match (trimmed_non_empty(artist), trimmed_non_empty(album))
                {
                    (Some(a), Some(b)) => Some(format!("{a} · {b}")),
                    (Some(a), None) => Some(a.to_owned()),
                    (None, Some(b)) => Some(b.to_owned()),
                    (None, None) => None,
                };
                let actual_subtitle = panel.find_map(&mut |n| {
                    if let UiNode::Label(l) = n
                        && l.tone == Some(Tone::FgSecondary)
                    {
                        prop_assert!(l.marquee);
                        prop_assert_eq!(l.max_width, Some(200.0));
                        Some(l.text.clone())
                    } else {
                        None
                    }
                });
                prop_assert_eq!(actual_subtitle, expected_subtitle);

                let (press, middle) = bar_tree
                    .find_map(&mut |n| {
                        if let UiNode::MenuBarItem(p) = n {
                            Some((p.on_press?, p.on_middle_press?))
                        } else {
                            None
                        }
                    })
                    .expect("menu bar actions");
                h.dispatch_ui(UiEvent::Press(press));
                h.observe(&[HostEffect::SurfaceToggle(Surface::Panel)]);
                h.dispatch_ui(UiEvent::MiddlePress(middle));
                h.observe(&[HostEffect::NowPlayingControl(MediaCommand::Toggle)]);

                let prev_id = find_icon_button(&panel, "Previous").expect("previous button");
                let toggle_label = if is_playing { "Pause" } else { "Play" };
                let toggle_id = find_icon_button(&panel, toggle_label).expect("toggle button");
                let next_id = find_icon_button(&panel, "Next").expect("next button");
                h.dispatch_ui(UiEvent::Press(prev_id));
                h.observe(&[HostEffect::NowPlayingControl(MediaCommand::Previous)]);
                h.dispatch_ui(UiEvent::Press(toggle_id));
                h.observe(&[HostEffect::NowPlayingControl(MediaCommand::Toggle)]);
                h.dispatch_ui(UiEvent::Press(next_id));
                h.observe(&[HostEffect::NowPlayingControl(MediaCommand::Next)]);

                let valid_dur = valid_duration(Some(&snap));
                let slider = panel.find_map(&mut |n| {
                    if let UiNode::Slider(s) = n {
                        Some((s.on_change?, s.value))
                    } else {
                        None
                    }
                });
                prop_assert_eq!(slider.is_some(), valid_dur.is_some());

                if let (Some((action, initial_value)), Some(dur)) = (slider, valid_dur) {
                    let expected_elapsed = elapsed
                        .filter(|v| v.is_finite() && *v >= 0.0)
                        .unwrap_or(0.0)
                        .min(dur);
                    let expected_pct = Percent::clamped((expected_elapsed / dur) as f32);
                    prop_assert_eq!(initial_value, expected_pct);

                    let mut current_dur = Some(dur);
                    let mut active_token: Option<u64> = None;

                    for ev in seq {
                        match ev {
                            StepEvent::Scrub(p, pct) => {
                                h.dispatch_ui(UiEvent::Change {
                                    action,
                                    value: pct,
                                    phase: p,
                                });
                                match p {
                                    DragPhase::Start | DragPhase::Move => {
                                        prop_assert_eq!(
                                            h.state(),
                                            &NowPlayingState::Scrubbing(pct)
                                        );
                                        observe_optional_cancel(&mut h, &mut active_token);
                                    }
                                    DragPhase::Cancel => {
                                        prop_assert_eq!(h.state(), &NowPlayingState::Idle);
                                        observe_optional_cancel(&mut h, &mut active_token);
                                    }
                                    DragPhase::Commit => match current_dur {
                                        Some(d) => {
                                            let target_secs = f64::from(pct.value()) * d;
                                            let target_ms = (target_secs * 1000.0).round() as u64;
                                            prop_assert_eq!(
                                                h.state(),
                                                &NowPlayingState::Seeking {
                                                    target: pct,
                                                    target_ms,
                                                }
                                            );
                                            let timers = h.active_timers();
                                            let &[(key, new_tok)] = timers.as_slice() else {
                                                prop_assert!(
                                                    false,
                                                    "expected 1 active timer, got {timers:?}"
                                                );
                                                return;
                                            };
                                            prop_assert_eq!(key, NowPlayingTimer::SeekSettle);
                                            let mut expected_fx = vec![HostEffect::NowPlayingSeek(
                                                NonNegF64::clamped(target_secs),
                                            )];
                                            if let Some(old_tok) = active_token.replace(new_tok) {
                                                expected_fx.push(HostEffect::TimerCancel(old_tok));
                                            }
                                            expected_fx.push(HostEffect::TimerSet {
                                                key: new_tok,
                                                delay: Millis::from_clamped(SEEK_SETTLE_MS),
                                            });
                                            h.observe(&expected_fx);

                                            prop_assert_eq!(
                                                assert_seeking_panel(&mut h, pct, d),
                                                Ok(())
                                            );
                                        }
                                        None => {
                                            prop_assert_eq!(h.state(), &NowPlayingState::Idle);
                                            observe_optional_cancel(&mut h, &mut active_token);
                                        }
                                    },
                                }
                            }
                            StepEvent::ClosePanel => {
                                h.try_send(Input::Surface(SurfaceEvent::Closed(Surface::Panel)))
                                    .expect("close panel");
                                prop_assert_eq!(h.state(), &NowPlayingState::Idle);
                                observe_optional_cancel(&mut h, &mut active_token);
                            }
                            StepEvent::TimerFired => {
                                if let Some(tok) = active_token.take() {
                                    h.try_fire_timer(tok).expect("fire timer");
                                    prop_assert_eq!(h.state(), &NowPlayingState::Idle);
                                    h.observe(&[]);
                                } else {
                                    h.try_fire_timer(999).expect("stale timer");
                                    h.observe(&[]);
                                }
                            }
                            StepEvent::Topic {
                                elapsed: next_el,
                                has_dur,
                            } => {
                                let next_dur = if has_dur { Some(dur) } else { None };
                                current_dur = next_dur;
                                let next_snap = NowPlayingSnapshot {
                                    title: snap.title.clone(),
                                    artist: snap.artist.clone(),
                                    album: snap.album.clone(),
                                    is_playing,
                                    duration: next_dur,
                                    elapsed: next_el,
                                    artwork: None,
                                };
                                let before = h.state().clone();
                                h.try_topic(TopicPayload::NowPlaying(Arc::new(next_snap)))
                                    .expect("topic");
                                match before {
                                    NowPlayingState::Idle => {
                                        prop_assert_eq!(h.state(), &NowPlayingState::Idle);
                                        h.observe(&[]);
                                    }
                                    NowPlayingState::Scrubbing(pct) => {
                                        let exp = if has_dur {
                                            NowPlayingState::Scrubbing(pct)
                                        } else {
                                            NowPlayingState::Idle
                                        };
                                        prop_assert_eq!(h.state(), &exp);
                                        h.observe(&[]);
                                    }
                                    NowPlayingState::Seeking { target, target_ms } => {
                                        let settled = !has_dur
                                            || next_el
                                                .filter(|el| el.is_finite() && *el >= 0.0)
                                                .is_some_and(|el| {
                                                    (el * 1000.0 - target_ms as f64).abs()
                                                        <= SEEK_SETTLE_TOLERANCE_MS
                                                });
                                        if settled {
                                            prop_assert_eq!(h.state(), &NowPlayingState::Idle);
                                            let tok = active_token.take().expect("active token");
                                            h.observe(&[HostEffect::TimerCancel(tok)]);
                                        } else {
                                            prop_assert_eq!(
                                                h.state(),
                                                &NowPlayingState::Seeking { target, target_ms }
                                            );
                                            h.observe(&[]);
                                            prop_assert_eq!(
                                                assert_seeking_panel(&mut h, target, dur),
                                                Ok(())
                                            );
                                        }
                                    }
                                }
                            }
                            StepEvent::Control(cmd) => {
                                let id = match cmd {
                                    MediaCommand::Previous => prev_id,
                                    MediaCommand::Next => next_id,
                                    MediaCommand::Toggle => toggle_id,
                                    MediaCommand::Play | MediaCommand::Pause => unreachable!(),
                                };
                                h.dispatch_ui(UiEvent::Press(id));
                                match cmd {
                                    MediaCommand::Previous | MediaCommand::Next => {
                                        prop_assert_eq!(h.state(), &NowPlayingState::Idle);
                                        let mut expected_fx =
                                            vec![HostEffect::NowPlayingControl(cmd)];
                                        if let Some(tok) = active_token.take() {
                                            expected_fx.push(HostEffect::TimerCancel(tok));
                                        }
                                        h.observe(&expected_fx);
                                    }
                                    MediaCommand::Toggle => {
                                        h.observe(&[HostEffect::NowPlayingControl(cmd)]);
                                    }
                                    MediaCommand::Play | MediaCommand::Pause => unreachable!(),
                                }
                            }
                        }
                        prop_assert!(h.check_invariants().is_ok());
                    }
                }
            },
        )
        .check();
    }

    #[tear_pbt::test]
    fn format_duration_handles_hostile_floats() {
        let secs_gen = gens::one_of([
            gens::constant(f64::NAN),
            gens::constant(-f64::NAN),
            gens::constant(f64::INFINITY),
            gens::constant(f64::NEG_INFINITY),
            gens::constant(-0.0),
            gens::constant(0.0),
            gens::constant(-f64::MIN_POSITIVE),
            gens::constant(f64::MIN_POSITIVE),
            gens::constant(59.9),
            gens::constant(60.0),
            gens::constant(3599.0),
            gens::constant(3600.0),
            gens::constant(359_999.0),
            gens::constant(360_000.0),
            gens::constant(f64::MIN),
            gens::constant(f64::MAX),
            gens::u64_range(0..=3_601_000).map(|n| n as f64 / 10.0),
            gens::u64_range(0..=u64::MAX).map(f64::from_bits),
        ]);
        property(secs_gen, |_cx, secs| {
            let formatted = format_duration(secs);
            prop_assert!(!formatted.is_empty());
            prop_assert!(formatted.chars().all(|c| c.is_ascii_digit() || c == ':'));

            let parts: Vec<&str> = formatted.split(':').collect();
            let (hours, minutes, seconds) = match parts.as_slice() {
                [m_str, s_str] => {
                    let m: u64 = m_str.parse().expect("minutes");
                    let s: u64 = s_str.parse().expect("seconds");
                    prop_assert_eq!(*m_str, m.to_string());
                    prop_assert_eq!(*s_str, format!("{s:02}"));
                    prop_assert!(m < 60 && s < 60);
                    (0, m, s)
                }
                [h_str, m_str, s_str] => {
                    let h: u64 = h_str.parse().expect("hours");
                    let m: u64 = m_str.parse().expect("minutes");
                    let s: u64 = s_str.parse().expect("seconds");
                    prop_assert_eq!(*h_str, h.to_string());
                    prop_assert_eq!(*m_str, format!("{m:02}"));
                    prop_assert_eq!(*s_str, format!("{s:02}"));
                    prop_assert!((1..=99).contains(&h) && m < 60 && s < 60);
                    (h, m, s)
                }
                _ => {
                    prop_assert!(false, "unexpected format: {formatted}");
                    return;
                }
            };

            let total = hours * 3600 + minutes * 60 + seconds;
            prop_assert!(total <= 359_999);
            if !secs.is_finite() || secs <= 0.0 {
                prop_assert_eq!(formatted, "0:00");
            } else if secs >= 359_999.0 {
                prop_assert_eq!(formatted, "99:59:59");
            } else {
                let total_f = total as f64;
                prop_assert!(secs - 1.0 < total_f && total_f <= secs);
            }
        })
        .check();
    }
}
