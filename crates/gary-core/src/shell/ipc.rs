//! IPC request handling for [`Shell`](super::Shell).

use gary_config::Theme;
use gary_protocol::{ProcessExit, Request, Response};
use gary_types::{Instant, SurfaceLayer};
use serde::Serialize;

use crate::effect::Effect;
use crate::timer::RequestId;

use super::Shell;

#[derive(Serialize)]
struct PluginEntry<'a> {
    plugin: &'a str,
}

#[derive(Serialize)]
struct StatsReply {
    plugins: usize,
    mounts: usize,
}

#[derive(Serialize)]
struct TraceReplyEntry<'a> {
    seq: u64,
    at: u64,
    summary: &'a str,
}

fn json_response(value: &impl Serialize) -> Response {
    match serde_json::to_value(value) {
        Ok(json) => Response::ok_json(json),
        Err(error) => Response::err(error.to_string()),
    }
}

impl Shell {
    pub(super) fn handle_ipc(
        &mut self,
        id: RequestId,
        request: Request,
        now: Instant,
        effects: &mut Vec<Effect>,
    ) {
        if !matches!(request, Request::Trace { .. }) {
            self.diagnostics.record_trace(now, "ipc.request");
        }
        match request {
            Request::Ping => {
                effects.push(Effect::IpcReply {
                    id,
                    response: Response::ok_text("pong"),
                });
            }
            Request::Quit => {
                effects.push(Effect::IpcReply {
                    id,
                    response: Response::ok_text("quitting"),
                });
                self.shutdown(ProcessExit::Ok, effects);
            }
            Request::Summon { target } => {
                let response =
                    match self.show_surface(&target, None, SurfaceLayer::Overlay, true, effects) {
                        Ok(()) => Response::ok_text("ok"),
                        Err(msg) => Response::err(msg),
                    };
                effects.push(Effect::IpcReply { id, response });
            }
            Request::Hide { target } => {
                if !self.has_declared_surface(&target) {
                    effects.push(Effect::IpcReply {
                        id,
                        response: Response::err(format!(
                            "unknown surface {}:{}",
                            target.plugin, target.surface
                        )),
                    });
                } else {
                    self.hide_surface(&target, effects);
                    effects.push(Effect::IpcReply {
                        id,
                        response: Response::ok_text("ok"),
                    });
                }
            }
            Request::Toggle { target } => {
                if !self.has_declared_surface(&target) {
                    effects.push(Effect::IpcReply {
                        id,
                        response: Response::err(format!(
                            "unknown surface {}:{}",
                            target.plugin, target.surface
                        )),
                    });
                    return;
                }
                let is_mounted = self.surfaces.mounts().iter().any(|(key, state)| {
                    key.plugin == target.plugin
                        && key.surface == target.surface
                        && matches!(state, crate::surfaces::MountState::Mounted { .. })
                });
                let response = if is_mounted {
                    self.hide_surface(&target, effects);
                    Response::ok_text("ok")
                } else {
                    match self.show_surface(&target, None, SurfaceLayer::Overlay, true, effects) {
                        Ok(()) => Response::ok_text("ok"),
                        Err(msg) => Response::err(msg),
                    }
                };
                effects.push(Effect::IpcReply { id, response });
            }
            Request::ListPlugins => {
                let list: Vec<PluginEntry<'_>> = self
                    .active_plugins
                    .iter()
                    .map(|plugin| PluginEntry {
                        plugin: plugin.as_str(),
                    })
                    .collect();
                effects.push(Effect::IpcReply {
                    id,
                    response: json_response(&list),
                });
            }
            Request::Stats => {
                let stats = StatsReply {
                    plugins: self.active_plugins.len(),
                    mounts: self.surfaces.mounts().len(),
                };
                effects.push(Effect::IpcReply {
                    id,
                    response: json_response(&stats),
                });
            }
            Request::Trace { cursor } => {
                let entries: Vec<TraceReplyEntry<'_>> = self
                    .diagnostics
                    .trace_since(cursor)
                    .into_iter()
                    .map(|entry| TraceReplyEntry {
                        seq: entry.seq,
                        at: entry.at.as_nanos(),
                        summary: entry.summary.as_ref(),
                    })
                    .collect();
                effects.push(Effect::IpcReply {
                    id,
                    response: json_response(&entries),
                });
            }
            Request::ApplyTheme { theme_json } => {
                match Theme::parse_json(&theme_json, &self.palette) {
                    Ok(theme) => {
                        self.theme = theme;
                        self.sync_bar(effects);
                        effects.push(Effect::IpcReply {
                            id,
                            response: Response::ok_text("applied"),
                        });
                    }
                    Err(error) => {
                        effects.push(Effect::IpcReply {
                            id,
                            response: Response::err(error.to_string()),
                        });
                    }
                }
            }
            Request::ReloadConfig
            | Request::Doctor
            | Request::Permissions
            | Request::RequestPermission { .. }
            | Request::Frames { .. }
            | Request::Action { .. }
            | Request::Key { .. }
            | Request::Scroll { .. }
            | Request::Hover { .. }
            | Request::Click { .. }
            | Request::Tree { .. }
            | Request::Capture { .. } => {
                effects.push(Effect::IpcReply {
                    id,
                    response: Response::err("request must be handled by the host shell driver"),
                });
            }
        }
    }
}
