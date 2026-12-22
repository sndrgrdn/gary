#![allow(unsafe_code)]

//! Safe RAII `kqueue` helpers for `0 Hz` directory watching (`EVFILT_VNODE`) and child-process
//! exit waiting (`EVFILT_PROC`), with instant cross-thread wakeup via `EVFILT_USER`.

use std::ffi::CString;
use std::io::ErrorKind;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const USER_WAKE_IDENT: usize = 1;
const MISSING_DIR_RETRY_SECS: libc::time_t = 5;

fn make_user_kevent(flags: u16, fflags: u32) -> libc::kevent {
    libc::kevent {
        ident: USER_WAKE_IDENT,
        filter: libc::EVFILT_USER,
        flags,
        fflags,
        data: 0,
        udata: std::ptr::null_mut(),
    }
}

fn create_kqueue_with_wake() -> Option<Arc<OwnedFd>> {
    // SAFETY: `kqueue()` takes no arguments and returns an owned fd or `-1`.
    let raw = unsafe { libc::kqueue() };
    if raw < 0 {
        return None;
    }
    // SAFETY: `raw >= 0` is a freshly created fd wrapped immediately in `OwnedFd`.
    let kq = unsafe { OwnedFd::from_raw_fd(raw) };
    let add_wake = make_user_kevent(libc::EV_ADD | libc::EV_CLEAR, 0);
    // SAFETY: Valid `kq` and initialized `changelist` registering `EVFILT_USER`.
    let rc = unsafe {
        libc::kevent(
            kq.as_raw_fd(),
            &raw const add_wake,
            1,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
        )
    };
    if rc < 0 {
        return None;
    }
    Some(Arc::new(kq))
}

fn trigger_wake(kq: &OwnedFd) {
    let trig = make_user_kevent(0, libc::NOTE_TRIGGER);
    // SAFETY: Valid `kq` with `EVFILT_USER` (`USER_WAKE_IDENT`) already registered.
    unsafe {
        let _ = libc::kevent(
            kq.as_raw_fd(),
            &raw const trig,
            1,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
        );
    }
}

fn duration_to_timespec(duration: Duration) -> libc::timespec {
    libc::timespec {
        tv_sec: duration.as_secs().min(i64::MAX as u64) as libc::time_t,
        tv_nsec: duration.subsec_nanos() as libc::c_long,
    }
}

fn register_vnode(kq: &OwnedFd, dir_fd: &OwnedFd) -> bool {
    let fflags = libc::NOTE_WRITE
        | libc::NOTE_RENAME
        | libc::NOTE_DELETE
        | libc::NOTE_ATTRIB
        | libc::NOTE_EXTEND;
    let change = libc::kevent {
        ident: dir_fd.as_raw_fd() as usize,
        filter: libc::EVFILT_VNODE,
        flags: libc::EV_ADD | libc::EV_CLEAR | libc::EV_ENABLE,
        fflags,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    // SAFETY: Valid `kq` and open `dir_fd` registered once for `EVFILT_VNODE`.
    let rc = unsafe {
        libc::kevent(
            kq.as_raw_fd(),
            &raw const change,
            1,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
        )
    };
    rc >= 0
}

/// RAII handle for a background `kqueue` `EVFILT_VNODE` directory watcher thread.
///
/// Dropping this handle triggers `EVFILT_USER` and joins the watcher thread immediately.
pub struct DirWatchHandle {
    stop: Arc<AtomicBool>,
    kq: Arc<OwnedFd>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for DirWatchHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        trigger_wake(&self.kq);
        if let Some(th) = self.thread.take() {
            drop(th.join());
        }
    }
}

/// Spawns a `kqueue` `EVFILT_VNODE` thread watching `dirs` (`0 Hz` idle once all dirs exist).
///
/// While any directory is missing or fails to register, the thread retries every 5 seconds via a
/// `kevent` timeout so newly created directories are picked up automatically without spinning.
pub fn spawn_dir_watch(
    thread_name: &str,
    dirs: Vec<PathBuf>,
    on_change: impl Fn() + Send + 'static,
) -> Option<DirWatchHandle> {
    if dirs.is_empty() {
        return None;
    }
    let mut c_paths: Vec<CString> = Vec::with_capacity(dirs.len());
    for dir in dirs {
        if let Ok(c_path) = CString::new(dir.as_os_str().as_bytes())
            && !c_paths.contains(&c_path)
        {
            c_paths.push(c_path);
        }
    }
    if c_paths.is_empty() {
        return None;
    }
    let kq = create_kqueue_with_wake()?;
    let stop = Arc::new(AtomicBool::new(false));
    let thread_kq = Arc::clone(&kq);
    let thread_stop = Arc::clone(&stop);
    let thread = thread::Builder::new()
        .name(thread_name.to_owned())
        .spawn(move || {
            run_dir_watch_loop(&thread_kq, &thread_stop, c_paths, &on_change);
        })
        .ok()?;
    Some(DirWatchHandle {
        stop,
        kq,
        thread: Some(thread),
    })
}

