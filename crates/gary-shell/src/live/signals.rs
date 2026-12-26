//! Driver signal translation and per-tick event draining for the live Rune host.

use gary_config::Theme;
use gary_core::Event;
use gary_protocol::ProcessExit;
use gary_types::{DisplayId, Instant, MediaKeyEvent, PluginId, WallTime};

use super::LiveAppState;
use crate::driver::{DirtyOverlays, OverlayCommand, ShellDriver};

/// Background events sent to the live Rune UI thread.
pub(super) enum BackgroundSignal {
    PointerNearTop {
        display_id: DisplayId,
        near_top: bool,
    },
    OutsidePress,
    DesktopClick {
        x: f64,
        y: f64,
    },
    SurfaceKey {
        plugin: PluginId,
        key: String,
    },
    MediaKey(MediaKeyEvent),
    DaemonAction(String),
    DaemonTheme(Box<Theme>),
}

/// Snapshot of state mutations drained on one live polling tick.
pub(super) struct LiveTick {
    pub(super) changed: bool,
    pub(super) cmds: Vec<OverlayCommand>,
    pub(super) flags: DirtyOverlays,
    pub(super) exited: Option<ProcessExit>,
    pub(super) next_wake: Option<Instant>,
    pub(super) mounted: bool,
}

fn run_tick_phases<T>(
    ctx: &mut T,
    drain_ipc: impl FnOnce(&mut T) -> usize,
    fire_timers: impl FnOnce(&mut T) -> usize,
    tick_feeds: impl FnOnce(&mut T) -> usize,
    flush_plugin_events: impl FnOnce(&mut T) -> bool,
) -> bool {
    let ipc_changed = drain_ipc(ctx) > 0;
    let timer_changed = fire_timers(ctx) > 0;
    let feed_changed = tick_feeds(ctx) > 0;
    let plugin_changed = flush_plugin_events(ctx);
    ipc_changed || timer_changed || feed_changed || plugin_changed
}

pub(super) fn drain_live_tick(state: &LiveAppState, now: Instant, wall: WallTime) -> LiveTick {
    let mut drv = state.driver.borrow_mut();
    let changed = run_tick_phases(
        &mut *drv,
        |d| d.drain_ipc(&state.inbox, now, wall),
        |d| d.fire_due_timers(now, wall),
        |d| d.tick_feeds(now, wall),
        |d| d.flush_plugin_events(now, wall),
    );
    LiveTick {
        changed,
        cmds: drv.drain_overlay_commands(),
        flags: drv.take_dirty_overlays(),
        exited: drv.exited(),
        next_wake: drv.next_wake_deadline(),
        mounted: drv.has_any_surface_mounted(),
    }
}

pub(super) fn handle_driver_signal(
    drv: &mut ShellDriver,
    sig: BackgroundSignal,
    now: Instant,
    wall: WallTime,
) -> bool {
    match sig {
        BackgroundSignal::PointerNearTop {
            display_id,
            near_top,
        } => {
            let ev = if near_top {
                Event::TopEdgeEntered {
                    display: display_id,
                    native_menu_bar_shown: true,
                }
            } else {
                Event::MenuBarRevealSampled {
                    display: display_id,
                    pointer_in_band: false,
                    native_menu_bar_revealed: false,
                }
            };
            drv.dispatch(now, wall, ev);
            true
        }
        BackgroundSignal::OutsidePress => {
            drv.dismiss_open_surfaces(now, wall);
            true
        }
        BackgroundSignal::DesktopClick { x, y } => drv.handle_desktop_click(now, wall, x, y),
        BackgroundSignal::SurfaceKey { plugin, key } => {
            if key == "escape" {
                drv.dismiss_open_surfaces(now, wall);
            }
            drv.flush_plugin_events(now, wall);
            drv.mark_plugin_dirty(&plugin);
            true
        }
        BackgroundSignal::MediaKey(ev) => {
            if drv
                .shell()
                .input_gates()
                .media_key_targets(ev.key)
                .is_empty()
            {
                return false;
            }
            drv.dispatch(
                now,
                wall,
                Event::MediaKeyPressed {
                    key: ev.key,
                    down: ev.down,
                    repeat: ev.is_repeat,
                    modifiers: ev.modifiers,
                },
            );
            true
        }
        BackgroundSignal::DaemonAction(action) => dispatch_daemon_action(drv, &action, now, wall),
        BackgroundSignal::DaemonTheme(theme) => {
            drv.apply_theme(*theme, now, wall);
            true
        }
    }
}

fn dispatch_daemon_action(
    drv: &mut ShellDriver,
    action: &str,
    now: Instant,
    wall: WallTime,
) -> bool {
    let trimmed = action.trim();
    let req = if trimmed == "reload-config" {
        gary_protocol::Request::ReloadConfig
    } else if trimmed == "quit" {
        gary_protocol::Request::Quit
    } else if let Some(rest) = trimmed.strip_prefix("toggle:") {
        let Ok(target) = gary_types::SurfaceAddress::parse(rest) else {
            return false;
        };
        gary_protocol::Request::Toggle { target }
    } else if let Some(rest) = trimmed.strip_prefix("summon:") {
        let Ok(target) = gary_types::SurfaceAddress::parse(rest) else {
            return false;
        };
        gary_protocol::Request::Summon { target }
    } else if let Some(rest) = trimmed.strip_prefix("hide:") {
        let Ok(target) = gary_types::SurfaceAddress::parse(rest) else {
            return false;
        };
        gary_protocol::Request::Hide { target }
    } else {
        return false;
    };
    if let Ok(line) = req.encode_line() {
        let _ = drv.handle_ipc_line(now, wall, &line);
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::run_tick_phases;

    #[tear_pbt::test]
    fn tick_phases_always_flush_plugin_events_without_short_circuiting() {
        property(
            gens::tuple((
                gens::usize_range(0..=4),
                gens::usize_range(0..=4),
                gens::usize_range(0..=4),
                gens::bool(),
            )),
            |_cx, (ipc, timers, feeds, plugin)| {
                let mut calls = [false; 4];
                let changed = run_tick_phases(
                    &mut calls,
                    |c| {
                        c[0] = true;
                        ipc
                    },
                    |c| {
                        c[1] = true;
                        timers
                    },
                    |c| {
                        c[2] = true;
                        feeds
                    },
                    |c| {
                        c[3] = true;
                        plugin
                    },
                );
                prop_assert_eq!(calls, [true, true, true, true]);
                prop_assert_eq!(changed, ipc > 0 || timers > 0 || feeds > 0 || plugin);
            },
        )
        .check();
    }
}
