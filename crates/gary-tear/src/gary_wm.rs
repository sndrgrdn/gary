//! Synchronous zero-wait Tear model for the built-in `gary.wm` plugin.

use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gary_core::Event;
use gary_types::platform::fake::FakePlatform;
use gary_types::{
    CapabilityName, Platform, Topic, TopicCapability, TopicPayload, WallTime, WmSnapshot,
    WorkspaceInfo,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World};

use crate::plugin_harness::PluginHarness;
use crate::ui_check::VisualOpts;

const WM_ID: &str = "gary.wm";
const BAR_TARGET: &str = "builtin.bar";

static MATRIX_CHECKED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum WmAction {
    PushWorkspaces {
        ids: Vec<String>,
        focused: Option<usize>,
    },
    ClickWorkspace {
        id: String,
    },
    DisconnectServer,
    SetEnabled {
        enabled: bool,
    },
}

fn shell_config_json(enabled: bool) -> String {
    if enabled {
        format!(r#"{{ "enabled": ["{WM_ID}"], "bar": {{ "left": ["{WM_ID}"] }} }}"#)
    } else {
        r#"{ "enabled": [] }"#.to_owned()
    }
}

fn build_workspaces(ids: &[String], focused: Option<usize>) -> Vec<WorkspaceInfo> {
    ids.iter()
        .enumerate()
        .map(|(i, id)| {
            let is_focused = focused == Some(i);
            WorkspaceInfo {
                id: id.clone(),
                focused: is_focused,
                visible: is_focused,
                occupied: is_focused || i == 0,
                monitor: "1".to_owned(),
            }
        })
        .collect()
}

fn ignore_peer_closed(res: std::io::Result<()>) -> Result<(), std::io::Error> {
    match res {
        Ok(()) => Ok(()),
        Err(err)
            if matches!(
                err.kind(),
                ErrorKind::BrokenPipe | ErrorKind::ConnectionReset | ErrorKind::NotConnected
            ) =>
        {
            Ok(())
        }
        Err(err) => Err(err),
    }
}

/// Synchronous app wrapper: `harness` drops first so `WmBridge` stops before `listener`/`held_subs`.
pub struct WmApp {
    harness: PluginHarness,
    held_subs: Vec<UnixStream>,
    listener: UnixListener,
    enabled: bool,
    connected: bool,
    workspaces: Vec<WorkspaceInfo>,
}

fn check_visual_matrix() -> Result<(), Failure> {
    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
    let mut harness = PluginHarness::boot(
        "wm-mx",
        &shell_config_json(true),
        platform,
        4243,
        |_| Ok(()),
    )?;
    let empty_opts = VisualOpts::bar().allow_empty(true);
    let _ = harness.check_bar_and_panel_visuals(WM_ID, None, &empty_opts)?;

    let tc = TopicCapability::try_new(CapabilityName::Wm)
        .ok_or_else(|| Failure::assert("wm-cap", "wm capability has no topic"))?;
    let many_ids: Vec<String> = (1..=12).map(|i| i.to_string()).collect();
    let long_ids: Vec<String> = vec![
        "communication".to_owned(),
        "development".to_owned(),
        "monitoring".to_owned(),
    ];
    let cases = [
        (vec!["1".to_owned()], Some(0)),
        (many_ids, Some(5)),
        (long_ids, Some(1)),
    ];
    let bar_opts = VisualOpts::bar();
    for (ids, focused) in cases {
        let snap = WmSnapshot {
            running: true,
            workspaces: build_workspaces(&ids, focused),
        };
        harness.now_ms += 10;
        let now = harness.now();
        harness.driver_mut().dispatch(
            now,
            WallTime::EPOCH,
            Event::TopicPublished {
                topic: Topic::Capability(tc),
                value: TopicPayload::Wm(Arc::new(snap)),
            },
        );
        harness
            .driver_mut()
            .flush_plugin_events(now, WallTime::EPOCH);
        let els = harness.check_bar_and_panel_visuals(WM_ID, None, &bar_opts)?;
        if let Some(fidx) = focused {
            let fid = &ids[fidx];
            let want_label = format!("Workspace {fid}");
            let pill_idx = els
                .iter()
                .position(|e| !e.exiting && e.label.as_deref() == Some(want_label.as_str()))
                .ok_or_else(|| {
                    Failure::assert(
                        "wm-focused-pill-missing",
                        format!("expected pill {want_label:?}"),
                    )
                })?;
            let is_descendant = |mut idx: usize| -> bool {
                let mut steps = 0usize;
                while let Some(el) = els.get(idx) {
                    if idx == pill_idx {
                        return true;
                    }
                    let Some(p) = el.parent else { break };
                    if steps >= els.len() {
                        break;
                    }
                    idx = p;
                    steps += 1;
                }
                false
            };
            let has_dot = els.iter().enumerate().any(|(i, e)| {
                !e.exiting
                    && is_descendant(i)
                    && e.rect[2] > 0.0
                    && e.rect[2] <= 8.0
                    && e.rect[3] > 0.0
                    && e.rect[3] <= 8.0
                    && e.effective_fill.is_some_and(|c| c.a > 0.5)
            });
            if !has_dot {
                return Err(Failure::assert(
                    "wm-focused-dot-missing",
                    format!("expected focused dot icon inside {want_label:?}"),
                ));
            }
            let focused_has_text = els
                .iter()
                .enumerate()
                .any(|(i, e)| !e.exiting && is_descendant(i) && e.text.as_deref() == Some(fid));
            if focused_has_text {
                return Err(Failure::assert(
                    "wm-focused-rendered-text",
                    format!("focused workspace {want_label:?} should render dot, not text"),
                ));
            }
        }
    }
    Ok(())
}

impl WmApp {
    fn open() -> Result<Self, Failure> {
        if !MATRIX_CHECKED.load(Ordering::Relaxed) {
            check_visual_matrix()?;
            MATRIX_CHECKED.store(true, Ordering::Relaxed);
        }
        let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
        let mut bound: Option<UnixListener> = None;
        let harness =
            PluginHarness::boot("wm", &shell_config_json(true), platform, 4242, |paths| {
                let listener = UnixListener::bind(paths.wm_socket())
                    .map_err(|e| Failure::assert("bind-wm-sock", e.to_string()))?;
                listener
                    .set_nonblocking(true)
                    .map_err(|e| Failure::assert("nonblock", e.to_string()))?;
                bound = Some(listener);
                Ok(())
            })?;
        let listener = bound.ok_or_else(|| Failure::assert("listener", "missing listener"))?;
        Ok(Self {
            harness,
            held_subs: Vec::new(),
            listener,
            enabled: true,
            connected: false,
            workspaces: Vec::new(),
        })
    }

    fn drain_socket_commands(&mut self) -> Result<Vec<String>, Failure> {
        let mut commands = Vec::new();
        loop {
            let (stream, _) = match self.listener.accept() {
                Ok(pair) => pair,
                Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                Err(err) => return Err(Failure::assert("accept-wm-sock", err.to_string())),
            };
            stream
                .set_nonblocking(false)
                .map_err(|e| Failure::assert("wm-sock-nonblock", e.to_string()))?;
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader
                .read_line(&mut line)
                .map_err(|e| Failure::assert("wm-sock-read", e.to_string()))?;
            let cmd = line.trim();
            let mut stream = reader.into_inner();
            if cmd == "subscribe workspaces" {
                stream
                    .write_all(b"ok\n")
                    .and_then(|()| stream.flush())
                    .map_err(|e| Failure::assert("wm-sock-sub-reply", e.to_string()))?;
                self.held_subs.push(stream);
            } else if !cmd.is_empty() {
                ignore_peer_closed(stream.write_all(b"ok\n").and_then(|()| stream.flush()))
                    .map_err(|e| Failure::assert("wm-sock-cmd-reply", e.to_string()))?;
                ignore_peer_closed(stream.shutdown(Shutdown::Both))
                    .map_err(|e| Failure::assert("wm-sock-shutdown", e.to_string()))?;
                commands.push(cmd.to_owned());
            }
        }
        Ok(commands)
    }

    fn publish_wm_snapshot(&mut self) -> Result<(), Failure> {
        let tc = TopicCapability::try_new(CapabilityName::Wm)
            .ok_or_else(|| Failure::assert("wm-cap", "wm capability has no topic"))?;
        let snap = WmSnapshot {
            running: self.connected,
            workspaces: if self.connected {
                self.workspaces.clone()
            } else {
                Vec::new()
            },
        };
        self.harness.now_ms += 10;
        let now = self.harness.now();
        self.harness.driver_mut().dispatch(
            now,
            WallTime::EPOCH,
            Event::TopicPublished {
                topic: Topic::Capability(tc),
                value: TopicPayload::Wm(Arc::new(snap)),
            },
        );
        self.harness
            .driver_mut()
            .flush_plugin_events(now, WallTime::EPOCH);
        Ok(())
    }

    fn assert_bar_matches(&mut self) -> Result<(), Failure> {
        let elements = self.harness.bar_elements()?;
        let pills: Vec<&str> = elements
            .iter()
            .filter_map(|el| el.get("label").and_then(Value::as_str))
            .filter(|lbl| lbl.starts_with("Workspace "))
            .collect();
        if !self.enabled || !self.connected || self.workspaces.is_empty() {
            if !pills.is_empty() {
                return Err(Failure::assert(
                    "unexpected-pills",
                    format!(
                        "expected no workspace pills (enabled={}, connected={}), got {pills:?}",
                        self.enabled, self.connected
                    ),
                ));
            }
            return Ok(());
        }
        for ws in &self.workspaces {
            let expected_label = format!("Workspace {}", ws.id);
            if !pills.contains(&expected_label.as_str()) {
                return Err(Failure::assert(
                    "missing-workspace-pill",
                    format!("expected {expected_label:?} in {pills:?}"),
                ));
            }
            if !ws.focused {
                let has_text = elements
                    .iter()
                    .any(|el| el.get("text").and_then(Value::as_str) == Some(ws.id.as_str()));
                if !has_text {
                    return Err(Failure::assert(
                        "missing-workspace-text",
                        format!("expected text {:?} for unfocused workspace", ws.id),
                    ));
                }
            }
        }
        Ok(())
    }

    fn apply(&mut self, action: WmAction) -> Result<Value, Failure> {
        match action {
            WmAction::PushWorkspaces { ids, focused } => {
                self.connected = true;
                self.workspaces = build_workspaces(&ids, focused);
                self.publish_wm_snapshot()?;
                self.assert_bar_matches()?;
                Ok(json!({ "count": ids.len() }))
            }
            WmAction::ClickWorkspace { id } => {
                let stale = self.drain_socket_commands()?;
                if !stale.is_empty() {
                    return Err(Failure::assert(
                        "stale-wm-commands",
                        format!("unexpected commands before click: {stale:?}"),
                    ));
                }
                let click_reply = self.harness.click(BAR_TARGET, format!("Workspace {id}"))?;
                let should_send =
                    self.enabled && self.connected && self.workspaces.iter().any(|ws| ws.id == id);
                let handled = click_reply.get("handled").and_then(Value::as_bool);
                if handled != Some(should_send) {
                    return Err(Failure::mismatch(
                        "click-workspace-handled",
                        Some(should_send),
                        handled,
                    ));
                }
                let commands = self.drain_socket_commands()?;
                let expected_cmd = format!("workspace {id}");
                let expected_slice: Vec<&str> = should_send
                    .then_some(expected_cmd.as_str())
                    .into_iter()
                    .collect();
                let actual_slice: Vec<&str> = commands.iter().map(String::as_str).collect();
                if actual_slice != expected_slice {
                    return Err(Failure::mismatch(
                        "switch-command",
                        format!("{expected_slice:?}"),
                        format!("{actual_slice:?}"),
                    ));
                }
                Ok(json!({ "clicked": id, "sent": should_send }))
            }
            WmAction::DisconnectServer => {
                self.connected = false;
                self.workspaces.clear();
                self.held_subs.clear();
                self.publish_wm_snapshot()?;
                self.assert_bar_matches()?;
                Ok(json!({ "disconnected": true }))
            }
            WmAction::SetEnabled { enabled } => {
                self.enabled = enabled;
                self.harness.reload_config(&shell_config_json(enabled))?;
                if enabled && self.connected {
                    self.publish_wm_snapshot()?;
                } else {
                    let now = self.harness.now();
                    self.harness
                        .driver_mut()
                        .flush_plugin_events(now, WallTime::EPOCH);
                }
                self.assert_bar_matches()?;
                Ok(json!({ "enabled": enabled }))
            }
        }
    }
}

struct WmHost;

impl Host for WmHost {
    type App = WmApp;
    type Action = WmAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, _ctx: &HostCtx) -> Result<WmApp, Failure> {
        WmApp::open()
    }

    fn act(&self, app: &mut WmApp, action: WmAction, _ctx: &HostCtx) -> Result<Value, Failure> {
        app.apply(action)
    }

    fn observe(&self, app: &WmApp, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "enabled": app.enabled,
            "connected": app.connected,
            "workspaces": app.workspaces.len(),
        }))
    }
}

