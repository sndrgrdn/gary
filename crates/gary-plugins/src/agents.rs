//! Built-in `gary.agents` plugin: monochrome icon-only menu bar item and quota limits panel.

use gary_plugin_sdk::{
    AgentProblemKind, AgentProviderId, AgentProviderSnapshot, AgentWindow, AgentsSnapshot, Align,
    CapabilityName, ClockSnapshot, Effect, GaryPlugin, Icon, IconButton, Input, InvariantViolation,
    Justify, Label, MenuBarItem, Never, Percent, PluginPresence, ProgressTrack, Stack, Surface,
    SurfaceEvent, Switch, Symbol, Tone, TopicCapability, Topics, Ui, Weight,
};

const AGENTS_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::Agents) {
    Some(cap) => cap,
    None => panic!("agents publishes a topic"),
};

const CLOCK_TOPIC: TopicCapability = match TopicCapability::try_new(CapabilityName::Clock) {
    Some(cap) => cap,
    None => panic!("clock publishes a topic"),
};

const PANEL_WIDTH: f32 = 332.0;
const LABEL_WIDTH: f32 = 60.0;
const TRACK_WIDTH: f32 = 128.0;
const PCT_WIDTH: f32 = 36.0;
const RESET_WIDTH: f32 = 56.0;

/// Active view inside the `gary.agents` panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AgentsView {
    #[default]
    Usage,
    Choose,
}

/// Explicit state machine for [`AgentsPlugin`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AgentsState {
    pub view: AgentsView,
}

/// UI actions emitted by [`AgentsPlugin`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentsEvent {
    TogglePanel,
    ToggleChoose,
    Refresh,
    ToggleProvider(AgentProviderId),
}

/// Monochrome icon-only menu bar item and Tinted Glass quota panel for AI coding agents.
pub struct AgentsPlugin;

impl GaryPlugin for AgentsPlugin {
    type State = AgentsState;
    type Event = AgentsEvent;
    type Timer = Never;

    const ID: &'static str = "gary.agents";
    const NAME: &'static str = "Agents";
    const CAPABILITIES: &'static [CapabilityName] = &[CapabilityName::Agents];
    const SUBSCRIBES: &'static [TopicCapability] = &[AGENTS_TOPIC, CLOCK_TOPIC];
    const PRESENCE: PluginPresence = PluginPresence::MenuBarItemWithPanel;

    fn init() -> (Self::State, Vec<Effect<Self::Timer>>) {
        (AgentsState::default(), Vec::new())
    }

    fn check_invariants(_state: &Self::State) -> Result<(), InvariantViolation> {
        Ok(())
    }

    fn step(
        state: Self::State,
        input: Input<Self::Event, Self::Timer>,
        topics: &Topics,
    ) -> (Self::State, Vec<Effect<Self::Timer>>) {
        match input {
            Input::Action(AgentsEvent::TogglePanel) => {
                (state, vec![Effect::SurfaceToggle(Surface::Panel)])
            }
            Input::Action(AgentsEvent::ToggleChoose) => {
                let next_view = match state.view {
                    AgentsView::Usage => AgentsView::Choose,
                    AgentsView::Choose => AgentsView::Usage,
                };
                (AgentsState { view: next_view }, Vec::new())
            }
            Input::Action(AgentsEvent::Refresh) => {
                (state, vec![Effect::AgentsRefresh { force: true }])
            }
            Input::Action(AgentsEvent::ToggleProvider(provider)) => {
                let current_enabled = topics
                    .agents
                    .as_deref()
                    .and_then(|s| s.providers.iter().find(|p| p.id == provider))
                    .is_none_or(|p| p.enabled);
                (
                    state,
                    vec![Effect::AgentsSetEnabled {
                        provider,
                        enabled: !current_enabled,
                    }],
                )
            }
            Input::Surface(SurfaceEvent::Closed(Surface::Panel)) => {
                (AgentsState::default(), Vec::new())
            }
            Input::Surface(
                SurfaceEvent::Opened(_) | SurfaceEvent::Closed(Surface::MenuBarItem | Surface::Osd),
            )
            | Input::Topic(_)
            | Input::AsyncCompleted { .. }
            | Input::MediaKey(_) => (state, Vec::new()),
            Input::TimerFired(timer) => match timer {},
        }
    }

