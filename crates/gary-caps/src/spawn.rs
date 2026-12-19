//! Streaming subprocess handles for `@gary/exec.spawn` with `\r`/`\n` line splitting,
//! non-blocking `poll()`, stdin writing, and automatic process-group cleanup on VM drop.

use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gary_types::{InvariantViolation, ensure};
use rune_psychoscript::{Host, HostCtx, Val};

const MAX_BUFFERED_LINES: usize = 512;
const MAX_LINE_BYTES: usize = 64 * 1024;
const MAX_CONCURRENT_CHILDREN: usize = 16;
const SUBJECT: &str = "SpawnedChild";

/// Parses a non-empty `string[]` argv argument shared by `@gary/exec.exec` and `@gary/exec.spawn`.
pub(crate) fn parse_argv(
    ctx: &mut HostCtx<'_>,
    arg: Val,
    fn_name: &str,
) -> Result<(String, Vec<String>), Val> {
    if !ctx.is_array(arg) {
        return Err(ctx.type_error(&format!("{fn_name} expects a non-empty string[] argv")));
    }
    let len = ctx.array_len(arg).unwrap_or(0);
    if len == 0 {
        return Err(ctx.error(&format!("{fn_name} argv must not be empty")));
    }
    let mut iter = 0..len;
    let Some(first_index) = iter.next() else {
        return Err(ctx.error(&format!("{fn_name} argv must not be empty")));
    };
    let first = ctx.array_get(arg, first_index).unwrap_or(Val::UNDEFINED);
    let Some(prog) = ctx.with_str(first, |s| s.to_owned()) else {
        return Err(ctx.type_error(&format!("{fn_name} argv elements must be strings")));
    };
    let mut rest = Vec::with_capacity(len.saturating_sub(1));
    for index in iter {
        let item = ctx.array_get(arg, index).unwrap_or(Val::UNDEFINED);
        let Some(text) = ctx.with_str(item, |s| s.to_owned()) else {
            return Err(ctx.type_error(&format!("{fn_name} argv elements must be strings")));
        };
        rest.push(text);
    }
    Ok((prog, rest))
}

