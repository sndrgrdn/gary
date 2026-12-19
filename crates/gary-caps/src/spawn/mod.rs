//! Streaming subprocess handles for `@gary/exec.spawn` with `\r`/`\n` line splitting,
//! non-blocking `poll()`, stdin writing, and automatic process-group cleanup on VM drop.

use std::collections::{BTreeMap, VecDeque};
use std::io::Read;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, Weak};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use gary_types::{InvariantViolation, ensure};
use rune_psychoscript::{Completer, Data};

const MAX_BUFFERED_LINES: usize = 512;
const MAX_LINE_BYTES: usize = 64 * 1024;
const MAX_CONCURRENT_CHILDREN: usize = 16;
const SUBJECT: &str = "SpawnedChild";

mod bindings;

pub(crate) use bindings::{
    make_spawn_fn, parse_argv, resolve_program_in_path, resolve_spawn_path_from_env,
};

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
    on_event: Arc<dyn Fn(bool) + Send + Sync>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let mut pending = Vec::<u8>::new();
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let mut pushed_any = false;
                    for &b in &buf[..n] {
                        if b == b'\n' || b == b'\r' {
                            if !pending.is_empty() {
                                let line = String::from_utf8_lossy(&pending).into_owned();
                                pending.clear();
                                if let Ok(mut q) = queue.lock() {
                                    q.push(line);
                                    pushed_any = true;
                                }
                            }
                        } else if pending.len() < MAX_LINE_BYTES {
                            pending.push(b);
                        }
                    }
                    if pushed_any {
                        on_event(false);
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
        on_event(true);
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

    fn take_threads(&mut self) -> Vec<JoinHandle<()>> {
        let mut out = Vec::with_capacity(2);
        if let Some(handle) = self.stdout_thread.take() {
            out.push(handle);
        }
        if let Some(handle) = self.stderr_thread.take() {
            out.push(handle);
        }
        out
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
    waiter: Option<Completer>,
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
            waiter: None,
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

    fn poll_if_ready(&mut self) -> Option<SpawnPoll> {
        let snap = self.poll();
        if snap.is_ready() { Some(snap) } else { None }
    }

    fn has_live_waiter(&mut self) -> bool {
        if let Some(waiter) = self.waiter.as_ref()
            && !waiter.is_live()
        {
            self.waiter = None;
        }
        self.waiter.is_some()
    }

    fn kill_and_detach(&mut self) -> (Vec<JoinHandle<()>>, Option<(Completer, SpawnPoll)>) {
        terminate_process_group(self.pgid);
        let old = std::mem::replace(&mut self.phase, ChildPhase::Closed);
        let mut threads = Vec::new();
        let exit_status = match old {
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
                threads = readers.take_threads();
                let mut unread_stdout = VecDeque::new();
                let mut unread_stderr = VecDeque::new();
                readers.drain_into_unread(&mut unread_stdout, &mut unread_stderr);
                self.phase = ChildPhase::Exited {
                    status,
                    readers,
                    unread_stdout,
                    unread_stderr,
                };
                Some(status)
            }
            ChildPhase::Exited {
                status,
                mut readers,
                mut unread_stdout,
                mut unread_stderr,
            } => {
                threads = readers.take_threads();
                readers.drain_into_unread(&mut unread_stdout, &mut unread_stderr);
                self.phase = ChildPhase::Exited {
                    status,
                    readers,
                    unread_stdout,
                    unread_stderr,
                };
                Some(status)
            }
            ChildPhase::Closed => {
                self.phase = ChildPhase::Closed;
                Some(-1)
            }
        };
        let pending = self.waiter.take().map(|waiter| {
            let mut snap = self.poll();
            snap.exited = true;
            if snap.status.is_none() {
                snap.status = exit_status;
            }
            (waiter, snap)
        });
        (threads, pending)
    }

    fn kill_and_reap(&mut self) {
        let (threads, pending) = self.kill_and_detach();
        for handle in threads {
            drop(handle.join());
        }
        if let Some((waiter, snap)) = pending {
            waiter.complete(snap.into_data());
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

    fn is_ready(&self) -> bool {
        self.exited || !self.stdout.is_empty() || !self.stderr.is_empty()
    }

    fn into_data(self) -> Data {
        let mut map = BTreeMap::new();
        map.insert(
            "stdout".to_owned(),
            Data::List(self.stdout.into_iter().map(Data::String).collect()),
        );
        map.insert(
            "stderr".to_owned(),
            Data::List(self.stderr.into_iter().map(Data::String).collect()),
        );
        map.insert("exited".to_owned(), Data::Bool(self.exited));
        map.insert(
            "status".to_owned(),
            self.status
                .map_or(Data::Nil, |code| Data::Integer(i64::from(code))),
        );
        Data::Map(map)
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

fn notify_waiter(
    weak_table: &Weak<Mutex<SpawnTable>>,
    id: u64,
    wake: &Arc<dyn Fn() + Send + Sync>,
    is_eof: bool,
) {
    let attempts = if is_eof { 12 } else { 1 };
    for attempt in 0..attempts {
        let Some(table) = weak_table.upgrade() else {
            return;
        };
        let resolved = {
            let Ok(mut guard) = table.lock() else {
                return;
            };
            let Some(child) = guard.children.get_mut(&id) else {
                return;
            };
            if !child.has_live_waiter() {
                return;
            }
            child
                .poll_if_ready()
                .and_then(|snap| child.waiter.take().map(|waiter| (waiter, snap)))
        };
        if let Some((waiter, snap)) = resolved {
            waiter.complete(snap.into_data());
            wake();
            return;
        }
        if !is_eof || attempt + 1 >= attempts {
            return;
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "exec.spawn reader briefly awaits kernel exit status after pipe EOF"
        )]
        thread::sleep(Duration::from_millis(5));
    }
}