    fn render(state: &Self::State, surface: Surface, topics: &Topics, ui: &mut Ui<Self::Event>) {
        match surface {
            Surface::MenuBarItem => {
                ui.menu_bar_item(
                    MenuBarItem::new("Agents").on_press(AgentsEvent::TogglePanel),
                    |ui| {
                        ui.symbol(
                            Symbol::new(bar_gauge_icon(topics.agents.as_deref()))
                                .size(14.0)
                                .tone(Tone::Fg),
                        );
                    },
                );
            }
            Surface::Panel => {
                ui.panel(PANEL_WIDTH, |ui| {
                    let choosing = state.view == AgentsView::Choose;
                    let snap = topics.agents.as_deref();
                    let caption = build_caption(state.view, snap, topics.clock.as_ref());
                    ui.col(Stack::gap(2.0), |ui| {
                        ui.panel_header_with("Agents", |ui| {
                            ui.row(Stack::gap(4.0).align(Align::Center), |ui| {
                                ui.icon_button(
                                    IconButton::new(Icon::SlidersHorizontal, "Choose agents")
                                        .size(20.0)
                                        .icon_size(12.5)
                                        .active(choosing)
                                        .on_press(AgentsEvent::ToggleChoose),
                                );
                                ui.icon_button(
                                    IconButton::new(Icon::Refresh, "Refresh")
                                        .size(20.0)
                                        .icon_size(12.5)
                                        .on_press(AgentsEvent::Refresh),
                                );
                            });
                        });
                        ui.label(Label::new(caption).size(11.0).tone(Tone::FgMuted).tabular());
                    });

                    let Some(snap) = snap else {
                        ui.empty_state(Icon::Gauge0, "Checking agent limits...");
                        return;
                    };

                    if choosing {
                        ui.hairline();
                        render_choose_list(ui, snap);
                        return;
                    }

                    let enabled: Vec<&AgentProviderSnapshot> =
                        snap.providers.iter().filter(|p| p.enabled).collect();
                    if enabled.is_empty() {
                        ui.hairline();
                        ui.empty_state(Icon::Gauge0, "No agents enabled");
                        return;
                    }

                    let now_unix = topics
                        .clock
                        .as_ref()
                        .map_or(snap.checked_at_unix, |c| c.unix);
                    for provider in enabled {
                        ui.hairline();
                        render_provider_section(ui, provider, now_unix);
                    }
                });
            }
            Surface::Osd => {}
        }
    }
}

fn build_caption(
    view: AgentsView,
    snap: Option<&AgentsSnapshot>,
    clock: Option<&ClockSnapshot>,
) -> String {
    if view == AgentsView::Choose {
        return "Choose which agents to track".to_owned();
    }
    let Some(snap) = snap else {
        return "Checking...".to_owned();
    };
    let latest = snap
        .providers
        .iter()
        .filter(|p| p.enabled)
        .filter_map(|p| p.fetched_at_unix)
        .max()
        .unwrap_or(0);
    if latest <= 0 {
        return "Checking...".to_owned();
    }
    let offset = clock.map_or(0, |c| c.utc_offset_secs);
    let local = latest.saturating_add(i64::from(offset));
    let tod = local.rem_euclid(86_400);
    format!("Updated {:02}:{:02}", tod / 3_600, (tod % 3_600) / 60)
}

fn render_choose_list(ui: &mut Ui<AgentsEvent>, snap: &AgentsSnapshot) {
    ui.col(Stack::gap(6.0), |ui| {
        for id in AgentProviderId::ALL {
            let checked = snap
                .providers
                .iter()
                .find(|p| p.id == id)
                .is_none_or(|p| p.enabled);
            ui.row(
                Stack::gap(8.0)
                    .align(Align::Center)
                    .justify(Justify::Between),
                |ui| {
                    ui.label(
                        Label::new(id.display_name())
                            .size(12.5)
                            .weight(Weight::Medium)
                            .tone(if checked { Tone::Fg } else { Tone::FgMuted }),
                    );
                    ui.toggle_switch(
                        Switch::new(checked, id.display_name())
                            .on_toggle(move |_| AgentsEvent::ToggleProvider(id)),
                    );
                },
            );
        }
    });
}

