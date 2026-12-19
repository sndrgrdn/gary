#![allow(unsafe_code)]

//! Async-signal-safe `SIGINT` / `SIGTERM` shutdown waiter backed by a self-pipe.

use std::ffi::{c_int, c_void};
use std::fmt;
use std::io;
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

static SIGNAL_WRITE_FD: AtomicI32 = AtomicI32::new(-1);
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

extern "C" fn handle_shutdown_signal(sig: c_int) {
    IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
    let fd = SIGNAL_WRITE_FD.load(Ordering::SeqCst);
    if fd >= 0 {
        let byte = (sig & 0xff) as u8;
        // SAFETY: `libc::__error` and `libc::write` are async-signal-safe on macOS; saving and
        // restoring `errno` prevents `EAGAIN`/`EBADF` from clobbering the interrupted thread's
        // `errno`. `IN_FLIGHT` prevents `Drop` from closing `fd` until this handler returns.
        unsafe {
            let saved_errno = *libc::__error();
            let _ = libc::write(fd, (&raw const byte).cast::<c_void>(), 1);
            *libc::__error() = saved_errno;
        }
    }
    IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
}

/// RAII handle to an installed `SIGINT` / `SIGTERM` self-pipe listener.
///
/// Dropping this handle restores the previously installed signal dispositions, waits for any
/// in-flight handler call to exit, and closes both pipe descriptors.
pub struct ShutdownSignal {
    read_fd: c_int,
    write_fd: c_int,
    prev_sigint: Option<libc::sigaction>,
    prev_sigterm: Option<libc::sigaction>,
}

impl fmt::Debug for ShutdownSignal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShutdownSignal")
            .field("read_fd", &self.read_fd)
            .field("write_fd", &self.write_fd)
            .field("restores_sigint", &self.prev_sigint.is_some())
            .field("restores_sigterm", &self.prev_sigterm.is_some())
            .finish()
    }
}

impl ShutdownSignal {
    /// Blocks with zero idle wakeups until `SIGINT` or `SIGTERM` arrives, drains any queued
    /// signal bytes from the self-pipe, and returns the first received signal number.
    pub fn wait(&self) -> io::Result<c_int> {
        loop {
            let mut pfd = libc::pollfd {
                fd: self.read_fd,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: `pfd` points to a valid single `libc::pollfd` for `self.read_fd`.
            let rc = unsafe { libc::poll(&raw mut pfd, 1, -1) };
            if rc < 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return Err(err);
            }
            if rc == 0 {
                continue;
            }
            if (pfd.revents & libc::POLLIN) != 0 {
                if let Some(sig) = self.drain()? {
                    return Ok(sig);
                }
                continue;
            }
            if (pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("shutdown signal pipe closed (revents={:#x})", pfd.revents),
                ));
            }
        }
    }

    fn drain(&self) -> io::Result<Option<c_int>> {
        let mut buf = [0u8; 64];
        let mut first: Option<c_int> = None;
        loop {
            // SAFETY: `self.read_fd` is an open non-blocking pipe read fd owned by `self`, and
            // `buf` is a valid mutable stack buffer of length `buf.len()`.
            let n =
                unsafe { libc::read(self.read_fd, buf.as_mut_ptr().cast::<c_void>(), buf.len()) };
            if n > 0 {
                if first.is_none() {
                    first = Some(c_int::from(buf[0]));
                }
                continue;
            }
            if n == 0 {
                return Ok(first);
            }
            let err = io::Error::last_os_error();
            match err.raw_os_error() {
                Some(libc::EINTR) => continue,
                Some(libc::EAGAIN) => return Ok(first),
                _ => return Err(err),
            }
        }
    }
}

impl Drop for ShutdownSignal {
    fn drop(&mut self) {
        if SIGNAL_WRITE_FD
            .compare_exchange(self.write_fd, -1, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            if let Some(prev) = self.prev_sigint.take() {
                drop(restore_signal_action(libc::SIGINT, &prev));
            }
            if let Some(prev) = self.prev_sigterm.take() {
                drop(restore_signal_action(libc::SIGTERM, &prev));
            }
            // Wait for any handler that observed `self.write_fd` before the CAS to finish
            // before closing the descriptor so a concurrent open cannot reuse it mid-write.
            while IN_FLIGHT.load(Ordering::SeqCst) > 0 {
                std::hint::spin_loop();
            }
        }
        // SAFETY: Both descriptors are exclusively owned by `self` and closed once on drop.
        unsafe {
            let _ = libc::close(self.read_fd);
            let _ = libc::close(self.write_fd);
        }
    }
}

