//! Event-driven per-terminal OS worker thread owning `PtyProcess` and the
//! `!Send`/`!Sync` `VtSurface` (`libghostty-vt 1.0.1`).
//!
//! Uses `libc::poll` over `(pty_master_fd, wakeup_pipe_rx)` so idle terminals
//! consume ~0% CPU and bursts of output coalesce at <= 120 Hz.
//!
//! Signals to the GPUI UI thread use a non-blocking `Waker`-based channel
//! (`WorkerSignalSender` / `WorkerSignalReceiver`) so:
//! - The VT worker thread can never block or deadlock on signal delivery.
//! - GPUI's `background_executor` thread pool is never starved by blocking `recv()` calls.
//! - Stopping multiple sessions never freezes the GPUI main thread.

use crate::model::LaunchSpec;
use crate::terminal::pty::PtyProcess;
use crate::terminal::{TerminalSnapshot, VtSurface};
use std::future::poll_fn;
use std::io;
use std::os::fd::RawFd;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::task::{Poll, Waker};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const READ_BUF_BYTES: usize = 32 * 1024;
const FRAME_COALESCE_INTERVAL: Duration = Duration::from_millis(8); // ~120 Hz cap

#[derive(Debug)]
enum WorkerCommand {
    Input(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    ScrollDelta(isize),
    ScrollBottom,
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerSignal {
    FrameReady,
    Exited(i32),
}

#[derive(Default)]
struct SignalState {
    frame_ready: bool,
    exited: Option<i32>,
    closed: bool,
    waker: Option<Waker>,
}

struct SignalShared {
    state: Mutex<SignalState>,
    condvar: Condvar,
}

/// Non-blocking, coalescing signal sender owned by a VT worker thread.
pub struct WorkerSignalSender {
    shared: Arc<SignalShared>,
}

/// Async (`Waker`-driven) signal receiver consumed on the GPUI task executor with
/// zero blocked OS threads.
pub struct WorkerSignalReceiver {
    shared: Arc<SignalShared>,
}

pub fn worker_signal_channel() -> (WorkerSignalSender, WorkerSignalReceiver) {
    let shared = Arc::new(SignalShared {
        state: Mutex::new(SignalState::default()),
        condvar: Condvar::new(),
    });
    (
        WorkerSignalSender {
            shared: Arc::clone(&shared),
        },
        WorkerSignalReceiver { shared },
    )
}

impl WorkerSignalSender {
    pub fn notify_frame_ready(&self) {
        let waker = {
            let Ok(mut state) = self.shared.state.lock() else {
                return;
            };
            state.frame_ready = true;
            self.shared.condvar.notify_all();
            state.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }

    pub fn notify_exited(&self, code: i32) {
        let waker = {
            let Ok(mut state) = self.shared.state.lock() else {
                return;
            };
            state.exited = Some(code);
            self.shared.condvar.notify_all();
            state.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }
}

impl Drop for WorkerSignalSender {
    fn drop(&mut self) {
        let waker = {
            let Ok(mut state) = self.shared.state.lock() else {
                return;
            };
            state.closed = true;
            self.shared.condvar.notify_all();
            state.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }
}

impl WorkerSignalReceiver {
    /// Suspends asynchronously (occupying zero OS threads) until the worker emits
    /// `FrameReady`, `Exited(code)`, or closes.
    pub async fn recv(&self) -> Option<WorkerSignal> {
        poll_fn(|cx| {
            let Ok(mut state) = self.shared.state.lock() else {
                return Poll::Ready(None);
            };
            if state.frame_ready {
                state.frame_ready = false;
                return Poll::Ready(Some(WorkerSignal::FrameReady));
            }
            if let Some(code) = state.exited.take() {
                return Poll::Ready(Some(WorkerSignal::Exited(code)));
            }
            if state.closed {
                return Poll::Ready(None);
            }
            state.waker = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }

    /// Synchronous timeout receive helper for unit/integration tests.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<WorkerSignal> {
        let deadline = Instant::now() + timeout;
        let Ok(mut state) = self.shared.state.lock() else {
            return None;
        };
        loop {
            if state.frame_ready {
                state.frame_ready = false;
                return Some(WorkerSignal::FrameReady);
            }
            if let Some(code) = state.exited.take() {
                return Some(WorkerSignal::Exited(code));
            }
            if state.closed {
                return None;
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let (guard, result) = match self.shared.condvar.wait_timeout(state, deadline - now) {
                Ok(pair) => pair,
                Err(_) => return None,
            };
            state = guard;
            if result.timed_out() && !state.frame_ready && state.exited.is_none() && !state.closed {
                return None;
            }
        }
    }
}

pub struct TerminalWorker {
    cmd_tx: mpsc::Sender<WorkerCommand>,
    wakeup_tx: Option<RawFd>,
    latest_snapshot: Arc<Mutex<TerminalSnapshot>>,
    join: Option<JoinHandle<()>>,
}

impl TerminalWorker {
    pub fn spawn(
        spec: LaunchSpec,
        cols: u16,
        rows: u16,
        scrollback_limit: usize,
        signal_tx: WorkerSignalSender,
    ) -> io::Result<Self> {
        let mut pipe_fds: [RawFd; 2] = [-1, -1];
        // SAFETY: `pipe` initializes `pipe_fds` with valid read/write descriptors on 0 return.
        if unsafe { libc::pipe(pipe_fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let wakeup_rx = pipe_fds[0];
        let wakeup_tx = pipe_fds[1];
        configure_pipe_fd(wakeup_rx);
        configure_pipe_fd(wakeup_tx);

        let pty = match PtyProcess::spawn(&spec, cols, rows) {
            Ok(p) => p,
            Err(err) => {
                // SAFETY: Close both ends of the wakeup pipe on spawn failure.
                unsafe {
                    libc::close(wakeup_rx);
                    libc::close(wakeup_tx);
                }
                return Err(err);
            }
        };

        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCommand>();
        let latest_snapshot = Arc::new(Mutex::new(TerminalSnapshot::empty(cols, rows)));
        let snapshot_ref = Arc::clone(&latest_snapshot);

        let join = thread::Builder::new()
            .name("shellbay-vt-worker".to_string())
            .spawn(move || {
                run_worker_loop(
                    pty,
                    cols,
                    rows,
                    scrollback_limit,
                    wakeup_rx,
                    cmd_rx,
                    snapshot_ref,
                    signal_tx,
                );
                // SAFETY: `wakeup_rx` is owned exclusively by this worker thread.
                unsafe {
                    libc::close(wakeup_rx);
                }
            })
            .inspect_err(|_| {
                // SAFETY: Close wakeup pipe fds if thread spawn fails.
                unsafe {
                    libc::close(wakeup_rx);
                    libc::close(wakeup_tx);
                }
            })?;

        Ok(Self {
            cmd_tx,
            wakeup_tx: Some(wakeup_tx),
            latest_snapshot,
            join: Some(join),
        })
    }

    pub fn send_input(&self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        if self.cmd_tx.send(WorkerCommand::Input(bytes)).is_ok() {
            self.wake();
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        if self
            .cmd_tx
            .send(WorkerCommand::Resize { cols, rows })
            .is_ok()
        {
            self.wake();
        }
    }

    pub fn scroll_delta(&self, delta: isize) {
        if self.cmd_tx.send(WorkerCommand::ScrollDelta(delta)).is_ok() {
            self.wake();
        }
    }

    pub fn scroll_bottom(&self) {
        if self.cmd_tx.send(WorkerCommand::ScrollBottom).is_ok() {
            self.wake();
        }
    }

    pub fn latest_snapshot(&self) -> TerminalSnapshot {
        self.latest_snapshot
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| TerminalSnapshot::empty(80, 24))
    }

    /// Signals the worker to terminate its PTY process group without blocking the caller.
    /// Returns `(JoinHandle, wakeup_tx)` so the caller can reap multiple workers in parallel
    /// (either on a background reaper thread from UI actions, or synchronously on app exit).
    pub fn begin_shutdown(&mut self) -> (Option<JoinHandle<()>>, Option<RawFd>) {
        if self.join.is_some() {
            let _ = self.cmd_tx.send(WorkerCommand::Shutdown);
            self.wake();
        }
        (self.join.take(), self.wakeup_tx.take())
    }

    /// Initiates shutdown and joins on a detached background reaper thread so the GPUI
    /// main thread never blocks when stopping single or multi-host sessions.
    pub fn shutdown_async(&mut self) {
        let (handle, wakeup_fd) = self.begin_shutdown();
        if handle.is_none() && wakeup_fd.is_none() {
            return;
        }
        let _ = thread::Builder::new()
            .name("shellbay-reaper".to_string())
            .spawn(move || {
                if let Some(h) = handle {
                    let _ = h.join();
                }
                if let Some(fd) = wakeup_fd {
                    // SAFETY: `fd` was owned exclusively by `TerminalWorker` and taken once.
                    unsafe {
                        libc::close(fd);
                    }
                }
            });
    }

    /// Synchronous shutdown (used on app exit / `Drop`) ensuring the worker exits and
    /// its PTY process group is terminated before returning.
    pub fn shutdown(&mut self) {
        let (handle, wakeup_fd) = self.begin_shutdown();
        if let Some(h) = handle {
            let _ = h.join();
        }
        if let Some(fd) = wakeup_fd {
            // SAFETY: `fd` was owned exclusively by `TerminalWorker` and taken once.
            unsafe {
                libc::close(fd);
            }
        }
    }

    fn wake(&self) {
        let Some(fd) = self.wakeup_tx else {
            return;
        };
        let byte: u8 = 1;
        // SAFETY: `fd` is a valid non-blocking pipe write fd; single-byte write wakes `poll()`.
        unsafe {
            libc::write(fd, (&byte as *const u8).cast(), 1);
        }
    }
}

impl Drop for TerminalWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_worker_loop(
    mut pty: PtyProcess,
    cols: u16,
    rows: u16,
    scrollback_limit: usize,
    wakeup_rx: RawFd,
    cmd_rx: Receiver<WorkerCommand>,
    latest_snapshot: Arc<Mutex<TerminalSnapshot>>,
    signal_tx: WorkerSignalSender,
) {
    let mut vt = VtSurface::new(cols, rows, scrollback_limit);
    let mut read_buf = vec![0u8; READ_BUF_BYTES];
    let mut dirty = false;
    let mut last_publish = Instant::now() - FRAME_COALESCE_INTERVAL;
    let mut exit_code: Option<i32> = None;

    loop {
        // Compute poll timeout: wait indefinitely (-1) when clean, or wait until next coalesce frame.
        let timeout_ms: libc::c_int = if dirty {
            let elapsed = last_publish.elapsed();
            if elapsed >= FRAME_COALESCE_INTERVAL {
                0
            } else {
                (FRAME_COALESCE_INTERVAL - elapsed).as_millis().max(1) as libc::c_int
            }
        } else {
            -1
        };

        let mut fds = [
            libc::pollfd {
                fd: pty.master_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: wakeup_rx,
                events: libc::POLLIN,
                revents: 0,
            },
        ];

        // SAFETY: `fds` points to 2 valid `pollfd` structs with open fds.
        let poll_rc =
            unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout_ms) };
        if poll_rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }

        // Drain wakeup pipe & process queued commands.
        if (fds[1].revents & libc::POLLIN) != 0 {
            drain_wakeup_pipe(wakeup_rx);
            while let Ok(cmd) = cmd_rx.try_recv() {
                match cmd {
                    WorkerCommand::Input(bytes) => {
                        let _ = pty.write_all(&bytes);
                    }
                    WorkerCommand::Resize { cols, rows } => {
                        pty.resize(cols, rows);
                        vt.resize(cols, rows);
                        dirty = true;
                    }
                    WorkerCommand::ScrollDelta(delta) => {
                        vt.scroll_delta(delta);
                        dirty = true;
                    }
                    WorkerCommand::ScrollBottom => {
                        vt.scroll_bottom();
                        dirty = true;
                    }
                    WorkerCommand::Shutdown => {
                        pty.terminate();
                        return;
                    }
                }
            }
        }

        // Drain available PTY bytes into `libghostty-vt`.
        let mut pty_eof = false;
        if (fds[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0 {
            for _ in 0..16 {
                match pty.read_chunk(&mut read_buf) {
                    Ok(0) => {
                        pty_eof = true;
                        break;
                    }
                    Ok(n) => {
                        vt.feed_bytes(&read_buf[..n]);
                        dirty = true;
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(_) => {
                        pty_eof = true;
                        break;
                    }
                }
            }
        }

        if dirty && (pty_eof || last_publish.elapsed() >= FRAME_COALESCE_INTERVAL) {
            let snap = vt.snapshot();
            if let Ok(mut guard) = latest_snapshot.lock() {
                *guard = snap;
            }
            last_publish = Instant::now();
            dirty = false;
            signal_tx.notify_frame_ready();
        }

        if pty_eof {
            // Give the kernel a short window to reap the exiting leader so we capture
            // its true exit code (critical for fail-fast AWS pre-flight setup).
            let deadline = Instant::now() + Duration::from_millis(200);
            loop {
                if let Ok(Some(code)) = pty.try_wait() {
                    exit_code = Some(code);
                    break;
                }
                if Instant::now() >= deadline {
                    pty.terminate();
                    exit_code = Some(-1);
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            break;
        }
    }

    // Flush any final dirty snapshot before reporting exit.
    if dirty {
        let snap = vt.snapshot();
        if let Ok(mut guard) = latest_snapshot.lock() {
            *guard = snap;
        }
        signal_tx.notify_frame_ready();
    }

    signal_tx.notify_exited(exit_code.unwrap_or(-1));
}

fn drain_wakeup_pipe(fd: RawFd) {
    let mut scratch = [0u8; 64];
    loop {
        // SAFETY: `fd` is a valid non-blocking pipe read fd.
        let n = unsafe { libc::read(fd, scratch.as_mut_ptr().cast(), scratch.len()) };
        if n <= 0 {
            break;
        }
    }
}

fn configure_pipe_fd(fd: RawFd) {
    // SAFETY: `fd` is a valid pipe descriptor; set CLOEXEC and NONBLOCK.
    unsafe {
        let fd_flags = libc::fcntl(fd, libc::F_GETFD);
        if fd_flags != -1 {
            libc::fcntl(fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC);
        }
        let fl_flags = libc::fcntl(fd, libc::F_GETFL);
        if fl_flags != -1 {
            libc::fcntl(fd, libc::F_SETFL, fl_flags | libc::O_NONBLOCK);
        }
    }
}