fn render_provider_section(
    ui: &mut Ui<AgentsEvent>,
    provider: &AgentProviderSnapshot,
    now_unix: i64,
) {
    ui.col(Stack::gap(6.0), |ui| {
        ui.row(
            Stack::gap(8.0)
                .align(Align::Center)
                .justify(Justify::Between),
            |ui| {
                ui.label(
                    Label::new(provider.id.display_name())
                        .size(12.5)
                        .weight(Weight::Semibold)
                        .tone(Tone::Fg),
                );
                if let Some(plan) = provider.plan.as_deref() {
                    ui.label(Label::new(plan).size(11.0).tone(Tone::FgMuted));
                }
            },
        );
        if let Some(prob) = provider.problem.as_ref() {
            let (msg, tone) = match prob.kind {
                AgentProblemKind::SignedOut => ("Sign-in required", Tone::Warn),
                AgentProblemKind::RateLimited | AgentProblemKind::Unavailable => {
                    (prob.message.as_str(), Tone::FgMuted)
                }
            };
            ui.label(Label::new(msg).size(11.0).tone(tone));
        }
        if provider.windows.is_empty() && provider.problem.is_none() {
            let empty_msg = if provider.fetched_at_unix.is_none() {
                "Checking..."
            } else {
                "No limits reported"
            };
            ui.label(Label::new(empty_msg).size(11.0).tone(Tone::FgMuted));
        }
        for win in &provider.windows {
            render_window_row(ui, win, now_unix);
        }
    });
}

fn render_window_row(ui: &mut Ui<AgentsEvent>, win: &AgentWindow, now_unix: i64) {
    let clamped_pct = if win.used_percent.is_finite() {
        win.used_percent.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let ratio = Percent::clamped(clamped_pct / 100.0);
    let mut track = ProgressTrack::new(ratio).width(TRACK_WIDTH).tone(Tone::Fg);
    if let Some(expected) = expected_pace(win, now_unix) {
        track = track.marker(expected);
    }
    let pct_label = format!("{}%", clamped_pct.round() as u32);
    let reset_label = format_reset_countdown(win.resets_at_unix, now_unix);

    ui.row(Stack::gap(8.0).align(Align::Center), |ui| {
        ui.label(
            Label::new(&win.label)
                .size(12.0)
                .tone(Tone::FgSecondary)
                .width(LABEL_WIDTH),
        );
        ui.progress_track(track);
        ui.label(
            Label::new(pct_label)
                .size(11.5)
                .tabular()
                .tone(Tone::Fg)
                .width(PCT_WIDTH)
                .align(Align::End),
        );
        ui.label(
            Label::new(reset_label)
                .size(11.0)
                .tabular()
                .tone(Tone::FgMuted)
                .width(RESET_WIDTH)
                .align(Align::End),
        );
    });
}

/// Selects the monochrome menu bar gauge icon matching the highest finite usage among enabled providers.
#[must_use]
pub fn bar_gauge_icon(snap: Option<&AgentsSnapshot>) -> Icon {
    let Some(snap) = snap else {
        return Icon::Gauge0;
    };
    let peak = snap
        .providers
        .iter()
        .filter(|p| p.enabled)
        .flat_map(|p| &p.windows)
        .map(|w| w.used_percent)
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.0, 100.0))
        .fold(None, |acc: Option<f32>, v| {
            Some(acc.map_or(v, |m| m.max(v)))
        });
    let Some(pct) = peak else {
        return Icon::Gauge0;
    };
    if pct < 16.5 {
        Icon::Gauge0
    } else if pct < 41.5 {
        Icon::Gauge33
    } else if pct < 58.5 {
        Icon::Gauge50
    } else if pct < 83.5 {
        Icon::Gauge67
    } else {
        Icon::Gauge100
    }
}

