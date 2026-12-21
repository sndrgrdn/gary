//! Synchronous IPC request routing and plugin method dispatch for [`ShellDriver`].

use std::time::Duration;

use gary_core::Event;
use gary_protocol::{Request, Response};
use gary_types::{Instant, PluginId, PluginKind, SlotKey, WallTime};
use rune_psychoscript::Data;

use crate::driver::{IpcInbox, ShellDriver};
use crate::inspect;

impl ShellDriver {
    pub(crate) fn dispatch_call_data(
        &mut self,
        plugin: &PluginId,
        kind: Option<PluginKind>,
        method: &str,
        args: Vec<Data>,
    ) -> Result<Data, String> {
        if let Some(k) = kind {
            let key = SlotKey::new(plugin.clone(), k);
            let Some(loaded) = self.vms.get(&key) else {
                return Err(format!("slot {key} is not loaded"));
            };
            let Some(vm) = loaded.runtime.as_script() else {
                return Err(format!("slot {key} is a Wasm plugin"));
            };
            let res = vm.call_data(method, args).map_err(|e| e.message);
            if res.is_ok() {
                self.mark_slot_dirty(&key);
            }
            return res;
        }
        let mut first_err: Option<String> = None;
        for k in PluginKind::HANDLER_ORDER {
            let key = SlotKey::new(plugin.clone(), k);
            let Some(loaded) = self.vms.get(&key) else {
                continue;
            };
            let Some(vm) = loaded.runtime.as_script() else {
                first_err.get_or_insert_with(|| format!("slot {key} is a Wasm plugin"));
                continue;
            };
            match vm.call_data(method, args.clone()) {
                Ok(val) => {
                    self.mark_slot_dirty(&key);
                    return Ok(val);
                }
                Err(e) if e.message.starts_with("no function ") => {
                    first_err.get_or_insert(e.message);
                }
                Err(e) => return Err(e.message),
            }
        }
        Err(first_err.unwrap_or_else(|| format!("no running VM for plugin {plugin}")))
    }

    /// Invokes an exported method on a running plugin VM (targeting `kind` or searching `HANDLER_ORDER`).
    pub fn dispatch_call(
        &mut self,
        plugin: &PluginId,
        kind: Option<PluginKind>,
        method: &str,
        args: &[serde_json::Value],
    ) -> Result<serde_json::Value, String> {
        if let Some(k) = kind {
            let key = SlotKey::new(plugin.clone(), k);
            let Some(loaded) = self.vms.get(&key) else {
                return Err(format!("slot {key} is not loaded"));
            };
            let Some(vm) = loaded.runtime.as_script() else {
                return Err(format!("slot {key} is a Wasm plugin"));
            };
            let res = vm.call_json(method, args).map_err(|e| e.message);
            if res.is_ok() {
                self.mark_slot_dirty(&key);
            }
            return res;
        }
        let mut first_err: Option<String> = None;
        for k in PluginKind::HANDLER_ORDER {
            let key = SlotKey::new(plugin.clone(), k);
            let Some(loaded) = self.vms.get(&key) else {
                continue;
            };
            let Some(vm) = loaded.runtime.as_script() else {
                first_err.get_or_insert_with(|| format!("slot {key} is a Wasm plugin"));
                continue;
            };
            match vm.call_json(method, args) {
                Ok(val) => {
                    self.mark_slot_dirty(&key);
                    return Ok(val);
                }
                Err(e) if e.message.starts_with("no function ") => {
                    first_err.get_or_insert(e.message);
                }
                Err(e) => return Err(e.message),
            }
        }
        Err(first_err.unwrap_or_else(|| format!("no running VM for plugin {plugin}")))
    }

    /// Handles one synchronous NDJSON IPC request line and returns the NDJSON response line.
    pub fn handle_ipc_line(&mut self, now: Instant, wall: WallTime, line: &str) -> String {
        let request = match Request::decode_line(line) {
            Ok(req) => req,
            Err(e) => return encode_response(&Response::err(e.to_string())),
        };

        if let Some(resp) = inspect::try_handle(self, now, wall, &request) {
            self.flush_capability_commands(now, wall);
            return encode_response(&resp);
        }

        let reply = match request {
            Request::Permissions => {
                let report = self.platform.permissions().check_all();
                Response::ok_json(serde_json::to_value(report).unwrap_or(serde_json::Value::Null))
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
                Response::ok_json(serde_json::to_value(diag).unwrap_or(serde_json::Value::Null))
            }
            Request::ReloadConfig => match self.reload_from_disk_explicit(now, wall) {
                Ok(()) => Response::ok_text("reloaded"),
                Err(e) => Response::err(e.to_string()),
            },
            Request::RescanPlugins => match self.reload_from_disk(now, wall) {
                Ok(()) => Response::ok_text("reloaded"),
                Err(e) => Response::err(e.to_string()),
            },
            Request::Call {
                plugin,
                method,
                args,
            } => {
                let json_args: Vec<serde_json::Value> =
                    args.into_iter().map(serde_json::Value::String).collect();
                let result = self.dispatch_call(&plugin, None, &method, &json_args);
                self.flush_capability_commands(now, wall);
                match result {
                    Ok(val) => Response::ok_json(val),
                    Err(msg) => Response::err(msg),
                }
            }
            other => {
                let is_theme = matches!(other, Request::ApplyTheme { .. });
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
                if is_theme && matches!(self.last_ipc_reply, Some(Response::Ok { .. })) {
                    let theme = self.shell.theme().clone();
                    self.sync_theme(&theme);
                    self.invalidate_theme_views();
                }
                self.last_ipc_reply
                    .take()
                    .unwrap_or_else(|| Response::err("no response produced"))
            }
        };
        encode_response(&reply)
    }

    /// Non-blocking drain of all IPC requests queued from `gary-socket`.
    pub fn drain_ipc(&mut self, inbox: &IpcInbox, now: Instant, wall: WallTime) -> usize {
        let mut handled = 0usize;
        while let Ok(env) = inbox.rx.try_recv() {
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