fn run_dir_watch_loop(
    kq: &OwnedFd,
    stop: &AtomicBool,
    c_paths: Vec<CString>,
    on_change: &(dyn Fn() + Send),
) {
    let mut slots: Vec<(CString, Option<OwnedFd>)> =
        c_paths.into_iter().map(|p| (p, None)).collect();
    let mut event = MaybeUninit::<libc::kevent>::zeroed();
    let retry_ts = libc::timespec {
        tv_sec: MISSING_DIR_RETRY_SECS,
        tv_nsec: 0,
    };

    while !stop.load(Ordering::Acquire) {
        let mut any_missing = false;
        for (c_path, slot) in &mut slots {
            if slot.is_some() {
                continue;
            }
            // SAFETY: `c_path` is NUL-terminated; `O_EVTONLY` opens dir for vnode events only.
            let fd_raw = unsafe { libc::open(c_path.as_ptr(), libc::O_EVTONLY) };
            if fd_raw < 0 {
                any_missing = true;
                continue;
            }
            // SAFETY: `fd_raw >= 0` is a freshly opened fd wrapped immediately in `OwnedFd`.
            let dir_fd = unsafe { OwnedFd::from_raw_fd(fd_raw) };
            if register_vnode(kq, &dir_fd) {
                *slot = Some(dir_fd);
            } else {
                any_missing = true;
            }
        }

        let timeout_ptr = if any_missing {
            &raw const retry_ts
        } else {
            std::ptr::null()
        };
        // SAFETY: Valid `kq`, single output slot, timeout either null (`0 Hz`) or valid `timespec`.
        let n = unsafe {
            libc::kevent(
                kq.as_raw_fd(),
                std::ptr::null(),
                0,
                event.as_mut_ptr(),
                1,
                timeout_ptr,
            )
        };
        if n < 0 {
            if std::io::Error::last_os_error().kind() == ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if n == 0 {
            continue;
        }
        // SAFETY: `n > 0` guarantees `event` was initialized by `kevent`.
        let ev = unsafe { event.assume_init() };
        if ev.filter == libc::EVFILT_USER {
            continue;
        }
        if ev.filter == libc::EVFILT_VNODE {
            if (ev.fflags & (libc::NOTE_DELETE | libc::NOTE_RENAME)) != 0 {
                for (_, slot) in &mut slots {
                    if slot
                        .as_ref()
                        .is_some_and(|fd| fd.as_raw_fd() as usize == ev.ident)
                    {
                        *slot = None;
                    }
                }
            }
            on_change();
        }
    }
}

/// Result returned by [`ProcWatcher::wait`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcWaitEvent {
    Exited(u32),
    Woken,
    Timeout,
    Failed,
}

/// Cloneable handle that wakes a blocked [`ProcWatcher::wait`] immediately via `EVFILT_USER`.
#[derive(Clone)]
pub struct ProcWake {
    kq: Arc<OwnedFd>,
}

impl ProcWake {
    /// Signals the paired [`ProcWatcher`] to wake up immediately.
    pub fn wake(&self) {
        trigger_wake(&self.kq);
    }
}

/// `kqueue` `EVFILT_PROC` waiter monitoring child PID exits with zero idle polling.
pub struct ProcWatcher {
    kq: Arc<OwnedFd>,
}

impl ProcWatcher {
    /// Creates a new process-exit watcher backed by a Darwin `kqueue`.
    #[must_use]
    pub fn new() -> Option<Self> {
        Some(Self {
            kq: create_kqueue_with_wake()?,
        })
    }

    /// Returns a thread-safe wake handle that interrupts [`Self::wait`] immediately.
    #[must_use]
    pub fn wake_handle(&self) -> ProcWake {
        ProcWake {
            kq: Arc::clone(&self.kq),
        }
    }

    /// Registers `pid` for one-shot `NOTE_EXIT` notification.
    ///
    /// Returns `false` if registration fails (for example `ESRCH` when `pid` already exited).
    #[must_use]
    pub fn watch_pid(&self, pid: u32) -> bool {
        let change = libc::kevent {
            ident: pid as usize,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ONESHOT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        // SAFETY: Valid `kq` and initialized `EVFILT_PROC` registration changelist.
        let rc = unsafe {
            libc::kevent(
                self.kq.as_raw_fd(),
                &raw const change,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        rc >= 0
    }

    /// Blocks until a watched PID exits, [`ProcWake::wake`] fires, or `timeout` elapses.
    #[must_use]
    pub fn wait(&self, timeout: Option<Duration>) -> ProcWaitEvent {
        let mut event = MaybeUninit::<libc::kevent>::zeroed();
        let ts = timeout.map(duration_to_timespec);
        let ts_ptr = ts.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
        loop {
            // SAFETY: Valid `kq`, single output slot, optional valid `timespec` pointer.
            let n = unsafe {
                libc::kevent(
                    self.kq.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    event.as_mut_ptr(),
                    1,
                    ts_ptr,
                )
            };
            if n < 0 {
                if std::io::Error::last_os_error().kind() == ErrorKind::Interrupted {
                    continue;
                }
                return ProcWaitEvent::Failed;
            }
            if n == 0 {
                return ProcWaitEvent::Timeout;
            }
            // SAFETY: `n > 0` guarantees `event` was initialized by `kevent`.
            let ev = unsafe { event.assume_init() };
            return if ev.filter == libc::EVFILT_PROC {
                ProcWaitEvent::Exited(ev.ident as u32)
            } else {
                ProcWaitEvent::Woken
            };
        }
    }
}
