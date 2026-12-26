//! Synchronous IPC request routing for [`ShellDriver`].

use std::time::Duration;

use gary_core::Event;
use gary_protocol::{Request, Response};
use gary_types::{Instant, WallTime};

use crate::driver::{IpcInbox, ShellDriver};
use crate::inspect;

impl ShellDriver {
    /// Handles one synchronous NDJSON IPC request line and returns the NDJSON response line.
    pub fn handle_ipc_line(&mut self, now: Instant, wall: WallTime, line: &str) -> String {
        let request = match Request::decode_line(line) {
            Ok(req) => req,
            Err(e) => return encode_response(&Response::err(e.to_string())),
        };

        if let Some(resp) = inspect::try_handle(self, now, wall, &request) {
            self.flush_plugin_events(now, wall);
            return encode_response(&resp);
        }

        let reply = match request {
            Request::Permissions => {
                let report = self.platform.permissions().check_all();
                match serde_json::to_value(report) {
                    Ok(value) => Response::ok_json(value),
                    Err(e) => Response::err(format!("permissions encode failed: {e}")),
                }
            }
            Request::RequestPermission { permission } => {
                let state = self.platform.permissions().request(permission);
                Response::ok_json(serde_json::json!({
                    "permission": permission,
                    "state": state,
                }))
            }
            Request::Doctor => {
                let diag = self.platform.diagnostics();
                match serde_json::to_value(diag) {
                    Ok(value) => Response::ok_json(value),
                    Err(e) => Response::err(format!("diagnostics encode failed: {e}")),
                }
            }
            Request::ReloadConfig => match self.reload_from_disk_explicit(now, wall) {
                Ok(()) => Response::ok_text("reloaded"),
                Err(e) => Response::err(e.to_string()),
            },
            Request::Summon { target } => {
                if !self.shell.has_declared_surface(&target) {
                    Response::err(format!(
                        "unknown surface {}:{}",
                        target.plugin, target.surface
                    ))
                } else {
                    let mut queue = std::collections::VecDeque::new();
                    let owner = target.plugin.clone();
                    self.handle_surface_request(now, &owner, target, false, &mut queue);
                    self.event_queue.extend(queue);
                    self.drain_event_queue(now, wall);
                    Response::ok_text("ok")
                }
            }
            Request::Toggle { target } => {
                if !self.shell.has_declared_surface(&target) {
                    Response::err(format!(
                        "unknown surface {}:{}",
                        target.plugin, target.surface
                    ))
                } else {
                    let mut queue = std::collections::VecDeque::new();
                    let owner = target.plugin.clone();
                    self.handle_surface_request(now, &owner, target, true, &mut queue);
                    self.event_queue.extend(queue);
                    self.drain_event_queue(now, wall);
                    Response::ok_text("ok")
                }
            }
            other => {
                let Some(req_id) = self.req_tokens.issue_request() else {
                    return encode_response(&Response::err("request token space exhausted"));
                };
                self.last_ipc_reply = None;
                self.dispatch(
                    now,
                    wall,
                    Event::IpcRequest {
                        id: req_id,
                        request: other,
                    },
                );
                self.last_ipc_reply
                    .take()
                    .unwrap_or_else(|| Response::err("no response produced"))
            }
        };
        encode_response(&reply)
    }

    /// Non-blocking bounded drain of IPC requests queued from `gary-socket`.
    pub fn drain_ipc(&mut self, inbox: &IpcInbox, now: Instant, wall: WallTime) -> usize {
        const MAX_BATCH: usize = 64;
        let mut handled = 0usize;
        while handled < MAX_BATCH
            && let Ok(env) = inbox.rx.try_recv()
        {
            let reply = self.handle_ipc_line(now, wall, &env.line);
            let _sent = env.reply.send(reply);
            handled += 1;
        }
        handled
    }

    /// Waits up to `timeout` for the next IPC request, then drains any queued follow-ups.
    pub fn wait_and_drain_ipc(
        &mut self,
        inbox: &IpcInbox,
        timeout: Duration,
        now: Instant,
        wall: WallTime,
    ) -> usize {
        let mut handled = 0usize;
        if let Ok(env) = inbox.rx.recv_timeout(timeout) {
            let reply = self.handle_ipc_line(now, wall, &env.line);
            let _sent = env.reply.send(reply);
            handled += 1;
            handled += self.drain_ipc(inbox, now, wall);
        }
        handled
    }
}

fn encode_response(resp: &Response) -> String {
    resp.encode_line()
        .unwrap_or_else(|_| r#"{"status":"error","message":"encode failed"}"#.to_owned())
}
