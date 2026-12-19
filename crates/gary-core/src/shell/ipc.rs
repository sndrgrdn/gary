//! IPC request handling for [`Shell`](super::Shell).

use gary_config::Theme;
use gary_protocol::{ProcessExit, Request, Response};
use gary_types::{Instant, SurfaceLayer};

use crate::effect::Effect;
use crate::timer::RequestId;

use super::Shell;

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
                if self.find_surface_slot(&target).is_none() {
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
                let Some(slot) = self.find_surface_slot(&target) else {
                    effects.push(Effect::IpcReply {
                        id,
                        response: Response::err(format!(
                            "unknown surface {}:{}",
                            target.plugin, target.surface
                        )),
                    });
                    return;
                };
                let is_mounted = self.surfaces.mounts().iter().any(|(key, state)| {
                    key.slot == slot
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
            Request::ReloadPlugins { plugin } => {
                self.slots
                    .request_reload(plugin.as_ref(), &mut self.tokens, effects);
                self.sync_input_gates(effects);
                effects.push(Effect::IpcReply {
                    id,
                    response: Response::ok_text("reloading"),
                });
            }
            Request::ListPlugins => {
                let list: Vec<serde_json::Value> = self
                    .slots
                    .slots()
                    .iter()
                    .map(|(key, rec)| {
                        serde_json::json!({
                            "plugin": key.plugin.as_str(),
                            "kind": key.kind.as_str(),
                            "phase": format!("{:?}", rec.phase),
                        })
                    })
                    .collect();
                effects.push(Effect::IpcReply {
                    id,
                    response: Response::ok_json(serde_json::Value::Array(list)),
                });
            }
            Request::Stats => {
                let st = self.diagnostics.frame_stats();
                effects.push(Effect::IpcReply {
                    id,
                    response: Response::ok_json(serde_json::json!({
                        "frames": st.count,
                        "p50Ns": st.p50_ns,
                        "p95Ns": st.p95_ns,
                        "p99Ns": st.p99_ns,
                        "maxNs": st.max_ns,
                        "slots": self.slots.slots().len(),
                        "mounts": self.surfaces.mounts().len(),
                    })),
                });
            }
            Request::Trace { cursor } => {
                let entries: Vec<serde_json::Value> = self
                    .diagnostics
                    .trace_since(cursor)
                    .into_iter()
                    .map(|entry| {
                        serde_json::json!({
                            "seq": entry.seq,
                            "at": entry.at.as_nanos(),
                            "summary": entry.summary.as_ref(),
                        })
                    })
                    .collect();
                effects.push(Effect::IpcReply {
                    id,
                    response: Response::ok_json(serde_json::Value::Array(entries)),
                });
            }
            Request::Replay { jsonl, plugin, .. } => {
                match gary_protocol::parse_replay_jsonl(&jsonl) {
                    Ok(records) => {
                        self.run_replay(records, plugin, true, effects);
                        effects.push(Effect::IpcReply {
                            id,
                            response: Response::ok_text("replayed"),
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
            Request::RescanPlugins
            | Request::ReloadConfig
            | Request::Doctor
            | Request::Permissions
            | Request::RequestPermission { .. }
            | Request::Call { .. }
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
