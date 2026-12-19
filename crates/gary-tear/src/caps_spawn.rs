//! Adversarial Tear model for `gary-caps` `exec.spawn`: bursts, write/close/poll/wait
//! interleavings, 16-child cap, complete-output `wait()`, non-blocking `poll()`, and drop cleanup.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gary_caps::CapabilityRegistry;
use gary_config::{Palette, Theme};
use gary_script::{
    CapabilityBinder, HostBinder, HostBridge, PluginVm, PluginVmConfig, precompile_sources,
};
use gary_types::platform::fake::FakePlatform;
use gary_types::{CapabilityName, Platform, PluginId, PluginKind, SlotKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Sent, Test, TestInfo, World};

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

const SPAWN_PLUGIN: &str = r#"
const exec = require("@gary/exec");
const handles = new Map();
let nextSlot = 1;
const track = (p) => { const id = nextSlot++; handles.set(id, p); return id; };
export const spawnEcho = () => track(exec.spawn(["/bin/cat"]));
export const spawnQuick = (t, e, c) => track(exec.spawn([
  "/bin/sh", "-c", 'printf "%s\\n" "$1"; printf "%s\\n" "$2" >&2; exit "$3"', "--", t, e, String(c)
]));
export const spawnWithGrandchild = () => track(exec.spawn(["/bin/sh", "-c", "sleep 15 & echo $!; wait"]));
export const spawnGrandchildPipe = () => {
  const p = exec.spawn(["/bin/sh", "-c", "sleep 10 & exit 0"]);
  const res = p.wait(30);
  p.kill();
  return res;
};
export const spawnBurstCats = (n) => {
  const slots = [];
  let error = null;
  for (let i = 0; i < n; i++) {
    try { slots.push(track(exec.spawn(["/bin/cat"]))); } catch (e) { error = String(e); break; }
  }
  return { slots, error };
};
export const spawnAndWaitBurst = (tag, errTag, code) => {
  const results = [];
  for (let i = 0; i < 2; i++) {
    let p;
    try {
      p = exec.spawn(["/bin/sh", "-c", 'printf "%s\\n" "$1"; printf "%s\\n" "$2" >&2; exit "$3"', "--", tag + "-" + i, errTag + "-" + i, String(code)]);
    } catch (_) { break; }
    results.push(p.wait(1000));
  }
  const bulk = [];
  for (let i = 0; i < 4; i++) {
    try { bulk.push(exec.spawn(["/usr/bin/awk", 'BEGIN{for(i=1;i<=120;i++) printf "%03000d\\n", i}'])); } catch (_) { break; }
  }
  const seqRes = [];
  for (let i = bulk.length - 1; i >= 0; i--) seqRes.push(bulk[i].wait(1000));
  return { results, seqRes };
};
export const writeSlot = (s, txt) => handles.get(s).write(txt);
export const closeSlot = (s) => { handles.get(s).closeStdin(); return true; };
export const pollSlot = (s) => handles.get(s).poll();
export const waitSlot = (s, ms) => handles.get(s).wait(ms);
export const killSlot = (s) => { handles.get(s).kill(); return true; };
export const spawnInvalidEmpty = () => exec.spawn([]);
"#;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum SpawnAction {
    SpawnEcho,
    SpawnQuick {
        tag: String,
        err_tag: String,
        code: i32,
    },
    Write {
        slot: u64,
        line: String,
    },
    CloseStdin {
        slot: u64,
    },
    Poll {
        slot: u64,
    },
    Wait {
        slot: u64,
        timeout_ms: i64,
    },
    Kill {
        slot: u64,
    },
    BurstToLimit,
    SpawnAndWaitBurst {
        tag: String,
        err_tag: String,
        code: i32,
    },
    GrandchildPipeWait,
    SpawnInvalid,
    DropAndVerifyCleanup,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Kind {
    Echo,
    Quick { code: i32 },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ChildModel {
    kind: Kind,
    stdin_open: bool,
    killed: bool,
    exited_seen: Option<i32>,
    expected_out: Vec<String>,
    expected_err: Vec<String>,
    seen_out: Vec<String>,
    seen_err: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SpawnState {
    children: BTreeMap<u64, ChildModel>,
    seq: u64,
}

struct SpawnApp {
    root: PathBuf,
    vm: Option<PluginVm>,
}

impl SpawnApp {
    fn boot_vm(root: &Path) -> Result<PluginVm, Failure> {
        let plugin = PluginId::parse("acme.spawn-tear")
            .map_err(|e| Failure::assert("open", format!("plugin id: {e}")))?;
        let slot = SlotKey::new(plugin, PluginKind::Service);
        let sources = precompile_sources("index.js", &[("index.js", SPAWN_PLUGIN)])
            .map_err(|e| Failure::assert("open", format!("compile: {e}")))?;
        let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
        let caps: Arc<dyn CapabilityBinder> =
            Arc::new(CapabilityRegistry::new(platform, root.to_path_buf()));
        let bridge = HostBridge::new(&Theme::from_palette(&Palette::default()), BTreeMap::new());
        let binder = HostBinder {
            slot: slot.clone(),
            allowed_uses: BTreeSet::from([CapabilityName::Exec]),
            subscribed_topics: BTreeSet::new(),
            bridge,
            capabilities: Some(caps),
        };
        let vm = PluginVm::start(slot, sources, binder, None, PluginVmConfig::default());
        if let Some(err) = vm.error() {
            return Err(Failure::assert("open", format!("vm error: {err}")));
        }
        Ok(vm)
    }

    fn vm(&self) -> Result<&PluginVm, Failure> {
        self.vm
            .as_ref()
            .ok_or_else(|| Failure::assert("vm", "vm not running"))
    }
}

fn pid_alive(pid: u32) -> bool {
    Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

struct SpawnHost;

impl Host for SpawnHost {
    type App = SpawnApp;
    type Action = SpawnAction;
    type Reply = Value;
    type Snap = Value;

    fn open(&self, ctx: &HostCtx) -> Result<Self::App, Failure> {
        let n = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("gary-tear-spawn-{}-{n}", ctx.seed));
        fs::create_dir_all(&root).map_err(|e| Failure::assert("open", format!("mkdir: {e}")))?;
        let vm = SpawnApp::boot_vm(&root)?;
        Ok(SpawnApp { root, vm: Some(vm) })
    }

    fn act(
        &self,
        app: &mut Self::App,
        action: Self::Action,
        _ctx: &HostCtx,
    ) -> Result<Value, Failure> {
        match action {
            SpawnAction::SpawnEcho => Ok(match app.vm()?.call_json("spawnEcho", &[]) {
                Ok(v) => json!({ "ok": true, "slot": v }),
                Err(e) => json!({ "ok": false, "err": e.to_string() }),
            }),
            SpawnAction::SpawnQuick { tag, err_tag, code } => Ok(
                match app
                    .vm()?
                    .call_json("spawnQuick", &[json!(tag), json!(err_tag), json!(code)])
                {
                    Ok(v) => json!({ "ok": true, "slot": v }),
                    Err(e) => json!({ "ok": false, "err": e.to_string() }),
                },
            ),
            SpawnAction::Write { slot, line } => {
                let ok = app
                    .vm()?
                    .call_json("writeSlot", &[json!(slot), json!(format!("{line}\n"))])
                    .map_err(|e| Failure::assert("write", format!("{e}")))?;
                Ok(json!({ "wrote": ok }))
            }
            SpawnAction::CloseStdin { slot } => {
                let _ = app
                    .vm()?
                    .call_json("closeSlot", &[json!(slot)])
                    .map_err(|e| Failure::assert("close", format!("{e}")))?;
                Ok(json!({ "closed": true }))
            }
            SpawnAction::Poll { slot } => {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "measure poll() non-blocking bound"
                )]
                let t0 = Instant::now();
                let res = app
                    .vm()?
                    .call_json("pollSlot", &[json!(slot)])
                    .map_err(|e| Failure::assert("poll", format!("{e}")))?;
                Ok(json!({ "poll": res, "elapsed_ms": t0.elapsed().as_millis() as u64 }))
            }
            SpawnAction::Wait { slot, timeout_ms } => {
                let res = app
                    .vm()?
                    .call_json("waitSlot", &[json!(slot), json!(timeout_ms)])
                    .map_err(|e| Failure::assert("wait", format!("{e}")))?;
                Ok(json!({ "poll": res }))
            }
            SpawnAction::Kill { slot } => {
                let _ = app
                    .vm()?
                    .call_json("killSlot", &[json!(slot)])
                    .map_err(|e| Failure::assert("kill", format!("{e}")))?;
                Ok(json!({ "killed": true }))
            }
            SpawnAction::BurstToLimit => app
                .vm()?
                .call_json("spawnBurstCats", &[json!(20)])
                .map_err(|e| Failure::assert("burst", format!("{e}"))),
            SpawnAction::SpawnAndWaitBurst { tag, err_tag, code } => app
                .vm()?
                .call_json(
                    "spawnAndWaitBurst",
                    &[json!(tag), json!(err_tag), json!(code)],
                )
                .map_err(|e| Failure::assert("spawn_wait", format!("{e}"))),
            SpawnAction::GrandchildPipeWait => {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "verify wait() respects timeout with grandchild pipe"
                )]
                let t0 = Instant::now();
                let res = app.vm()?.call_json("spawnGrandchildPipe", &[]);
                Ok(json!({
                    "ok": res.is_ok(),
                    "poll": res.unwrap_or(Value::Null),
                    "elapsed_ms": t0.elapsed().as_millis() as u64,
                }))
            }
            SpawnAction::SpawnInvalid => {
                Ok(json!({ "rejected": app.vm()?.call_json("spawnInvalidEmpty", &[]).is_err() }))
            }
            SpawnAction::DropAndVerifyCleanup => {
                let slot = app
                    .vm()?
                    .call_json("spawnWithGrandchild", &[])
                    .ok()
                    .and_then(|v| v.as_u64());
                let mut gc_pid = None;
                if let Some(s) = slot {
                    for _ in 0..40 {
                        if let Ok(v) = app.vm()?.call_json("pollSlot", &[json!(s)])
                            && let Some(p) = v
                                .get("stdout")
                                .and_then(Value::as_array)
                                .and_then(|a| a.first())
                                .and_then(Value::as_str)
                                .and_then(|l| l.trim().parse::<u32>().ok())
                        {
                            gc_pid = Some(p);
                            break;
                        }
                        #[expect(
                            clippy::disallowed_methods,
                            reason = "bounded poll for grandchild pid"
                        )]
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                let alive_before = gc_pid.is_some_and(pid_alive);
                app.vm = None;
                let alive_after = gc_pid.is_some_and(pid_alive);
                app.vm = Some(SpawnApp::boot_vm(&app.root)?);
                Ok(json!({ "alive_before": alive_before, "alive_after": alive_after }))
            }
        }
    }

    fn close(&self, mut app: Self::App, _ctx: &HostCtx) {
        app.vm = None;
        drop(fs::remove_dir_all(&app.root));
    }
}

