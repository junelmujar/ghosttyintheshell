//! Session lifecycle manager for Command, multi-host SSH, and multi-command AWS Session entries.
//!
//! Coordinates `TerminalWorker` instances with stable `PaneId`s (so closing any
//! pane never shifts worker signal routing), connection state transitions
//! (`Stopped` -> `Connecting` -> `Running` -> `Disconnected`), uptime tracking,
//! broadcast input fan-out with per-host exclusions, `restart_on_exit` backoff,
//! AWS pre-flight -> parallel fan-out, and non-blocking parallel process-group teardown.

use crate::model::{
    AwsCommandStep, AwsExecutionMode, AwsSessionConfig, Entry, EntryId, EntryKind, SshHost,
    build_aws_sequential_launch, build_aws_setup_launch, build_aws_step_launch,
    build_command_launch, build_ssh_launch,
};
use crate::terminal::TerminalSnapshot;
use crate::terminal::worker::{TerminalWorker, WorkerSignalReceiver, worker_signal_channel};
use crate::ui::header::EntryRuntimeStatus;
use std::collections::HashMap;
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub type PaneId = u64;

fn next_pane_id() -> PaneId {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

pub struct PaneSession {
    pub id: PaneId,
    pub label: String,
    pub host_display: String,
    pub ssh_host: Option<SshHost>,
    pub aws_step: Option<AwsCommandStep>,
    pub is_aws_preflight: bool,
    pub status: EntryRuntimeStatus,
    pub broadcast_excluded: bool,
    pub worker: Option<TerminalWorker>,
    pub snapshot: TerminalSnapshot,
    pub last_error: Option<String>,
    pub exit_code: Option<i32>,
    pub started_at: Instant,
}

impl PaneSession {
    pub fn send_input(&self, bytes: Vec<u8>) {
        if let Some(worker) = &self.worker {
            worker.send_input(bytes);
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        if let Some(worker) = &self.worker {
            worker.resize(cols, rows);
        }
    }

    pub fn scroll_delta(&self, delta: isize) {
        if let Some(worker) = &self.worker {
            worker.scroll_delta(delta);
        }
    }

    pub fn scroll_bottom(&self) {
        if let Some(worker) = &self.worker {
            worker.scroll_bottom();
        }
    }

    pub fn refresh_snapshot(&mut self) {
        if let Some(worker) = &self.worker {
            self.snapshot = worker.latest_snapshot();
        }
    }

    /// Non-blocking stop for UI actions: signals shutdown immediately and reaps on a background thread.
    pub fn stop_async(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            worker.shutdown_async();
        }
        self.status = EntryRuntimeStatus::Stopped;
    }

    /// Begins shutdown without joining so multiple panes can be reaped concurrently.
    fn begin_stop(&mut self) -> Option<(Option<JoinHandle<()>>, Option<RawFd>)> {
        self.status = EntryRuntimeStatus::Stopped;
        self.worker.take().map(|mut w| w.begin_shutdown())
    }
}

pub struct EntrySession {
    pub entry_id: EntryId,
    pub is_ssh: bool,
    pub is_aws_parallel_waiting_preflight: bool,
    pub restart_on_exit: bool,
    pub restart_attempts: u32,
    pub started_at: Instant,
    pub panes: Vec<PaneSession>,
}

impl EntrySession {
    pub fn pane_by_id(&self, pane_id: PaneId) -> Option<&PaneSession> {
        self.panes.iter().find(|p| p.id == pane_id)
    }

    pub fn pane_by_id_mut(&mut self, pane_id: PaneId) -> Option<&mut PaneSession> {
        self.panes.iter_mut().find(|p| p.id == pane_id)
    }

    pub fn aggregate_status(&self) -> EntryRuntimeStatus {
        if self.panes.is_empty() {
            return EntryRuntimeStatus::Stopped;
        }
        if self
            .panes
            .iter()
            .any(|p| p.status == EntryRuntimeStatus::Running)
        {
            EntryRuntimeStatus::Running
        } else if self
            .panes
            .iter()
            .any(|p| p.status == EntryRuntimeStatus::Connecting)
        {
            EntryRuntimeStatus::Connecting
        } else if self
            .panes
            .iter()
            .any(|p| p.status == EntryRuntimeStatus::Disconnected)
        {
            EntryRuntimeStatus::Disconnected
        } else {
            EntryRuntimeStatus::Stopped
        }
    }

    pub fn connected_count(&self) -> (usize, usize) {
        let connected = self
            .panes
            .iter()
            .filter(|p| p.status == EntryRuntimeStatus::Running)
            .count();
        (connected, self.panes.len())
    }

    /// Returns `(included_panes, total_panes)` for broadcast mode.
    pub fn broadcast_counts(&self) -> (usize, usize) {
        let included = self.panes.iter().filter(|p| !p.broadcast_excluded).count();
        (included, self.panes.len())
    }

    /// Resolves which pane IDs should receive keystrokes given `focused_pane_id` and `broadcast_enabled`.
    ///
    /// When broadcast is active across multiple panes and the focused pane is included, input fans out
    /// to every connected (`Running`), non-excluded pane. If the user explicitly focuses an excluded
    /// pane, input targets only that pane so they can work on it independently.
    pub fn input_target_pane_ids(
        &self,
        focused_pane_id: PaneId,
        broadcast_enabled: bool,
    ) -> Vec<PaneId> {
        if broadcast_enabled && self.panes.len() > 1 {
            let focused_excluded = self
                .pane_by_id(focused_pane_id)
                .is_some_and(|p| p.broadcast_excluded);
            if !focused_excluded {
                return self
                    .panes
                    .iter()
                    .filter(|p| p.status == EntryRuntimeStatus::Running && !p.broadcast_excluded)
                    .map(|p| p.id)
                    .collect();
            }
        }
        self.pane_by_id(focused_pane_id)
            .map(|p| vec![p.id])
            .unwrap_or_default()
    }

    /// Sends `bytes` to all resolved target panes (scrolling each to the bottom first).
    pub fn dispatch_input(&self, focused_pane_id: PaneId, bytes: &[u8], broadcast_enabled: bool) {
        if bytes.is_empty() {
            return;
        }
        for pid in self.input_target_pane_ids(focused_pane_id, broadcast_enabled) {
            if let Some(pane) = self.pane_by_id(pid) {
                pane.scroll_bottom();
                pane.send_input(bytes.to_vec());
            }
        }
    }

    pub fn uptime_hms(&self) -> String {
        let secs = self.started_at.elapsed().as_secs();
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        let s = secs % 60;
        format!("{h:02}:{m:02}:{s:02}")
    }

    pub fn next_restart_backoff(&mut self) -> Duration {
        let ms = match self.restart_attempts {
            0 => 500,
            1 => 1_000,
            2 => 2_000,
            _ => 5_000,
        };
        self.restart_attempts = self.restart_attempts.saturating_add(1);
        Duration::from_millis(ms)
    }

    /// Signals every pane in parallel and reaps them on one background thread (zero UI freeze).
    pub fn stop_all_panes_async(&mut self) {
        let pending = self.begin_stop_all_panes();
        reap_workers_in_background(pending);
    }

    fn begin_stop_all_panes(&mut self) -> Vec<(Option<JoinHandle<()>>, Option<RawFd>)> {
        let pending: Vec<_> = self
            .panes
            .iter_mut()
            .filter_map(PaneSession::begin_stop)
            .collect();
        self.panes.clear();
        pending
    }
}

/// Manages all active sessions across entries. Dropping `SessionManager` cleanly
/// shuts down every PTY process group in parallel.
#[derive(Default)]
pub struct SessionManager {
    sessions: HashMap<EntryId, EntrySession>,
}

impl SessionManager {
    pub fn get(&self, id: &str) -> Option<&EntrySession> {
        self.sessions.get(id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut EntrySession> {
        self.sessions.get_mut(id)
    }

    pub fn status_for(&self, id: &str) -> EntryRuntimeStatus {
        self.sessions
            .get(id)
            .map(EntrySession::aggregate_status)
            .unwrap_or(EntryRuntimeStatus::Stopped)
    }

    pub fn connected_counts(&self) -> HashMap<EntryId, (usize, usize)> {
        self.sessions
            .iter()
            .map(|(id, s)| (id.clone(), s.connected_count()))
            .collect()
    }

    pub fn running_count(&self) -> usize {
        self.sessions
            .values()
            .filter(|s| s.aggregate_status() != EntryRuntimeStatus::Stopped)
            .count()
    }

    pub fn has_active_sessions(&self) -> bool {
        self.running_count() > 0
    }

    /// Starts `entry` and returns one `(PaneId, WorkerSignalReceiver)` per spawned pane.
    pub fn start_entry(
        &mut self,
        entry: &Entry,
        cols: u16,
        rows: u16,
        scrollback_limit: usize,
    ) -> Vec<(PaneId, WorkerSignalReceiver)> {
        self.stop_entry(&entry.id);

        let mut receivers = Vec::new();
        let mut panes = Vec::new();
        let started_at = Instant::now();

        match &entry.kind {
            EntryKind::Command(cmd) => {
                let id = next_pane_id();
                let label = cmd.command.clone();
                match build_command_launch(cmd) {
                    Ok(spec) => {
                        let (tx, rx) = worker_signal_channel();
                        match TerminalWorker::spawn(spec, cols, rows, scrollback_limit, tx) {
                            Ok(worker) => {
                                panes.push(PaneSession {
                                    id,
                                    label: label.clone(),
                                    host_display: label,
                                    ssh_host: None,
                                    aws_step: None,
                                    is_aws_preflight: false,
                                    status: EntryRuntimeStatus::Running,
                                    broadcast_excluded: false,
                                    worker: Some(worker),
                                    snapshot: TerminalSnapshot::empty(cols, rows),
                                    last_error: None,
                                    exit_code: None,
                                    started_at,
                                });
                                receivers.push((id, rx));
                            }
                            Err(err) => {
                                panes.push(failed_pane(
                                    id,
                                    label,
                                    None,
                                    None,
                                    false,
                                    format!("Failed to start command: {err}"),
                                    cols,
                                    rows,
                                    started_at,
                                ));
                            }
                        }
                    }
                    Err(err) => {
                        panes.push(failed_pane(
                            id,
                            label,
                            None,
                            None,
                            false,
                            format!("Invalid command: {err}"),
                            cols,
                            rows,
                            started_at,
                        ));
                    }
                }

                self.sessions.insert(
                    entry.id.clone(),
                    EntrySession {
                        entry_id: entry.id.clone(),
                        is_ssh: false,
                        is_aws_parallel_waiting_preflight: false,
                        restart_on_exit: cmd.restart_on_exit,
                        restart_attempts: 0,
                        started_at,
                        panes,
                    },
                );
            }
            EntryKind::Ssh(ssh) => {
                for host in &ssh.hosts {
                    let id = next_pane_id();
                    let target = host.display_target();
                    match build_ssh_launch(ssh, host) {
                        Ok(spec) => {
                            let (tx, rx) = worker_signal_channel();
                            match TerminalWorker::spawn(spec, cols, rows, scrollback_limit, tx) {
                                Ok(worker) => {
                                    panes.push(PaneSession {
                                        id,
                                        label: host.short_label().to_string(),
                                        host_display: target,
                                        ssh_host: Some(host.clone()),
                                        aws_step: None,
                                        is_aws_preflight: false,
                                        status: EntryRuntimeStatus::Connecting,
                                        broadcast_excluded: false,
                                        worker: Some(worker),
                                        snapshot: TerminalSnapshot::empty(cols, rows),
                                        last_error: None,
                                        exit_code: None,
                                        started_at,
                                    });
                                    receivers.push((id, rx));
                                }
                                Err(err) => {
                                    panes.push(failed_pane(
                                        id,
                                        target,
                                        Some(host.clone()),
                                        None,
                                        false,
                                        format!("Could not spawn ssh: {err}"),
                                        cols,
                                        rows,
                                        started_at,
                                    ));
                                }
                            }
                        }
                        Err(err) => {
                            panes.push(failed_pane(
                                id,
                                target,
                                Some(host.clone()),
                                None,
                                false,
                                format!("Invalid SSH config: {err}"),
                                cols,
                                rows,
                                started_at,
                            ));
                        }
                    }
                }

                self.sessions.insert(
                    entry.id.clone(),
                    EntrySession {
                        entry_id: entry.id.clone(),
                        is_ssh: true,
                        is_aws_parallel_waiting_preflight: false,
                        restart_on_exit: false,
                        restart_attempts: 0,
                        started_at,
                        panes,
                    },
                );
            }
            EntryKind::AwsSession(aws) => {
                let mut waiting_preflight = false;

                match aws.execution_mode {
                    AwsExecutionMode::Sequential => {
                        let id = next_pane_id();
                        let label = aws.profile.clone().unwrap_or_else(|| entry.name.clone());
                        match build_aws_sequential_launch(aws) {
                            Ok(spec) => {
                                let (tx, rx) = worker_signal_channel();
                                match TerminalWorker::spawn(spec, cols, rows, scrollback_limit, tx)
                                {
                                    Ok(worker) => {
                                        panes.push(PaneSession {
                                            id,
                                            label: label.clone(),
                                            host_display: label,
                                            ssh_host: None,
                                            aws_step: None,
                                            is_aws_preflight: false,
                                            status: EntryRuntimeStatus::Running,
                                            broadcast_excluded: false,
                                            worker: Some(worker),
                                            snapshot: TerminalSnapshot::empty(cols, rows),
                                            last_error: None,
                                            exit_code: None,
                                            started_at,
                                        });
                                        receivers.push((id, rx));
                                    }
                                    Err(err) => {
                                        panes.push(failed_pane(
                                            id,
                                            label,
                                            None,
                                            None,
                                            false,
                                            format!("Failed to start AWS session: {err}"),
                                            cols,
                                            rows,
                                            started_at,
                                        ));
                                    }
                                }
                            }
                            Err(err) => {
                                panes.push(failed_pane(
                                    id,
                                    label,
                                    None,
                                    None,
                                    false,
                                    format!("Invalid AWS session: {err}"),
                                    cols,
                                    rows,
                                    started_at,
                                ));
                            }
                        }
                    }
                    AwsExecutionMode::Parallel => match build_aws_setup_launch(aws) {
                        Ok(Some(setup_spec)) => {
                            waiting_preflight = true;
                            let id = next_pane_id();
                            let display = match aws
                                .profile
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                Some(p) => format!("AWS setup ({p})"),
                                None => "AWS pre-flight setup".to_string(),
                            };
                            let (tx, rx) = worker_signal_channel();
                            match TerminalWorker::spawn(
                                setup_spec,
                                cols,
                                rows,
                                scrollback_limit,
                                tx,
                            ) {
                                Ok(worker) => {
                                    panes.push(PaneSession {
                                        id,
                                        label: "setup".to_string(),
                                        host_display: display,
                                        ssh_host: None,
                                        aws_step: None,
                                        is_aws_preflight: true,
                                        status: EntryRuntimeStatus::Connecting,
                                        broadcast_excluded: false,
                                        worker: Some(worker),
                                        snapshot: TerminalSnapshot::empty(cols, rows),
                                        last_error: None,
                                        exit_code: None,
                                        started_at,
                                    });
                                    receivers.push((id, rx));
                                }
                                Err(err) => {
                                    waiting_preflight = false;
                                    panes.push(failed_pane(
                                        id,
                                        display,
                                        None,
                                        None,
                                        true,
                                        format!("Failed to start AWS setup: {err}"),
                                        cols,
                                        rows,
                                        started_at,
                                    ));
                                }
                            }
                        }
                        Ok(None) => {
                            let (step_panes, step_rxs) = spawn_aws_parallel_step_panes(
                                aws,
                                cols,
                                rows,
                                scrollback_limit,
                                started_at,
                            );
                            panes.extend(step_panes);
                            receivers.extend(step_rxs);
                        }
                        Err(err) => {
                            let id = next_pane_id();
                            panes.push(failed_pane(
                                id,
                                entry.name.clone(),
                                None,
                                None,
                                false,
                                format!("Invalid AWS session: {err}"),
                                cols,
                                rows,
                                started_at,
                            ));
                        }
                    },
                }

                self.sessions.insert(
                    entry.id.clone(),
                    EntrySession {
                        entry_id: entry.id.clone(),
                        is_ssh: false,
                        is_aws_parallel_waiting_preflight: waiting_preflight,
                        restart_on_exit: false,
                        restart_attempts: 0,
                        started_at,
                        panes,
                    },
                );
            }
        }

        receivers
    }

    /// Transitions a parallel AWS session whose pre-flight setup exited cleanly (`0`)
    /// into one live terminal pane per configured command step, preserving session uptime.
    pub fn launch_aws_parallel_steps(
        &mut self,
        entry: &Entry,
        cols: u16,
        rows: u16,
        scrollback_limit: usize,
    ) -> Vec<(PaneId, WorkerSignalReceiver)> {
        let EntryKind::AwsSession(aws) = &entry.kind else {
            return Vec::new();
        };
        let Some(session) = self.sessions.get_mut(&entry.id) else {
            return Vec::new();
        };

        session.stop_all_panes_async();
        session.is_aws_parallel_waiting_preflight = false;

        let now = Instant::now();
        let (step_panes, step_rxs) =
            spawn_aws_parallel_step_panes(aws, cols, rows, scrollback_limit, now);
        session.panes = step_panes;
        step_rxs
    }

    /// Reconnects a single pane inside an active session without disturbing sibling panes.
    pub fn reconnect_pane(
        &mut self,
        entry: &Entry,
        pane_id: PaneId,
        cols: u16,
        rows: u16,
        scrollback_limit: usize,
    ) -> Option<WorkerSignalReceiver> {
        let session = self.sessions.get_mut(&entry.id)?;
        let pane = session.pane_by_id_mut(pane_id)?;
        pane.stop_async();

        let is_preflight = pane.is_aws_preflight;
        let mut next_status = if entry.is_ssh() {
            EntryRuntimeStatus::Connecting
        } else {
            EntryRuntimeStatus::Running
        };

        let spec_result = match &entry.kind {
            EntryKind::Command(cmd) => build_command_launch(cmd),
            EntryKind::Ssh(ssh) => {
                let host = pane.ssh_host.as_ref()?;
                build_ssh_launch(ssh, host)
            }
            EntryKind::AwsSession(aws) => {
                if is_preflight {
                    next_status = EntryRuntimeStatus::Connecting;
                    match build_aws_setup_launch(aws) {
                        Ok(Some(spec)) => Ok(spec),
                        Ok(None) => Err(crate::model::CommandPreviewError::EmptyAwsCommands),
                        Err(e) => Err(e),
                    }
                } else if let Some(step) = pane.aws_step.as_ref() {
                    build_aws_step_launch(aws, step)
                } else {
                    build_aws_sequential_launch(aws)
                }
            }
        };

        match spec_result {
            Ok(spec) => {
                let (tx, rx) = worker_signal_channel();
                match TerminalWorker::spawn(spec, cols, rows, scrollback_limit, tx) {
                    Ok(worker) => {
                        pane.worker = Some(worker);
                        pane.snapshot = TerminalSnapshot::empty(cols, rows);
                        pane.last_error = None;
                        pane.exit_code = None;
                        pane.started_at = Instant::now();
                        pane.status = next_status;
                        if is_preflight {
                            session.is_aws_parallel_waiting_preflight = true;
                        }
                        Some(rx)
                    }
                    Err(err) => {
                        pane.status = EntryRuntimeStatus::Disconnected;
                        pane.last_error = Some(format!("Reconnect failed: {err}"));
                        None
                    }
                }
            }
            Err(err) => {
                pane.status = EntryRuntimeStatus::Disconnected;
                pane.last_error = Some(format!("Invalid config: {err}"));
                None
            }
        }
    }

    /// Stops an entry immediately without blocking the GPUI UI thread.
    pub fn stop_entry(&mut self, id: &str) {
        if let Some(mut session) = self.sessions.remove(id) {
            session.stop_all_panes_async();
        }
    }

    /// Closes a single host/command pane by `PaneId` without blocking the GPUI UI thread.
    /// Stops the entry automatically when the last remaining pane is closed.
    pub fn close_pane(&mut self, entry_id: &str, pane_id: PaneId) {
        let should_remove = if let Some(session) = self.sessions.get_mut(entry_id) {
            if let Some(pos) = session.panes.iter().position(|p| p.id == pane_id) {
                session.panes[pos].stop_async();
                session.panes.remove(pos);
            }
            session.panes.is_empty()
        } else {
            false
        };

        if should_remove {
            self.sessions.remove(entry_id);
        }
    }

    /// Stops all active sessions concurrently without blocking the GPUI UI thread.
    pub fn stop_all(&mut self) {
        let mut pending = Vec::new();
        for (_, mut session) in self.sessions.drain() {
            pending.extend(session.begin_stop_all_panes());
        }
        reap_workers_in_background(pending);
    }

    /// Signals all active sessions concurrently and waits for every process group to be reaped.
    /// Used on clean app exit (`⌘Q` / `Drop`) to guarantee zero orphaned child processes.
    pub fn stop_all_sync(&mut self) {
        let mut pending = Vec::new();
        for (_, mut session) in self.sessions.drain() {
            pending.extend(session.begin_stop_all_panes());
        }
        reap_workers_sync(pending);
    }
}

impl Drop for SessionManager {
    fn drop(&mut self) {
        self.stop_all_sync();
    }
}

fn reap_workers_sync(pending: Vec<(Option<JoinHandle<()>>, Option<RawFd>)>) {
    for (handle, wakeup_fd) in pending {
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
}

fn reap_workers_in_background(pending: Vec<(Option<JoinHandle<()>>, Option<RawFd>)>) {
    if pending.is_empty() {
        return;
    }
    let _ = thread::Builder::new()
        .name("shellbay-session-reaper".to_string())
        .spawn(move || reap_workers_sync(pending));
}

fn spawn_aws_parallel_step_panes(
    aws: &AwsSessionConfig,
    cols: u16,
    rows: u16,
    scrollback_limit: usize,
    started_at: Instant,
) -> (Vec<PaneSession>, Vec<(PaneId, WorkerSignalReceiver)>) {
    let mut panes = Vec::new();
    let mut receivers = Vec::new();

    for (idx, step) in aws.commands.iter().enumerate() {
        let id = next_pane_id();
        let label = step.display_label(idx);
        let display = match step
            .label
            .as_deref()
            .map(str::trim)
            .filter(|l| !l.is_empty())
        {
            Some(l) => format!("{l} · {}", step.command.trim()),
            None => step.command.trim().to_string(),
        };

        match build_aws_step_launch(aws, step) {
            Ok(spec) => {
                let (tx, rx) = worker_signal_channel();
                match TerminalWorker::spawn(spec, cols, rows, scrollback_limit, tx) {
                    Ok(worker) => {
                        panes.push(PaneSession {
                            id,
                            label,
                            host_display: display,
                            ssh_host: None,
                            aws_step: Some(step.clone()),
                            is_aws_preflight: false,
                            status: EntryRuntimeStatus::Running,
                            broadcast_excluded: false,
                            worker: Some(worker),
                            snapshot: TerminalSnapshot::empty(cols, rows),
                            last_error: None,
                            exit_code: None,
                            started_at,
                        });
                        receivers.push((id, rx));
                    }
                    Err(err) => {
                        panes.push(failed_pane(
                            id,
                            display,
                            None,
                            Some(step.clone()),
                            false,
                            format!("Failed to start AWS command: {err}"),
                            cols,
                            rows,
                            started_at,
                        ));
                    }
                }
            }
            Err(err) => {
                panes.push(failed_pane(
                    id,
                    display,
                    None,
                    Some(step.clone()),
                    false,
                    format!("Invalid AWS command: {err}"),
                    cols,
                    rows,
                    started_at,
                ));
            }
        }
    }

    (panes, receivers)
}

#[allow(clippy::too_many_arguments)]
fn failed_pane(
    id: PaneId,
    label: String,
    ssh_host: Option<SshHost>,
    aws_step: Option<AwsCommandStep>,
    is_aws_preflight: bool,
    err: String,
    cols: u16,
    rows: u16,
    started_at: Instant,
) -> PaneSession {
    PaneSession {
        id,
        label: label.clone(),
        host_display: label,
        ssh_host,
        aws_step,
        is_aws_preflight,
        status: EntryRuntimeStatus::Disconnected,
        broadcast_excluded: false,
        worker: None,
        snapshot: TerminalSnapshot::empty(cols, rows),
        last_error: Some(err),
        exit_code: Some(-1),
        started_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CommandConfig, MultiHostLayout, SshConfig};
    use crate::terminal::worker::WorkerSignal;
    use std::collections::BTreeMap;

    #[test]
    fn closing_last_pane_stops_entry_session() {
        let mut mgr = SessionManager::default();
        let entry = Entry::new_command(
            "cmd-close-test",
            "Quick echo",
            CommandConfig {
                command: "sleep 5".into(),
                working_dir: None,
                env: BTreeMap::new(),
                restart_on_exit: false,
            },
        );
        let rxs = mgr.start_entry(&entry, 80, 24, 500);
        assert_eq!(rxs.len(), 1);
        let pane_id = rxs[0].0;
        assert_eq!(mgr.status_for(&entry.id), EntryRuntimeStatus::Running);

        mgr.close_pane(&entry.id, pane_id);
        assert_eq!(mgr.status_for(&entry.id), EntryRuntimeStatus::Stopped);
        assert_eq!(mgr.running_count(), 0);
    }

    #[test]
    fn stop_all_multiple_panes_is_nonblocking_and_cleans_up() {
        let mut mgr = SessionManager::default();
        let entry = Entry::new_aws_session(
            "multi-stop-test",
            "Six Parallel Panes",
            AwsSessionConfig {
                profile: None,
                region: None,
                working_dir: None,
                env: BTreeMap::new(),
                setup_commands: vec![],
                commands: (1..=6)
                    .map(|i| AwsCommandStep::new(Some(format!("p{i}")), "sleep 30"))
                    .collect(),
                execution_mode: AwsExecutionMode::Parallel,
                default_layout: MultiHostLayout::Splits,
                broadcast_on_start: false,
            },
        );

        let rxs = mgr.start_entry(&entry, 80, 24, 500);
        assert_eq!(rxs.len(), 6);
        assert_eq!(mgr.running_count(), 1);

        let start = Instant::now();
        mgr.stop_all();
        let elapsed = start.elapsed();

        assert_eq!(mgr.running_count(), 0);
        assert_eq!(mgr.status_for(&entry.id), EntryRuntimeStatus::Stopped);
        assert!(
            elapsed < Duration::from_millis(100),
            "stop_all should not block the UI thread; took {elapsed:?}"
        );
    }

    #[test]
    fn aws_parallel_preflight_then_fanout_and_single_pane_reconnect() {
        let mut mgr = SessionManager::default();
        let entry = Entry::new_aws_session(
            "aws-par-test",
            "AWS Parallel Test",
            AwsSessionConfig {
                profile: Some("dev-profile".into()),
                region: Some("ap-southeast-2".into()),
                working_dir: None,
                env: BTreeMap::new(),
                setup_commands: vec!["echo setup-$AWS_PROFILE".into()],
                commands: vec![
                    AwsCommandStep::new(Some("api".into()), "sleep 5"),
                    AwsCommandStep::new(Some("worker".into()), "sleep 5"),
                ],
                execution_mode: AwsExecutionMode::Parallel,
                default_layout: MultiHostLayout::Splits,
                broadcast_on_start: false,
            },
        );

        // Start launches the pre-flight setup pane in Connecting state.
        let rxs = mgr.start_entry(&entry, 80, 24, 500);
        assert_eq!(rxs.len(), 1);
        let session = mgr.get(&entry.id).expect("session active");
        assert!(session.is_aws_parallel_waiting_preflight);
        assert_eq!(session.panes.len(), 1);
        assert!(session.panes[0].is_aws_preflight);
        assert_eq!(session.aggregate_status(), EntryRuntimeStatus::Connecting);

        // Wait for pre-flight worker to exit cleanly with code 0.
        let mut exit_code = None;
        for _ in 0..20 {
            match rxs[0].1.recv_timeout(Duration::from_secs(2)) {
                Some(WorkerSignal::Exited(code)) => {
                    exit_code = Some(code);
                    break;
                }
                Some(WorkerSignal::FrameReady) => continue,
                None => break,
            }
        }
        assert_eq!(exit_code, Some(0));

        // Fan out into parallel command panes.
        let step_rxs = mgr.launch_aws_parallel_steps(&entry, 80, 24, 500);
        assert_eq!(step_rxs.len(), 2);
        let session = mgr.get(&entry.id).expect("session still active");
        assert!(!session.is_aws_parallel_waiting_preflight);
        assert_eq!(session.panes.len(), 2);
        assert_eq!(session.panes[0].label, "api");
        assert_eq!(session.panes[1].label, "worker");
        assert_eq!(session.connected_count(), (2, 2));

        // Reconnect a single parallel AWS pane without disturbing sibling pane.
        let first_pane_id = step_rxs[0].0;
        let second_pane_id = step_rxs[1].0;
        let reconn_rx = mgr.reconnect_pane(&entry, first_pane_id, 80, 24, 500);
        assert!(reconn_rx.is_some());
        assert_eq!(mgr.get(&entry.id).unwrap().panes.len(), 2);

        // Closing panes sequentially stops the entry when the last pane closes.
        mgr.close_pane(&entry.id, first_pane_id);
        assert_eq!(mgr.get(&entry.id).unwrap().panes.len(), 1);
        mgr.close_pane(&entry.id, second_pane_id);
        assert_eq!(mgr.status_for(&entry.id), EntryRuntimeStatus::Stopped);
    }

    #[test]
    fn aws_sequential_stops_on_first_error_and_preserves_nonzero_exit() {
        let mut mgr = SessionManager::default();
        let entry = Entry::new_aws_session(
            "aws-seq-fail",
            "AWS Seq Fail Fast",
            AwsSessionConfig {
                profile: Some("staging-ops".into()),
                region: Some("ap-southeast-2".into()),
                working_dir: None,
                env: BTreeMap::new(),
                setup_commands: vec![],
                commands: vec![
                    AwsCommandStep::new(None, "echo PROFILE=$AWS_PROFILE REGION=$AWS_REGION"),
                    AwsCommandStep::new(None, "exit 7"),
                    AwsCommandStep::new(None, "echo SHOULD_NOT_RUN"),
                ],
                execution_mode: AwsExecutionMode::Sequential,
                default_layout: MultiHostLayout::Splits,
                broadcast_on_start: false,
            },
        );

        let rxs = mgr.start_entry(&entry, 100, 24, 500);
        assert_eq!(rxs.len(), 1);

        let mut exit_code = None;
        for _ in 0..30 {
            match rxs[0].1.recv_timeout(Duration::from_secs(2)) {
                Some(WorkerSignal::Exited(code)) => {
                    exit_code = Some(code);
                    break;
                }
                Some(WorkerSignal::FrameReady) => continue,
                None => break,
            }
        }
        assert_eq!(exit_code, Some(7));

        let session = mgr.get_mut(&entry.id).expect("session exists");
        session.panes[0].refresh_snapshot();
        let text = session.panes[0].snapshot.lines.join("\n");
        assert!(
            text.contains("PROFILE=staging-ops REGION=ap-southeast-2"),
            "expected injected AWS env in output, got: {text:?}"
        );
        assert!(
            !text.contains("SHOULD_NOT_RUN"),
            "set -e should stop before subsequent command, got: {text:?}"
        );
    }

    #[test]
    fn broadcast_fanout_respects_exclusions_and_connection_state() {
        let now = Instant::now();
        let session = EntrySession {
            entry_id: "fleet".into(),
            is_ssh: true,
            is_aws_parallel_waiting_preflight: false,
            restart_on_exit: false,
            restart_attempts: 0,
            started_at: now,
            panes: vec![
                PaneSession {
                    id: 1,
                    label: "web-01".into(),
                    host_display: "ops@web-01".into(),
                    ssh_host: Some(SshHost::new(Some("ops".into()), "web-01", 22)),
                    aws_step: None,
                    is_aws_preflight: false,
                    status: EntryRuntimeStatus::Running,
                    broadcast_excluded: false,
                    worker: None,
                    snapshot: TerminalSnapshot::empty(80, 24),
                    last_error: None,
                    exit_code: None,
                    started_at: now,
                },
                PaneSession {
                    id: 2,
                    label: "web-02".into(),
                    host_display: "ops@web-02".into(),
                    ssh_host: Some(SshHost::new(Some("ops".into()), "web-02", 22)),
                    aws_step: None,
                    is_aws_preflight: false,
                    status: EntryRuntimeStatus::Running,
                    broadcast_excluded: false,
                    worker: None,
                    snapshot: TerminalSnapshot::empty(80, 24),
                    last_error: None,
                    exit_code: None,
                    started_at: now,
                },
                PaneSession {
                    id: 3,
                    label: "web-03".into(),
                    host_display: "ops@web-03".into(),
                    ssh_host: Some(SshHost::new(Some("ops".into()), "web-03", 22)),
                    aws_step: None,
                    is_aws_preflight: false,
                    status: EntryRuntimeStatus::Running,
                    broadcast_excluded: true,
                    worker: None,
                    snapshot: TerminalSnapshot::empty(80, 24),
                    last_error: None,
                    exit_code: None,
                    started_at: now,
                },
                PaneSession {
                    id: 4,
                    label: "web-04".into(),
                    host_display: "ops@web-04".into(),
                    ssh_host: Some(SshHost::new(Some("ops".into()), "web-04", 22)),
                    aws_step: None,
                    is_aws_preflight: false,
                    status: EntryRuntimeStatus::Connecting,
                    broadcast_excluded: false,
                    worker: None,
                    snapshot: TerminalSnapshot::empty(80, 24),
                    last_error: None,
                    exit_code: None,
                    started_at: now,
                },
            ],
        };

        assert_eq!(session.connected_count(), (3, 4));
        assert_eq!(session.broadcast_counts(), (3, 4));
        // Focused on included pane 1 with broadcast on -> fans out to connected non-excluded panes (1, 2).
        assert_eq!(session.input_target_pane_ids(1, true), vec![1, 2]);
        // Focused on excluded pane 3 with broadcast on -> targets only pane 3.
        assert_eq!(session.input_target_pane_ids(3, true), vec![3]);
        // Broadcast off -> targets only focused pane.
        assert_eq!(session.input_target_pane_ids(1, false), vec![1]);

        let _ = (
            MultiHostLayout::Splits,
            SshConfig {
                hosts: vec![],
                identity_file: None,
                extra_options: String::new(),
                default_layout: MultiHostLayout::Splits,
                broadcast_on_start: false,
            },
        );
    }
}
