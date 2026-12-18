//! Streaming subprocess handles for `@gary/exec.spawn` with `\r`/`\n` line splitting,
//! non-blocking `poll()`, stdin writing, and automatic process-group cleanup on VM drop.

use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rune_psychoscript::{Data, Host, HostCtx, Val};

const MAX_BUFFERED_LINES: usize = 512;
const MAX_LINE_BYTES: usize = 64 * 1024;
const MAX_CONCURRENT_CHILDREN: usize = 16;

/// Parses a non-empty `string[]` argv argument shared by `@gary/exec.exec` and `@gary/exec.spawn`.
pub(crate) fn parse_argv(
    ctx: &mut HostCtx<'_>,
    arg: Val,
    fn_name: &str,
) -> Result<(String, Vec<String>), Val> {
    let argv_json = Data::from_val(ctx, arg).to_json();
    let Some(arr) = argv_json.as_array() else {
        return Err(ctx.type_error(&format!("{fn_name} expects a non-empty string[] argv")));
    };
    let mut argv = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(s) = item.as_str() else {
            return Err(ctx.type_error(&format!("{fn_name} argv elements must be strings")));
        };
        argv.push(s.to_owned());
    }
    let Some((prog, rest)) = argv.split_first() else {
        return Err(ctx.error(&format!("{fn_name} argv must not be empty")));
    };
    Ok((prog.clone(), rest.to_vec()))
}

/// Terminates an entire Unix process group (`-pgid`) so grandchild processes never orphan.
pub(crate) fn terminate_process_group(pgid: u32) {
    drop(
        Command::new("/bin/kill")
            .args(["-9", &format!("-{pgid}")])
            .status(),
    );
}

fn exited_fallback() -> serde_json::Value {
    serde_json::json!({
        "stdout": [],
        "stderr": [],
        "exited": true,
        "status": -1
    })
}

struct LineQueue {
    lines: VecDeque<String>,
}

impl LineQueue {
    fn new() -> Self {
        Self {
            lines: VecDeque::new(),
        }
    }

    fn push(&mut self, line: String) {
        if self.lines.len() >= MAX_BUFFERED_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    fn drain_all(&mut self) -> Vec<String> {
        self.lines.drain(..).collect()
    }
}

fn spawn_line_reader<R: Read + Send + 'static>(
    mut reader: R,
    queue: Arc<Mutex<LineQueue>>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let mut pending = Vec::<u8>::new();
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    for &b in &buf[..n] {
                        if b == b'\n' || b == b'\r' {
                            if !pending.is_empty() {
                                let line = String::from_utf8_lossy(&pending).into_owned();
                                pending.clear();
                                if let Ok(mut q) = queue.lock() {
                                    q.push(line);
                                }
                            }
                        } else if pending.len() < MAX_LINE_BYTES {
                            pending.push(b);
                        }
                    }
                }
                Err(_) => break,
            }
        }
        if !pending.is_empty() {
            let line = String::from_utf8_lossy(&pending).into_owned();
            if let Ok(mut q) = queue.lock() {
                q.push(line);
            }
        }
    })
}

struct SpawnedChild {
    child: Child,
    pgid: u32,
    stdin: Option<ChildStdin>,
    stdout: Arc<Mutex<LineQueue>>,
    stderr: Arc<Mutex<LineQueue>>,
    stdout_thread: Option<JoinHandle<()>>,
    stderr_thread: Option<JoinHandle<()>>,
    exit_status: Option<i32>,
}

impl SpawnedChild {
    fn join_readers(&mut self) {
        if let Some(h) = self.stdout_thread.take() {
            drop(h.join());
        }
        if let Some(h) = self.stderr_thread.take() {
            drop(h.join());
        }
    }

    fn refresh_exit(&mut self) {
        if self.exit_status.is_some() {
            return;
        }
        if let Ok(Some(st)) = self.child.try_wait() {
            self.exit_status = Some(st.code().unwrap_or(-1));
            self.join_readers();
        }
    }

    fn kill_and_reap(&mut self) {
        self.stdin = None;
        if self.exit_status.is_some() {
            self.join_readers();
            return;
        }
        terminate_process_group(self.pgid);
        drop(self.child.kill());
        self.exit_status = Some(self.child.wait().ok().and_then(|s| s.code()).unwrap_or(-1));
        self.join_readers();
    }

    fn drain_poll(&mut self) -> serde_json::Value {
        self.refresh_exit();
        let stdout = self
            .stdout
            .lock()
            .map(|mut q| q.drain_all())
            .unwrap_or_default();
        let stderr = self
            .stderr
            .lock()
            .map(|mut q| q.drain_all())
            .unwrap_or_default();
        serde_json::json!({
            "stdout": stdout,
            "stderr": stderr,
            "exited": self.exit_status.is_some(),
            "status": self.exit_status,
        })
    }
}

struct SpawnTable {
    next_id: u64,
    children: BTreeMap<u64, SpawnedChild>,
}

impl SpawnTable {
    fn new() -> Self {
        Self {
            next_id: 1,
            children: BTreeMap::new(),
        }
    }

    fn reap_finished_if_full(&mut self) {
        if self.children.len() < MAX_CONCURRENT_CHILDREN {
            return;
        }
        for child in self.children.values_mut() {
            child.refresh_exit();
        }
        self.children.retain(|_, c| c.exit_status.is_none());
    }
}

impl Drop for SpawnTable {
    fn drop(&mut self) {
        for child in self.children.values_mut() {
            child.kill_and_reap();
        }
    }
}