pub struct CapsSpawnTest;

fn str_vec(val: &Value, key: &str) -> Vec<String> {
    val.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

struct PollSnap {
    exited: bool,
    status: Option<i32>,
    out: Vec<String>,
    err: Vec<String>,
}

fn check_poll_shape(poll: &Value) -> Result<PollSnap, Failure> {
    let exited = poll
        .get("exited")
        .and_then(Value::as_bool)
        .ok_or_else(|| Failure::assert("poll_shape", format!("missing exited: {poll}")))?;
    let status = match poll.get("status") {
        Some(Value::Null) => None,
        Some(v) => Some(
            v.as_i64()
                .ok_or_else(|| Failure::assert("poll_shape", format!("{poll}")))?
                as i32,
        ),
        None => {
            return Err(Failure::assert(
                "poll_shape",
                format!("missing status: {poll}"),
            ));
        }
    };
    if exited != status.is_some() {
        return Err(Failure::assert(
            "poll_status",
            format!("exited={exited} status={status:?}"),
        ));
    }
    Ok(PollSnap {
        exited,
        status,
        out: str_vec(poll, "stdout"),
        err: str_vec(poll, "stderr"),
    })
}

impl Test for CapsSpawnTest {
    type State = SpawnState;
    type Action = SpawnAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "caps-spawn".to_owned(),
            description: Some(
                "exec.spawn bursts, write/close/poll/wait, 16-child cap, drop cleanup".to_owned(),
            ),
            max_steps: Some(12),
            bug: None,
            services: None,
            hosts: vec![],
            concurrency: None,
            allow_pending: None,
            processes: Some(2),
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("spawn", SpawnHost)
    }

    fn state(&self) -> Self::State {
        SpawnState::default()
    }

    fn choices(&self, w: &World<'_, Self::State>) -> Vec<Choice<Self::Action>> {
        let mut out = vec![
            Choice::exact(SpawnAction::SpawnEcho).weight(3),
            Choice::exact(SpawnAction::SpawnQuick {
                tag: format!("out-{}", w.state.seq),
                err_tag: format!("err-{}", w.state.seq),
                code: (w.state.seq % 7) as i32,
            })
            .weight(2),
            Choice::exact(SpawnAction::SpawnAndWaitBurst {
                tag: format!("imm-{}", w.state.seq),
                err_tag: format!("ierr-{}", w.state.seq),
                code: (w.state.seq % 5) as i32,
            })
            .weight(2),
            Choice::exact(SpawnAction::GrandchildPipeWait).weight(1),
            Choice::exact(SpawnAction::SpawnInvalid).weight(1),
            Choice::exact(SpawnAction::BurstToLimit).weight(1),
            Choice::exact(SpawnAction::DropAndVerifyCleanup).weight(1),
        ];
        for (&slot, c) in &w.state.children {
            out.push(Choice::exact(SpawnAction::Poll { slot }).weight(2));
            if matches!(c.kind, Kind::Echo) {
                out.push(
                    Choice::exact(SpawnAction::Write {
                        slot,
                        line: format!("m-{}", w.state.seq),
                    })
                    .weight(2),
                );
                if c.stdin_open {
                    out.push(Choice::exact(SpawnAction::CloseStdin { slot }).weight(2));
                }
            }
            let ms = if c.stdin_open && matches!(c.kind, Kind::Echo) && !c.killed {
                15
            } else {
                1_000
            };
            out.push(
                Choice::exact(SpawnAction::Wait {
                    slot,
                    timeout_ms: ms,
                })
                .weight(2),
            );
            if !c.killed && c.exited_seen.is_none() {
                out.push(Choice::exact(SpawnAction::Kill { slot }).weight(1));
            }
        }
        out
    }

    fn act(&self, w: &mut World<'_, Self::State>, action: Self::Action) -> Result<(), Failure> {
        w.state.seq += 1;
        w.send("spawn", action);
        Ok(())
    }

    fn reply(
        &self,
        w: &mut World<'_, Self::State>,
        sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let action: SpawnAction = sent.decode()?;
        match action {
            SpawnAction::SpawnEcho => {
                if reply.get("ok").and_then(Value::as_bool) == Some(true)
                    && let Some(slot) = reply.get("slot").and_then(Value::as_u64)
                {
                    w.state.children.insert(
                        slot,
                        ChildModel {
                            kind: Kind::Echo,
                            stdin_open: true,
                            killed: false,
                            exited_seen: None,
                            expected_out: vec![],
                            expected_err: vec![],
                            seen_out: vec![],
                            seen_err: vec![],
                        },
                    );
                }
            }
            SpawnAction::SpawnQuick { tag, err_tag, code } => {
                if reply.get("ok").and_then(Value::as_bool) == Some(true)
                    && let Some(slot) = reply.get("slot").and_then(Value::as_u64)
                {
                    w.state.children.insert(
                        slot,
                        ChildModel {
                            kind: Kind::Quick { code },
                            stdin_open: false,
                            killed: false,
                            exited_seen: None,
                            expected_out: vec![tag],
                            expected_err: vec![err_tag],
                            seen_out: vec![],
                            seen_err: vec![],
                        },
                    );
                }
            }
            SpawnAction::Write { slot, line } => {
                let wrote = reply.get("wrote").and_then(Value::as_bool).unwrap_or(false);
                if let Some(c) = w.state.children.get_mut(&slot) {
                    if !c.stdin_open || c.killed || c.exited_seen.is_some() {
                        if wrote {
                            return Err(Failure::assert("write_closed", "wrote to closed child"));
                        }
                    } else if wrote {
                        c.expected_out.push(line);
                    }
                }
            }
            SpawnAction::CloseStdin { slot } => {
                if let Some(c) = w.state.children.get_mut(&slot) {
                    c.stdin_open = false;
                }
            }
            SpawnAction::Poll { slot } => {
                if reply.get("elapsed_ms").and_then(Value::as_u64).unwrap_or(0) > 500 {
                    return Err(Failure::assert("poll_nonblocking", "poll blocked >500ms"));
                }
                let PollSnap {
                    exited,
                    status,
                    out,
                    err,
                } = check_poll_shape(reply.get("poll").unwrap_or(&Value::Null))?;
                if let Some(c) = w.state.children.get_mut(&slot) {
                    if let Some(prev) = c.exited_seen
                        && (!exited || (status != Some(prev) && status != Some(-1)))
                    {
                        return Err(Failure::assert(
                            "exit_sticky",
                            format!("regressed from {prev}"),
                        ));
                    }
                    if exited {
                        c.exited_seen = status;
                    }
                    c.seen_out.extend(out);
                    c.seen_err.extend(err);
                    if !c.expected_out.starts_with(&c.seen_out) {
                        return Err(Failure::mismatch(
                            "stdout_order",
                            &c.expected_out,
                            &c.seen_out,
                        ));
                    }
                    if !c.expected_err.starts_with(&c.seen_err) {
                        return Err(Failure::mismatch(
                            "stderr_order",
                            &c.expected_err,
                            &c.seen_err,
                        ));
                    }
                }
            }
            SpawnAction::Wait { slot, .. } => {
                let PollSnap {
                    exited,
                    status,
                    out,
                    err,
                } = check_poll_shape(reply.get("poll").unwrap_or(&Value::Null))?;
                if let Some(c) = w.state.children.get_mut(&slot) {
                    c.seen_out.extend(out);
                    c.seen_err.extend(err);
                    if exited {
                        c.exited_seen = status;
                    }
                    if let Kind::Quick { code } = c.kind
                        && !c.killed
                        && status != Some(-1)
                    {
                        if !exited || status != Some(code) {
                            return Err(Failure::mismatch("quick_exit", code, status));
                        }
                        if c.seen_out != c.expected_out {
                            return Err(Failure::mismatch(
                                "wait_stdout",
                                &c.expected_out,
                                &c.seen_out,
                            ));
                        }
                        if c.seen_err != c.expected_err {
                            return Err(Failure::mismatch(
                                "wait_stderr",
                                &c.expected_err,
                                &c.seen_err,
                            ));
                        }
                    }
                    if matches!(c.kind, Kind::Echo)
                        && !c.stdin_open
                        && !c.killed
                        && status != Some(-1)
                    {
                        if !exited || status != Some(0) {
                            return Err(Failure::mismatch("echo_exit", 0, status));
                        }
                        if c.seen_out != c.expected_out {
                            return Err(Failure::mismatch(
                                "echo_stdout",
                                &c.expected_out,
                                &c.seen_out,
                            ));
                        }
                    }
                }
            }
            SpawnAction::Kill { slot } => {
                if let Some(c) = w.state.children.get_mut(&slot) {
                    c.killed = true;
                    c.stdin_open = false;
                }
            }
            SpawnAction::BurstToLimit => {
                let slots = reply
                    .get("slots")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if slots.len() > 16 || reply.get("error").and_then(Value::as_str).is_none() {
                    return Err(Failure::assert(
                        "concurrency_cap",
                        format!("bad burst: {reply}"),
                    ));
                }
                for s in slots.into_iter().filter_map(|v| v.as_u64()) {
                    w.state.children.insert(
                        s,
                        ChildModel {
                            kind: Kind::Echo,
                            stdin_open: true,
                            killed: false,
                            exited_seen: None,
                            expected_out: vec![],
                            expected_err: vec![],
                            seen_out: vec![],
                            seen_err: vec![],
                        },
                    );
                }
            }
            SpawnAction::SpawnAndWaitBurst { tag, err_tag, code } => {
                for (i, item) in reply
                    .get("results")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    let PollSnap {
                        exited,
                        status,
                        out,
                        err,
                    } = check_poll_shape(item)?;
                    if !exited || status != Some(code) {
                        return Err(Failure::mismatch("imm_exit", code, status));
                    }
                    if out != vec![format!("{tag}-{i}")] {
                        return Err(Failure::mismatch("imm_out", format!("{tag}-{i}"), out));
                    }
                    if err != vec![format!("{err_tag}-{i}")] {
                        return Err(Failure::mismatch("imm_err", format!("{err_tag}-{i}"), err));
                    }
                }
                for seq in reply
                    .get("seqRes")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let PollSnap {
                        exited,
                        status,
                        out,
                        ..
                    } = check_poll_shape(seq)?;
                    if !exited || status != Some(0) {
                        return Err(Failure::mismatch("seq_exit", 0, status));
                    }
                    if out.len() != 120 {
                        return Err(Failure::mismatch("seq_complete_lines", 120usize, out.len()));
                    }
                }
            }
            SpawnAction::GrandchildPipeWait => {
                if reply.get("elapsed_ms").and_then(Value::as_u64).unwrap_or(0) > 1_000 {
                    return Err(Failure::assert(
                        "wait_deadline",
                        "wait hung on grandchild open pipe",
                    ));
                }
                if reply.get("ok").and_then(Value::as_bool) == Some(true) {
                    let PollSnap { exited, status, .. } =
                        check_poll_shape(reply.get("poll").unwrap_or(&Value::Null))?;
                    if !exited || status != Some(0) {
                        return Err(Failure::mismatch("gc_pipe_exit", 0, status));
                    }
                }
            }
            SpawnAction::SpawnInvalid => {
                if reply.get("rejected").and_then(Value::as_bool) != Some(true) {
                    return Err(Failure::assert("invalid_argv", "empty argv accepted"));
                }
            }
            SpawnAction::DropAndVerifyCleanup => {
                if reply.get("alive_after").and_then(Value::as_bool) == Some(true) {
                    return Err(Failure::assert(
                        "drop_cleanup",
                        "grandchild survived VM drop",
                    ));
                }
                w.state.children.clear();
            }
        }
        Ok(())
    }
}