/// Terminates an entire Unix process group (`-pgid`) so grandchild processes never orphan.
pub(crate) fn terminate_process_group(pgid: u32) {
    drop(
        Command::new("/bin/kill")
            .args(["-9", &format!("-{pgid}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    );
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
        push_bounded(&mut self.lines, line);
    }

    fn drain_into(&mut self, out: &mut VecDeque<String>) {
        while let Some(line) = self.lines.pop_front() {
            push_bounded(out, line);
        }
    }

    fn drain_all(&mut self) -> Vec<String> {
        self.lines.drain(..).collect()
    }
}

fn push_bounded(queue: &mut VecDeque<String>, line: String) {
    if queue.len() >= MAX_BUFFERED_LINES {
        queue.pop_front();
    }
    queue.push_back(line);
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

struct ReaderSet {
    stdout_rx: Arc<Mutex<LineQueue>>,
    stderr_rx: Arc<Mutex<LineQueue>>,
    stdout_thread: Option<JoinHandle<()>>,
    stderr_thread: Option<JoinHandle<()>>,
}

impl ReaderSet {
    fn drain_into_unread(
        &mut self,
        unread_stdout: &mut VecDeque<String>,
        unread_stderr: &mut VecDeque<String>,
    ) {
        if let Ok(mut queue) = self.stdout_rx.lock() {
            queue.drain_into(unread_stdout);
        }
        if let Ok(mut queue) = self.stderr_rx.lock() {
            queue.drain_into(unread_stderr);
        }
    }

    fn drain_all(&self) -> (Vec<String>, Vec<String>) {
        let stdout = self
            .stdout_rx
            .lock()
            .map(|mut queue| queue.drain_all())
            .unwrap_or_default();
        let stderr = self
            .stderr_rx
            .lock()
            .map(|mut queue| queue.drain_all())
            .unwrap_or_default();
        (stdout, stderr)
    }

    fn join_finished(&mut self) {
        if self
            .stdout_thread
            .as_ref()
            .is_some_and(|handle| handle.is_finished())
            && let Some(handle) = self.stdout_thread.take()
        {
            drop(handle.join());
        }
        if self
            .stderr_thread
            .as_ref()
            .is_some_and(|handle| handle.is_finished())
            && let Some(handle) = self.stderr_thread.take()
        {
            drop(handle.join());
        }
    }

    fn readers_finished(&self) -> bool {
        self.stdout_thread
            .as_ref()
            .is_none_or(|handle| handle.is_finished())
            && self
                .stderr_thread
                .as_ref()
                .is_none_or(|handle| handle.is_finished())
    }

    fn join_all(&mut self) {
        if let Some(handle) = self.stdout_thread.take() {
            drop(handle.join());
        }
        if let Some(handle) = self.stderr_thread.take() {
            drop(handle.join());
        }
    }

    fn queues_healthy(&self) -> bool {
        !self.stdout_rx.is_poisoned() && !self.stderr_rx.is_poisoned()
    }
}

/// Explicit subprocess lifecycle.
///
/// `Running` owns the live child, stdin, and reader set; observing exit moves to `Exited`
/// with the exit status, retained readers, and unread line buffers without joining blocked
/// readers. `Closed` is the terminal placeholder with no live handles. Kill and drop always
/// terminate the process group before joining readers.
enum ChildPhase {
    Running {
        child: Child,
        stdin: Option<ChildStdin>,
        readers: ReaderSet,
    },
    Exited {
        status: i32,
        readers: ReaderSet,
        unread_stdout: VecDeque<String>,
        unread_stderr: VecDeque<String>,
    },
    Closed,
}

struct SpawnedChild {
    pgid: u32,
    phase: ChildPhase,
}

impl SpawnedChild {
    fn new(
        child: Child,
        stdin: Option<ChildStdin>,
        stdout_rx: Arc<Mutex<LineQueue>>,
        stderr_rx: Arc<Mutex<LineQueue>>,
        stdout_thread: Option<JoinHandle<()>>,
        stderr_thread: Option<JoinHandle<()>>,
    ) -> Self {
        let pgid = child.id();
        Self {
            pgid,
            phase: ChildPhase::Running {
                child,
                stdin,
                readers: ReaderSet {
                    stdout_rx,
                    stderr_rx,
                    stdout_thread,
                    stderr_thread,
                },
            },
        }
    }

    fn check_invariants(&self) -> Result<(), InvariantViolation> {
        ensure(self.pgid != 0, SUBJECT, || {
            "pgid must be non-zero".to_owned()
        })?;
        match &self.phase {
            ChildPhase::Running { child, readers, .. } => {
                ensure(child.id() == self.pgid, SUBJECT, || {
                    format!(
                        "running child id {} diverged from pgid {}",
                        child.id(),
                        self.pgid
                    )
                })?;
                ensure(readers.queues_healthy(), SUBJECT, || {
                    "line queue mutex poisoned".to_owned()
                })?;
                Ok(())
            }
            ChildPhase::Exited {
                readers,
                unread_stdout,
                unread_stderr,
                ..
            } => {
                ensure(readers.queues_healthy(), SUBJECT, || {
                    "line queue mutex poisoned".to_owned()
                })?;
                ensure(unread_stdout.len() <= MAX_BUFFERED_LINES, SUBJECT, || {
                    format!("unread stdout exceeded {MAX_BUFFERED_LINES} lines")
                })?;
                ensure(unread_stderr.len() <= MAX_BUFFERED_LINES, SUBJECT, || {
                    format!("unread stderr exceeded {MAX_BUFFERED_LINES} lines")
                })?;
                Ok(())
            }
            ChildPhase::Closed => Ok(()),
        }
    }

    fn refresh_exit(&mut self) {
        let status = match &mut self.phase {
            ChildPhase::Running { child, .. } => match child.try_wait() {
                Ok(Some(status)) => Some(status.code().unwrap_or(-1)),
                _ => None,
            },
            ChildPhase::Exited { .. } | ChildPhase::Closed => None,
        };
        let Some(status) = status else {
            return;
        };
        let old = std::mem::replace(&mut self.phase, ChildPhase::Closed);
        if let ChildPhase::Running {
            stdin, mut readers, ..
        } = old
        {
            drop(stdin);
            let mut unread_stdout = VecDeque::new();
            let mut unread_stderr = VecDeque::new();
            readers.join_finished();
            readers.drain_into_unread(&mut unread_stdout, &mut unread_stderr);
            self.phase = ChildPhase::Exited {
                status,
                readers,
                unread_stdout,
                unread_stderr,
            };
        }
    }

    fn stdin_mut(&mut self) -> Option<&mut ChildStdin> {
        match &mut self.phase {
            ChildPhase::Running { stdin, .. } => stdin.as_mut(),
            ChildPhase::Exited { .. } | ChildPhase::Closed => None,
        }
    }

    fn close_stdin(&mut self) {
        if let ChildPhase::Running { stdin, .. } = &mut self.phase {
            *stdin = None;
        }
    }

    fn is_exited(&self) -> bool {
        !matches!(self.phase, ChildPhase::Running { .. })
    }

    fn readers_finished(&mut self) -> bool {
        match &mut self.phase {
            ChildPhase::Running { .. } => false,
            ChildPhase::Exited { readers, .. } => {
                readers.join_finished();
                readers.readers_finished()
            }
            ChildPhase::Closed => true,
        }
    }

    fn can_evict(&mut self) -> bool {
        self.refresh_exit();
        match &mut self.phase {
            ChildPhase::Running { .. } => false,
            ChildPhase::Exited {
                readers,
                unread_stdout,
                unread_stderr,
                ..
            } => {
                readers.join_finished();
                let finished = readers.readers_finished();
                readers.drain_into_unread(unread_stdout, unread_stderr);
                finished && unread_stdout.is_empty() && unread_stderr.is_empty()
            }
            ChildPhase::Closed => true,
        }
    }

    fn poll(&mut self) -> SpawnPoll {
        self.refresh_exit();
        if self.check_invariants().is_err() {
            return SpawnPoll::fallback();
        }
        match &mut self.phase {
            ChildPhase::Running { readers, .. } => {
                readers.join_finished();
                let (stdout, stderr) = readers.drain_all();
                SpawnPoll {
                    stdout,
                    stderr,
                    exited: false,
                    status: None,
                }
            }
            ChildPhase::Exited {
                status,
                readers,
                unread_stdout,
                unread_stderr,
            } => {
                readers.join_finished();
                readers.drain_into_unread(unread_stdout, unread_stderr);
                let stdout = unread_stdout.drain(..).collect();
                let stderr = unread_stderr.drain(..).collect();
                SpawnPoll {
                    stdout,
                    stderr,
                    exited: true,
                    status: Some(*status),
                }
            }
            ChildPhase::Closed => SpawnPoll::fallback(),
        }
    }

    fn kill_and_reap(&mut self) {
        terminate_process_group(self.pgid);
        let old = std::mem::replace(&mut self.phase, ChildPhase::Closed);
        match old {
            ChildPhase::Running {
                mut child,
                stdin,
                mut readers,
            } => {
                drop(stdin);
                drop(child.kill());
                let status = child
                    .wait()
                    .ok()
                    .and_then(|status| status.code())
                    .unwrap_or(-1);
                readers.join_all();
                let mut unread_stdout = VecDeque::new();
                let mut unread_stderr = VecDeque::new();
                readers.drain_into_unread(&mut unread_stdout, &mut unread_stderr);
                self.phase = ChildPhase::Exited {
                    status,
                    readers,
                    unread_stdout,
                    unread_stderr,
                };
            }
            ChildPhase::Exited {
                status,
                mut readers,
                mut unread_stdout,
                mut unread_stderr,
            } => {
                readers.join_all();
                readers.drain_into_unread(&mut unread_stdout, &mut unread_stderr);
                self.phase = ChildPhase::Exited {
                    status,
                    readers,
                    unread_stdout,
                    unread_stderr,
                };
            }
            ChildPhase::Closed => {
                self.phase = ChildPhase::Closed;
            }
        }
    }
}

struct SpawnPoll {
    stdout: Vec<String>,
    stderr: Vec<String>,
    exited: bool,
    status: Option<i32>,
}

impl SpawnPoll {
    fn fallback() -> Self {
        Self {
            stdout: Vec::new(),
            stderr: Vec::new(),
            exited: true,
            status: Some(-1),
        }
    }

    fn into_val(self, ctx: &mut HostCtx<'_>) -> Val {
        let out = ctx.new_object(4);
        let stdout = string_array(ctx, &self.stdout);
        let stderr = string_array(ctx, &self.stderr);
        let exited = Val::from(self.exited);
        let status = self.status.map_or(Val::NULL, Val::from);
        ctx.obj_set_str(out, "stdout", stdout);
        ctx.obj_set_str(out, "stderr", stderr);
        ctx.obj_set_str(out, "exited", exited);
        ctx.obj_set_str(out, "status", status);
        out
    }
}

fn string_array(ctx: &mut HostCtx<'_>, items: &[String]) -> Val {
    let arr = ctx.new_array(items.len());
    for item in items {
        let text = ctx.new_str(item);
        ctx.array_push(arr, text);
    }
    arr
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
        self.children.retain(|_, child| {
            if child.can_evict() {
                child.kill_and_reap();
                false
            } else {
                true
            }
        });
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

        let opts = args.get(1);
        let mut cmd = Command::new(&prog);
        cmd.args(&rest)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(cwd_val) = ctx.obj_get_str(opts, "cwd") {
            ctx.with_str(cwd_val, |cwd| {
                if !cwd.is_empty() {
                    cmd.current_dir(cwd);
                }
            });
        }
        if let Some(env_val) = ctx.obj_get_str(opts, "env")
            && ctx.is_plain_object(env_val)
        {
            ctx.obj_for_each(env_val, |key, value| {
                ctx.with_str(value, |text| {
                    cmd.env(key, text);
                });
            });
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
            SpawnedChild::new(
                child,
                stdin,
                stdout_q,
                stderr_q,
                stdout_thread,
                stderr_thread,
            ),
        );
        drop(guard);

        let handle = ctx.new_object(6);
        let id_val = Val::from(id);
        ctx.obj_set_str(handle, "id", id_val);

        let t_write = Arc::clone(&table);
        let write_fn = ctx.new_local_fn("write", move |ctx, args| {
            let wrote = ctx.with_str(args.get(0), |text| {
                let Ok(mut guard) = t_write.lock() else {
                    return false;
                };
                guard
                    .children
                    .get_mut(&id)
                    .and_then(SpawnedChild::stdin_mut)
                    .is_some_and(|stdin| {
                        stdin.write_all(text.as_bytes()).is_ok() && stdin.flush().is_ok()
                    })
            });
            match wrote {
                Some(ok) => Ok(Val::from(ok)),
                None => Err(ctx.type_error("process.write expects a string")),
            }
        });

        let t_close = Arc::clone(&table);
        let close_fn = ctx.new_local_fn("closeStdin", move |_ctx, _args| {
            if let Ok(mut guard) = t_close.lock()
                && let Some(child) = guard.children.get_mut(&id)
            {
                child.close_stdin();
            }
            Ok(Val::UNDEFINED)
        });

        let t_poll = Arc::clone(&table);
        let poll_fn = ctx.new_local_fn("poll", move |ctx, _args| {
            let snap = t_poll
                .lock()
                .ok()
                .and_then(|mut guard| guard.children.get_mut(&id).map(SpawnedChild::poll))
                .unwrap_or_else(SpawnPoll::fallback);
            Ok(snap.into_val(ctx))
        });

        let t_wait = Arc::clone(&table);
        let wait_fn = ctx.new_local_fn("wait", move |ctx, args| {
            let timeout_ms = args
                .get(0)
                .as_i64()
                .map_or(5_000, |value| value.clamp(10, 30_000) as u64);
            #[expect(
                clippy::disallowed_methods,
                reason = "exec.spawn wait enforces bounded timeout against monotonic clock"
            )]
            let deadline = Instant::now() + Duration::from_millis(timeout_ms);
            let mut drain_deadline: Option<Instant> = None;
            loop {
                let (exited, readers_done) = t_wait
                    .lock()
                    .ok()
                    .and_then(|mut guard| {
                        guard.children.get_mut(&id).map(|child| {
                            child.refresh_exit();
                            (child.is_exited(), child.readers_finished())
                        })
                    })
                    .unwrap_or((true, true));
                if exited && readers_done {
                    break;
                }
                #[expect(
                    clippy::disallowed_methods,
                    reason = "exec.spawn wait checks bounded deadline"
                )]
                let now = Instant::now();
                if exited {
                    let cap = *drain_deadline
                        .get_or_insert_with(|| (now + Duration::from_millis(50)).min(deadline));
                    if now >= cap {
                        break;
                    }
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "exec.spawn wait gives readers brief grace to drain exited pipe"
                    )]
                    thread::sleep(Duration::from_millis(1));
                } else {
                    if now >= deadline {
                        break;
                    }
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "exec.spawn wait polls exit without busy spinning"
                    )]
                    thread::sleep(Duration::from_millis(5));
                }
            }
            let snap = t_wait
                .lock()
                .ok()
                .and_then(|mut guard| guard.children.get_mut(&id).map(SpawnedChild::poll))
                .unwrap_or_else(SpawnPoll::fallback);
            Ok(snap.into_val(ctx))
        });

        let t_kill = Arc::clone(&table);
        let kill_fn = ctx.new_local_fn("kill", move |_ctx, _args| {
            if let Ok(mut guard) = t_kill.lock()
                && let Some(child) = guard.children.get_mut(&id)
            {
                child.kill_and_reap();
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
