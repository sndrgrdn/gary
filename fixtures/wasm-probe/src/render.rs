use gary_plugin_sdk::{
    Align, BarPill, BatterySnapshot, BluetoothRadioState, FocusMode, FocusSnapshot, Icon,
    IconButton, Label, ListRow, Percent, ProgressTrack, Segmented, Slider, Stack, Switch, Symbol,
    Tone, Topics, Ui, Weight, WifiRadioState,
};

use crate::{
    OsdKind, OsdState, ProbeEvent, ProbeState, awake_mode_to_index, effective_brightness,
    effective_volume,
};

fn bar_icon(muted: bool, volume: Percent) -> Icon {
    if muted || volume.value() <= 0.005 {
        Icon::SpeakerSlash
    } else if volume.value() < 0.34 {
        Icon::SpeakerWave1
    } else if volume.value() < 0.67 {
        Icon::SpeakerWave2
    } else {
        Icon::SpeakerWave3
    }
}

fn summary_subtitle(state: &ProbeState, topics: &Topics) -> String {
    let battery_text = match topics.battery {
        Some(BatterySnapshot::Present(cell)) => cell.percent.pct(),
        Some(BatterySnapshot::Absent) | None => "AC".to_owned(),
    };
    let focus_text = match &topics.focus {
        Some(FocusSnapshot::Available(FocusMode::Active(name))) => name.clone(),
        Some(FocusSnapshot::Available(FocusMode::Inactive))
        | Some(FocusSnapshot::Unavailable)
        | None => "Idle".to_owned(),
    };
    format!("{battery_text} · {focus_text} · err {}", state.error_count)
}

pub(crate) fn render_bar(state: &ProbeState, topics: &Topics, ui: &mut Ui<ProbeEvent>) {
    let (volume, muted) = effective_volume(state, topics);
    let clock_text = topics
        .clock
        .as_ref()
        .map_or("--:--", |c| c.formatted.as_str());
    ui.bar_pill(
        BarPill::new("Probe")
            .active(state.main_open)
            .gap(6.0)
            .px(8.0)
            .on_press(ProbeEvent::BarPress)
            .on_middle_press(ProbeEvent::BarMiddlePress)
            .on_scroll(ProbeEvent::BarScroll),
        |ui| {
            ui.symbol(
                Symbol::new(bar_icon(muted, volume))
                    .size(13.0)
                    .tone(if muted { Tone::FgMuted } else { Tone::Fg }),
            );
            ui.label(
                Label::new(clock_text)
                    .size(12.0)
                    .weight(Weight::Medium)
                    .tone(Tone::Fg)
                    .tabular(),
            );
        },
    );
}

pub(crate) fn render_osd(state: &ProbeState, topics: &Topics, ui: &mut Ui<ProbeEvent>) {
    let (kind, level, muted) = match state.osd {
        OsdState::Visible {
            kind, level, muted, ..
        } => (kind, level, muted),
        OsdState::Hidden => {
            let (vol, is_muted) = effective_volume(state, topics);
            (OsdKind::Volume, vol, is_muted)
        }
    };
    let icon = match kind {
        OsdKind::Volume => bar_icon(muted, level),
        OsdKind::Brightness => {
            if level.value() < 0.5 {
                Icon::SunMin
            } else {
                Icon::SunMax
            }
        }
    };
    let readout = if muted {
        "Muted".to_owned()
    } else {
        level.pct()
    };
    ui.osd_pill(220.0, |ui| {
        ui.row(Stack::gap(8.0).align(Align::Center), |ui| {
            ui.icon(icon, 16.0, if muted { Tone::FgMuted } else { Tone::Fg });
            ui.progress_track(
                ProgressTrack::new(if muted { Percent::ZERO } else { level })
                    .width(120.0)
                    .muted(muted)
                    .tone(Tone::Accent),
            );
            ui.spacer();
            ui.label(
                Label::new(readout)
                    .size(11.0)
                    .tone(Tone::FgSecondary)
                    .align(Align::End)
                    .width(36.0)
                    .tabular(),
            );
        });
    });
}