pub struct GaryWmTest;

impl Test for GaryWmTest {
    type State = ();
    type Action = WmAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "gary-wm".to_owned(),
            description: Some(
                "gary.wm menu bar plugin: synchronous workspace updates, click-to-switch over Unix socket, disconnect/reconnect, enable/disable"
                    .to_owned(),
            ),
            max_steps: Some(12),
            bug: None,
            services: None,
            hosts: vec!["wm".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("wm", WmHost)
    }

    fn state(&self) {}

    fn choices(&self, _w: &World<'_, ()>) -> Vec<Choice<WmAction>> {
        vec![
            Choice::exact(WmAction::PushWorkspaces {
                ids: Vec::new(),
                focused: None,
            }),
            Choice::exact(WmAction::PushWorkspaces {
                ids: vec!["1".to_owned()],
                focused: Some(0),
            }),
            Choice::exact(WmAction::PushWorkspaces {
                ids: vec!["1".to_owned(), "2".to_owned(), "3".to_owned()],
                focused: Some(1),
            })
            .weight(3),
            Choice::exact(WmAction::PushWorkspaces {
                ids: vec![
                    "1".to_owned(),
                    "2".to_owned(),
                    "3".to_owned(),
                    "4".to_owned(),
                    "5".to_owned(),
                ],
                focused: Some(2),
            })
            .weight(2),
            Choice::exact(WmAction::PushWorkspaces {
                ids: (1..=12).map(|i| i.to_string()).collect(),
                focused: Some(5),
            })
            .weight(2),
            Choice::exact(WmAction::PushWorkspaces {
                ids: vec![
                    "communication".to_owned(),
                    "development".to_owned(),
                    "monitoring".to_owned(),
                ],
                focused: Some(1),
            }),
            Choice::exact(WmAction::ClickWorkspace { id: "1".to_owned() }).weight(2),
            Choice::exact(WmAction::ClickWorkspace { id: "3".to_owned() }).weight(2),
            Choice::exact(WmAction::DisconnectServer),
            Choice::exact(WmAction::SetEnabled { enabled: false }),
            Choice::exact(WmAction::SetEnabled { enabled: true }),
        ]
    }

    fn act(&self, w: &mut World<'_, ()>, action: WmAction) -> Result<(), Failure> {
        w.send("wm", action);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<WmApp>("wm");
        app.harness.check_plugin_invariants(WM_ID, app.enabled)
    }
}
