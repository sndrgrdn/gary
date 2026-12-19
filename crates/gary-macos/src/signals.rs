#![allow(unsafe_code)]

//! Async-signal-safe `SIGINT` / `SIGTERM` shutdown waiter backed by a self-pipe.

use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicI32, Ordering};

static SIGNAL_WRITE_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn handle_shutdown_signal(sig: c_int) {
    let fd = SIGNAL_WRITE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let byte = (sig & 0xff) as u8;
        // SAFETY: `libc::__error` and `libc::write` are async-signal-safe on macOS; saving and
        // restoring `errno` prevents `EAGAIN`/`EBADF` from clobbering the interrupted thread's
        // `errno`. `fd` is a non-blocking pipe write end while published in `SIGNAL_WRITE_FD`,
        // and `byte` is a 1-byte stack buffer.
        unsafe {
            let saved_errno = *libc::__error();
            let _ = libc::write(fd, (&raw const byte).cast::<c_void>(), 1);
            *libc::__error() = saved_errno;
        }
    }
}

/// RAII handle to an installed `SIGINT` / `SIGTERM` self-pipe listener.
///
/// Dropping this handle restores default signal dispositions and closes both pipe descriptors.
#[derive(Debug)]
pub struct ShutdownSignal {
    read_fd: c_int,
    write_fd: c_int,
}

impl ShutdownSignal {
    /// Blocks the calling thread with zero idle wakeups until `SIGINT` or `SIGTERM` arrives.
    pub fn wait(&self) {
        let mut byte: u8 = 0;
        loop {
            // SAFETY: `self.read_fd` is an open pipe read descriptor owned by `self`, and `byte`
            // is a valid 1-byte mutable buffer.
            let n = unsafe { libc::read(self.read_fd, (&raw mut byte).cast::<c_void>(), 1) };
            if n >= 0 {
                return;
            }
            if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
                return;
            }
        }
    }
}

impl Drop for ShutdownSignal {
    fn drop(&mut self) {
        if SIGNAL_WRITE_FD
            .compare_exchange(self.write_fd, -1, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
        {
            drop(set_signal_action(libc::SIGINT, libc::SIG_DFL));
            drop(set_signal_action(libc::SIGTERM, libc::SIG_DFL));
        }
        // SAFETY: Both descriptors are exclusively owned by `self` and closed once on drop.
        unsafe {
            let _ = libc::close(self.read_fd);
            let _ = libc::close(self.write_fd);
        }
    }
}

fn set_signal_action(sig: c_int, handler: usize) -> Result<(), String> {
    // SAFETY: `libc::sigaction` is a C POD struct; zero-initializing before populating all
    // fields is valid, and `sigemptyset` / `sigaction` operate on valid stack pointers.
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = handler;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&raw mut sa.sa_mask);
        if libc::sigaction(sig, &raw const sa, std::ptr::null_mut()) != 0 {
            return Err(format!(
                "sigaction({sig}) failed: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    Ok(())
}

/// Installs `SIGINT` and `SIGTERM` handlers backed by a non-blocking self-pipe.
pub fn install_shutdown_signals() -> Result<ShutdownSignal, String> {
    let mut fds: [c_int; 2] = [-1, -1];
    // SAFETY: `fds` is a valid 2-element `c_int` array for `libc::pipe`.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(format!(
            "failed to create shutdown signal pipe: {}",
            std::io::Error::last_os_error()
        ));
    }

    let signal = ShutdownSignal {
        read_fd: fds[0],
        write_fd: fds[1],
    };

    // SAFETY: Both descriptors are valid open pipe ends owned by `signal`.
    unsafe {
        let _ = libc::fcntl(signal.read_fd, libc::F_SETFD, libc::FD_CLOEXEC);
        let _ = libc::fcntl(signal.write_fd, libc::F_SETFD, libc::FD_CLOEXEC);
        let flags = libc::fcntl(signal.write_fd, libc::F_GETFL);
        if flags >= 0 {
            let _ = libc::fcntl(signal.write_fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }

    if SIGNAL_WRITE_FD
        .compare_exchange(-1, signal.write_fd, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err("shutdown signals are already installed".to_owned());
    }
    let handler = handle_shutdown_signal as *const () as usize;
    set_signal_action(libc::SIGINT, handler)?;
    set_signal_action(libc::SIGTERM, handler)?;

    Ok(signal)
}