pub(crate) fn render_main(state: &ProbeState, topics: &Topics, ui: &mut Ui<ProbeEvent>) {
    let (volume, muted) = effective_volume(state, topics);
    let brightness = effective_brightness(state, topics);
    let track_title = topics
        .now_playing
        .as_ref()
        .and_then(|opt| opt.as_ref())
        .map_or("Nothing Playing", |t| t.title.as_str());
    let track_playing = topics
        .now_playing
        .as_ref()
        .and_then(|opt| opt.as_ref())
        .is_some_and(|t| t.playing);
    let wifi_meta = match topics.wifi.as_ref().map(|w| &w.radio) {
        Some(WifiRadioState::Connected(conn)) => {
            conn.ssid.clone().unwrap_or_else(|| "Connected".to_owned())
        }
        Some(WifiRadioState::Disconnected) => "Disconnected".to_owned(),
        Some(WifiRadioState::Off) => "Off".to_owned(),
        Some(WifiRadioState::Unavailable) | None => {
            format!("{} scanned", state.wifi_networks.len())
        }
    };
    let bt_meta = match topics.bluetooth.as_ref().map(|b| &b.radio) {
        Some(BluetoothRadioState::On(powered)) => format!("{} paired", powered.devices.len()),
        Some(BluetoothRadioState::Off) => "Off".to_owned(),
        Some(BluetoothRadioState::Unavailable) | None => "Unavailable".to_owned(),
    };
    let airplay_meta = format!("{} targets", state.airplay_targets.len());

    ui.popover(320.0, |ui| {
        ui.panel_header_subtitle("Probe", summary_subtitle(state, topics));
        ui.hairline();
        ui.section_label("Controls");
        ui.slider(
            Slider::new(volume, "Output Volume")
                .tone(Tone::Accent)
                .on_drag(ProbeEvent::DragVolume),
        );
        ui.slider(
            Slider::new(brightness, "Display Brightness")
                .tone(Tone::Good)
                .on_drag(ProbeEvent::DragBrightness),
        );
        ui.toggle_switch(
            Switch::new(state.radio_enabled, "Radio Power").on_toggle(ProbeEvent::ToggleRadio),
        );
        ui.segmented(
            Segmented::new(
                ["Off", "System", "Display"],
                awake_mode_to_index(state.awake_mode),
            )
            .on_select(ProbeEvent::SelectAwake),
        );

        ui.hairline();
        ui.row(Stack::gap(8.0).align(Align::Center), |ui| {
            ui.now_playing_artwork(40.0, Some(6.0));
            ui.col(Stack::gap(2.0), |ui| {
                ui.label(
                    Label::new(track_title)
                        .size(12.0)
                        .weight(Weight::Semibold)
                        .tone(Tone::Fg)
                        .max_width(140.0)
                        .truncate(),
                );
                ui.muted_value(if track_playing { "Playing" } else { "Paused" });
            });
            ui.spacer();
            ui.icon_button(
                IconButton::new(Icon::Backward, "Previous Track")
                    .size(26.0)
                    .icon_size(12.0)
                    .on_press(ProbeEvent::PrevTrack),
            );
            ui.icon_button(
                IconButton::new(
                    if track_playing {
                        Icon::Pause
                    } else {
                        Icon::Play
                    },
                    "Play Toggle",
                )
                .active(track_playing)
                .tone(Tone::Accent)
                .size(28.0)
                .icon_size(14.0)
                .round(true)
                .on_press(ProbeEvent::PlayToggle),
            );
            ui.icon_button(
                IconButton::new(Icon::Forward, "Next Track")
                    .size(26.0)
                    .icon_size(12.0)
                    .on_press(ProbeEvent::NextTrack),
            );
        });

        ui.hairline();
        ui.section_label("Actions");
        ui.scroll_col(4.0, 220.0, |ui| {
            ui.list_row_with(
                ListRow::new("Audio Output")
                    .icon(Icon::AirplayAudio)
                    .icon_tone(Tone::Accent)
                    .meta(airplay_meta)
                    .selected(!muted)
                    .on_press(ProbeEvent::AudioDeviceAndAirplay),
                |ui| {
                    ui.icon(Icon::Checkmark, 12.0, Tone::Good);
                },
            );
            ui.list_row(
                ListRow::new("Audio Mute")
                    .icon(bar_icon(muted, volume))
                    .meta(if muted { "Muted" } else { "Active" })
                    .selected(muted)
                    .on_press(ProbeEvent::AudioToggleMute),
            );
            ui.list_row(
                ListRow::new("Bluetooth Connect")
                    .icon(Icon::BluetoothWave)
                    .meta(bt_meta)
                    .on_press(ProbeEvent::BluetoothConnect),
            );
            ui.list_row(
                ListRow::new("Bluetooth Disconnect")
                    .icon(Icon::AntennaSlash)
                    .on_press(ProbeEvent::BluetoothDisconnect),
            );
            ui.list_row(
                ListRow::new("Wi-Fi Scan & Join")
                    .icon(Icon::Wifi)
                    .meta(wifi_meta)
                    .on_press(ProbeEvent::WifiScanAndJoin),
            );
            ui.list_row(
                ListRow::new("Wi-Fi Forget")
                    .icon(Icon::WifiSlash)
                    .on_press(ProbeEvent::WifiForget),
            );
            ui.list_row(
                ListRow::new("Power Action")
                    .icon(Icon::Power)
                    .icon_tone(Tone::Warn)
                    .on_press(ProbeEvent::PowerExecute),
            );
            ui.list_row(
                ListRow::new("Surface & Timer")
                    .icon(Icon::Clock)
                    .on_press(ProbeEvent::SurfaceAndTimer),
            );
            ui.list_row(
                ListRow::new("Hide Surfaces")
                    .icon(Icon::Lock)
                    .on_press(ProbeEvent::HideSurfaces),
            );
            let empty_msg = state
                .last_error
                .as_deref()
                .unwrap_or("Ready to probe capabilities");
            ui.empty_state_with_action(
                Icon::Refresh,
                empty_msg,
                "Refresh All",
                ProbeEvent::RefreshAll,
            );
        });
    });
}