/// Builds the `exec.spawn(argv, opts?)` host function backed by a per-VM process table that
/// automatically terminates any live child process groups when the VM drops.
pub(crate) fn make_spawn_fn(host: &mut Host<'_>) -> Val {
    let table = Arc::new(Mutex::new(SpawnTable::new()));
    host.ctx().new_local_fn("spawn", move |ctx, args| {
        let (prog, rest) = parse_argv(ctx, args.get(0), "exec.spawn")?;

        let opts = Data::from_val(ctx, args.get(1)).to_json();
        let mut cmd = Command::new(&prog);
        cmd.args(&rest)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(cwd) = opts.get("cwd").and_then(serde_json::Value::as_str)
            && !cwd.is_empty()
        {
            cmd.current_dir(cwd);
        }
        if let Some(env_obj) = opts.get("env").and_then(serde_json::Value::as_object) {
            for (k, v) in env_obj {
                if let Some(vs) = v.as_str() {
                    cmd.env(k, vs);
                }
            }
        }

        let mut guard = table
            .lock()
            .map_err(|_| ctx.error("exec.spawn table lock poisoned"))?;
        guard.reap_finished_if_full();
        if guard.children.len() >= MAX_CONCURRENT_CHILDREN {
            return Err(ctx.error("exec.spawn reached concurrent process limit (16)"));
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| ctx.error(&format!("exec.spawn failed: {e}")))?;
        let pgid = child.id();
        let stdin = child.stdin.take();
        let stdout_q = Arc::new(Mutex::new(LineQueue::new()));
        let stderr_q = Arc::new(Mutex::new(LineQueue::new()));
        let stdout_thread = child
            .stdout
            .take()
            .map(|out| spawn_line_reader(out, Arc::clone(&stdout_q)));
        let stderr_thread = child
            .stderr
            .take()
            .map(|err| spawn_line_reader(err, Arc::clone(&stderr_q)));

        let id = guard.next_id;
        guard.next_id = guard.next_id.saturating_add(1);
        guard.children.insert(
            id,
            SpawnedChild {
                child,
                pgid,
                stdin,
                stdout: stdout_q,
                stderr: stderr_q,
                stdout_thread,
                stderr_thread,
                exit_status: None,
            },
        );
        drop(guard);

        let handle = ctx.new_object(6);
        let id_val = Data::from(id as f64).to_val(ctx);
        ctx.obj_set_str(handle, "id", id_val);

        let t_write = Arc::clone(&table);
        let write_fn = ctx.new_local_fn("write", move |ctx, args| {
            let Some(text) = ctx.as_str(args.get(0)) else {
                return Err(ctx.type_error("process.write expects a string"));
            };
            let Ok(mut g) = t_write.lock() else {
                return Ok(Val::from(false));
            };
            let ok = g
                .children
                .get_mut(&id)
                .and_then(|c| c.stdin.as_mut())
                .is_some_and(|w| w.write_all(text.as_bytes()).is_ok() && w.flush().is_ok());
            Ok(Val::from(ok))
        });

        let t_close = Arc::clone(&table);
        let close_fn = ctx.new_local_fn("closeStdin", move |_ctx, _args| {
            if let Ok(mut g) = t_close.lock()
                && let Some(c) = g.children.get_mut(&id)
            {
                c.stdin = None;
            }
            Ok(Val::UNDEFINED)
        });

        let t_poll = Arc::clone(&table);
        let poll_fn = ctx.new_local_fn("poll", move |ctx, _args| {
            let snap = t_poll
                .lock()
                .ok()
                .and_then(|mut g| g.children.get_mut(&id).map(SpawnedChild::drain_poll))
                .unwrap_or_else(exited_fallback);
            Ok(Data::from_json(&snap).to_val(ctx))
        });

        let t_wait = Arc::clone(&table);
        let wait_fn = ctx.new_local_fn("wait", move |ctx, args| {
            let timeout_ms = Data::from_val(ctx, args.get(0))
                .as_i64()
                .map_or(5_000, |v| v.clamp(10, 30_000) as u64);
            #[expect(
                clippy::disallowed_methods,
                reason = "exec.spawn wait enforces bounded timeout against monotonic clock"
            )]
            let deadline = Instant::now() + Duration::from_millis(timeout_ms);
            loop {
                let done = t_wait
                    .lock()
                    .ok()
                    .and_then(|mut g| {
                        g.children.get_mut(&id).map(|c| {
                            c.refresh_exit();
                            c.exit_status.is_some()
                        })
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
                #[expect(
                    clippy::disallowed_methods,
                    reason = "exec.spawn wait checks bounded deadline"
                )]
                if Instant::now() >= deadline {
                    break;
                }
                #[expect(
                    clippy::disallowed_methods,
                    reason = "exec.spawn wait polls exit without busy spinning"
                )]
                thread::sleep(Duration::from_millis(5));
            }
            let snap = t_wait
                .lock()
                .ok()
                .and_then(|mut g| g.children.get_mut(&id).map(SpawnedChild::drain_poll))
                .unwrap_or_else(exited_fallback);
            Ok(Data::from_json(&snap).to_val(ctx))
        });

        let t_kill = Arc::clone(&table);
        let kill_fn = ctx.new_local_fn("kill", move |_ctx, _args| {
            if let Ok(mut g) = t_kill.lock()
                && let Some(c) = g.children.get_mut(&id)
            {
                c.kill_and_reap();
            }
            Ok(Val::UNDEFINED)
        });

        ctx.obj_set_str(handle, "write", write_fn);
        ctx.obj_set_str(handle, "closeStdin", close_fn);
        ctx.obj_set_str(handle, "poll", poll_fn);
        ctx.obj_set_str(handle, "wait", wait_fn);
        ctx.obj_set_str(handle, "kill", kill_fn);
        Ok(handle)
    })
}