fn install_signal_action(sig: c_int, handler: usize) -> Result<libc::sigaction, String> {
    // SAFETY: `libc::sigaction` is a C POD struct; zero-initializing before populating all
    // fields is valid, and `sigemptyset` / `sigaction` operate on valid stack pointers.
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        let mut old: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = handler;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&raw mut sa.sa_mask);
        if libc::sigaction(sig, &raw const sa, &raw mut old) != 0 {
            return Err(format!(
                "sigaction({sig}) failed: {}",
                io::Error::last_os_error()
            ));
        }
        Ok(old)
    }
}

fn restore_signal_action(sig: c_int, action: &libc::sigaction) -> Result<(), String> {
    // SAFETY: `action` was returned by an earlier successful `libc::sigaction` call.
    unsafe {
        if libc::sigaction(sig, action, std::ptr::null_mut()) != 0 {
            return Err(format!(
                "restore sigaction({sig}) failed: {}",
                io::Error::last_os_error()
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
            io::Error::last_os_error()
        ));
    }

    let mut signal = ShutdownSignal {
        read_fd: fds[0],
        write_fd: fds[1],
        prev_sigint: None,
        prev_sigterm: None,
    };

    // SAFETY: Both descriptors are valid open pipe ends owned by `signal`.
    unsafe {
        let _ = libc::fcntl(signal.read_fd, libc::F_SETFD, libc::FD_CLOEXEC);
        let _ = libc::fcntl(signal.write_fd, libc::F_SETFD, libc::FD_CLOEXEC);
        for fd in [signal.read_fd, signal.write_fd] {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            if flags >= 0 {
                let _ = libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
        }
    }

    if SIGNAL_WRITE_FD
        .compare_exchange(-1, signal.write_fd, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("shutdown signals are already installed".to_owned());
    }
    let handler = handle_shutdown_signal as *const () as usize;
    signal.prev_sigint = Some(install_signal_action(libc::SIGINT, handler)?);
    signal.prev_sigterm = Some(install_signal_action(libc::SIGTERM, handler)?);

    Ok(signal)
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    extern "C" fn sentinel_handler(_sig: c_int) {}

    #[test]
    fn drop_restores_prior_sigaction_and_wait_drains_queued_bytes() {
        let sentinel = sentinel_handler as *const () as usize;
        let original = install_signal_action(libc::SIGTERM, sentinel).expect("install sentinel");

        {
            let sig = install_shutdown_signals().expect("install shutdown signals");
            // Queue two bytes to verify wait() returns the first and drains the rest.
            let payload = [libc::SIGTERM as u8, libc::SIGINT as u8];
            // SAFETY: `sig.write_fd` is open and `payload` is a valid 2-byte buffer.
            let written = unsafe {
                libc::write(
                    sig.write_fd,
                    payload.as_ptr().cast::<c_void>(),
                    payload.len(),
                )
            };
            assert_eq!(written, 2);
            assert_eq!(sig.wait().expect("wait returns signal"), libc::SIGTERM);

            let mut probe = 0u8;
            // SAFETY: Non-blocking read should see EAGAIN after drain.
            let n = unsafe { libc::read(sig.read_fd, (&raw mut probe).cast::<c_void>(), 1) };
            assert_eq!(n, -1);
            assert_eq!(
                io::Error::last_os_error().raw_os_error(),
                Some(libc::EAGAIN)
            );
        }

        // SAFETY: Query current SIGTERM handler to verify sentinel was restored.
        let current = unsafe {
            let mut cur: libc::sigaction = std::mem::zeroed();
            assert_eq!(
                libc::sigaction(libc::SIGTERM, std::ptr::null(), &raw mut cur),
                0
            );
            cur.sa_sigaction
        };
        assert_eq!(current, sentinel);

        restore_signal_action(libc::SIGTERM, &original).expect("restore original");
    }
}