/// Computes the expected even-pace fraction (`0.0..=1.0`) elapsed in `win`.
#[must_use]
pub fn expected_pace(win: &AgentWindow, now_unix: i64) -> Option<Percent> {
    let resets_at = win.resets_at_unix?;
    let period = win.period_secs?;
    if period <= 0 || now_unix <= 0 {
        return None;
    }
    let remaining = resets_at.saturating_sub(now_unix);
    if remaining <= 0 || remaining >= period {
        return None;
    }
    let elapsed = (period - remaining) as f32 / period as f32;
    Some(Percent::clamped(elapsed))
}

/// Formats remaining time until `resets_at_unix` concisely (e.g. `"2d 22h"`, `"3h 4m"`, `"45m"`).
#[must_use]
pub fn format_reset_countdown(resets_at_unix: Option<i64>, now_unix: i64) -> String {
    let Some(resets_at) = resets_at_unix else {
        return "--".to_owned();
    };
    let rem = resets_at.saturating_sub(now_unix);
    if rem <= 0 {
        return "now".to_owned();
    }
    let total_mins = (rem + 59) / 60;
    let days = total_mins / (24 * 60);
    let hours = (total_mins % (24 * 60)) / 60;
    let mins = total_mins % 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gary_plugin_sdk::testing::Harness;
    use gary_plugin_sdk::{HostEffect, TopicPayload, UiEvent, UiNode};
    use tear_pbt::prelude::*;

    use super::*;

    fn high_usage_snapshot(now: i64) -> AgentsSnapshot {
        AgentsSnapshot {
            checked_at_unix: now,
            providers: vec![
                AgentProviderSnapshot {
                    id: AgentProviderId::Antigravity,
                    enabled: true,
                    plan: None,
                    windows: vec![
                        AgentWindow {
                            label: "Session".to_owned(),
                            used_percent: 99.0,
                            resets_at_unix: Some(now + 3_600),
                            period_secs: Some(18_000),
                        },
                        AgentWindow {
                            label: "Weekly".to_owned(),
                            used_percent: 50.0,
                            resets_at_unix: Some(now + 2 * 86_400 + 22 * 3_600),
                            period_secs: Some(7 * 86_400),
                        },
                    ],
                    fetched_at_unix: Some(now),
                    problem: None,
                },
                AgentProviderSnapshot {
                    id: AgentProviderId::Codex,
                    enabled: true,
                    plan: Some("Free".to_owned()),
                    windows: vec![AgentWindow {
                        label: "Monthly".to_owned(),
                        used_percent: 1.0,
                        resets_at_unix: Some(now + 10 * 86_400),
                        period_secs: Some(30 * 86_400),
                    }],
                    fetched_at_unix: Some(now),
                    problem: None,
                },
            ],
        }
    }

    #[tear_pbt::test]
    fn bar_stays_monochrome_icon_only_and_panel_transitions_work() {
        property(gens::constant(()), |_cx, ()| {
            let now = 1_797_959_000i64;
            let mut h = Harness::<AgentsPlugin>::new();
            h.try_topic(TopicPayload::Agents(Arc::new(high_usage_snapshot(now))))
                .expect("agents topic");

            // Bar renders icon only, never red/bad, even at 99% used.
            let bar = h.render(Surface::MenuBarItem).expect("bar");
            let has_label = bar
                .find_map(&mut |n| matches!(n, UiNode::Label(_)).then_some(true))
                .unwrap_or(false);
            prop_assert!(!has_label);
            let sym_tone = bar.find_map(&mut |n| {
                if let UiNode::Symbol(s) = n {
                    Some((s.icon, s.tone))
                } else {
                    None
                }
            });
            prop_assert_eq!(sym_tone, Some((Icon::Gauge100, Some(Tone::Fg))));

            // Toggle Choose view and switch a provider.
            let panel = h.render(Surface::Panel).expect("panel");
            let choose_btn = panel
                .find_map(&mut |n| {
                    if let UiNode::IconButton(b) = n
                        && b.label == "Choose agents"
                    {
                        b.on_press
                    } else {
                        None
                    }
                })
                .expect("choose btn");
            h.dispatch_ui(UiEvent::Press(choose_btn));
            h.observe(&[]);
            prop_assert_eq!(h.state().view, AgentsView::Choose);

            let choose_panel = h.render(Surface::Panel).expect("choose panel");
            let toggle_action = choose_panel
                .find_map(&mut |n| {
                    if let UiNode::ToggleSwitch(s) = n
                        && s.label == "Codex"
                    {
                        s.on_toggle
                    } else {
                        None
                    }
                })
                .expect("codex toggle");
            h.dispatch_ui(UiEvent::Toggle {
                action: toggle_action,
                checked: false,
            });
            h.observe(&[HostEffect::AgentsSetEnabled {
                provider: AgentProviderId::Codex,
                enabled: false,
            }]);

            // Refresh triggers forced refresh.
            let refresh_btn = choose_panel
                .find_map(&mut |n| {
                    if let UiNode::IconButton(b) = n
                        && b.label == "Refresh"
                    {
                        b.on_press
                    } else {
                        None
                    }
                })
                .expect("refresh btn");
            h.dispatch_ui(UiEvent::Press(refresh_btn));
            h.observe(&[HostEffect::AgentsRefresh { force: true }]);

            // Closing panel resets view back to Usage.
            h.try_surface(SurfaceEvent::Closed(Surface::Panel))
                .expect("close");
            prop_assert_eq!(h.state().view, AgentsView::Usage);

            // Countdown & pace math.
            prop_assert_eq!(format_reset_countdown(None, now), "--");
            prop_assert_eq!(format_reset_countdown(Some(now - 5), now), "now");
            prop_assert_eq!(format_reset_countdown(Some(now + 2_700), now), "45m");
            prop_assert_eq!(
                format_reset_countdown(Some(now + 3 * 3_600 + 4 * 60), now),
                "3h 4m"
            );
            prop_assert_eq!(
                format_reset_countdown(Some(now + 2 * 86_400 + 22 * 3_600), now),
                "2d 22h"
            );
            let half = AgentWindow {
                label: "Weekly".to_owned(),
                used_percent: 60.0,
                resets_at_unix: Some(now + 50),
                period_secs: Some(100),
            };
            prop_assert_eq!(expected_pace(&half, now), Some(Percent::clamped(0.5)));

            // Bar gauge icon quantization and filtering.
            prop_assert_eq!(bar_gauge_icon(None), Icon::Gauge0);
            let empty_snap = AgentsSnapshot {
                checked_at_unix: now,
                providers: Vec::new(),
            };
            prop_assert_eq!(bar_gauge_icon(Some(&empty_snap)), Icon::Gauge0);
            let disabled_high = AgentsSnapshot {
                checked_at_unix: now,
                providers: vec![AgentProviderSnapshot {
                    id: AgentProviderId::Codex,
                    enabled: false,
                    plan: None,
                    windows: vec![AgentWindow {
                        label: "Monthly".to_owned(),
                        used_percent: 98.0,
                        resets_at_unix: None,
                        period_secs: None,
                    }],
                    fetched_at_unix: Some(now),
                    problem: None,
                }],
            };
            prop_assert_eq!(bar_gauge_icon(Some(&disabled_high)), Icon::Gauge0);
            for (pct, expected_icon) in [
                (0.0, Icon::Gauge0),
                (16.4, Icon::Gauge0),
                (16.5, Icon::Gauge33),
                (41.4, Icon::Gauge33),
                (41.5, Icon::Gauge50),
                (58.4, Icon::Gauge50),
                (58.5, Icon::Gauge67),
                (83.4, Icon::Gauge67),
                (83.5, Icon::Gauge100),
                (100.0, Icon::Gauge100),
                (f32::NAN, Icon::Gauge0),
            ] {
                let s = AgentsSnapshot {
                    checked_at_unix: now,
                    providers: vec![AgentProviderSnapshot {
                        id: AgentProviderId::Grok,
                        enabled: true,
                        plan: None,
                        windows: vec![AgentWindow {
                            label: "Weekly".to_owned(),
                            used_percent: pct,
                            resets_at_unix: None,
                            period_secs: None,
                        }],
                        fetched_at_unix: Some(now),
                        problem: None,
                    }],
                };
                prop_assert_eq!(bar_gauge_icon(Some(&s)), expected_icon);
            }
        })
        .check();
    }
}
