//! Native POSIX PTY spawner with isolated process groups (`setsid`) and
//! deterministic process-group teardown (`killpg`) so stopping a session never
//! leaves orphaned child processes.

use crate::model::LaunchSpec;
use std::io;
use std::os::fd::RawFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

pub struct PtyProcess {
    master_fd: RawFd,
    child: Child,
    pgid: libc::pid_t,
    terminated: bool,
}

impl PtyProcess {
    /// Spawns `spec` attached to a fresh POSIX PTY with `cols` × `rows` dimensions.
    pub fn spawn(spec: &LaunchSpec, cols: u16, rows: u16) -> io::Result<Self> {
        let mut master_fd: RawFd = -1;
        let mut slave_fd: RawFd = -1;
        let mut winsize = libc::winsize {
            ws_row: rows.max(1),
            ws_col: cols.max(1),
            ws_xpixel: 0,
            ws_ypixel: 0,
        };

        // SAFETY: `openpty` writes valid file descriptors into `master_fd` and `slave_fd`
        // when returning 0, using the provided initial `winsize`.
        let open_rc = unsafe {
            libc::openpty(
                &mut master_fd,
                &mut slave_fd,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut winsize,
            )
        };
        if open_rc != 0 {
            return Err(io::Error::last_os_error());
        }

        // Prevent fd leaks into unrelated children and set master non-blocking for poll().
        set_cloexec(master_fd)?;
        set_cloexec(slave_fd)?;
        set_nonblocking(master_fd)?;

        let mut cmd = Command::new(&spec.program);
        let expanded_args: Vec<String> =
            spec.args.iter().map(|a| expand_tilde_if_path(a)).collect();
        cmd.args(expanded_args);

        if let Some(dir) = &spec.working_dir {
            cmd.current_dir(expand_tilde_path(dir));
        }

        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }

        // SAFETY: `pre_exec` runs in the forked child before `exec` using only async-signal-safe
        // POSIX syscalls (`setsid`, `ioctl(TIOCSCTTY)`, `dup2`, `close`).
        unsafe {
            cmd.pre_exec(move || {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                #[allow(clippy::unnecessary_cast)]
                if libc::ioctl(slave_fd, libc::TIOCSCTTY as libc::c_ulong, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                if libc::dup2(slave_fd, libc::STDIN_FILENO) == -1
                    || libc::dup2(slave_fd, libc::STDOUT_FILENO) == -1
                    || libc::dup2(slave_fd, libc::STDERR_FILENO) == -1
                {
                    return Err(io::Error::last_os_error());
                }
                if slave_fd > libc::STDERR_FILENO {
                    libc::close(slave_fd);
                }
                if master_fd > libc::STDERR_FILENO {
                    libc::close(master_fd);
                }
                Ok(())
            });
        }

        let spawn_result = cmd.spawn();

        // Parent closes its copy of the slave fd unconditionally.
        // SAFETY: `slave_fd` is a valid fd opened by `openpty` and owned by parent.
        unsafe {
            libc::close(slave_fd);
        }

        match spawn_result {
            Ok(child) => {
                let pgid = child.id() as libc::pid_t;
                Ok(Self {
                    master_fd,
                    child,
                    pgid,
                    terminated: false,
                })
            }
            Err(err) => {
                // SAFETY: `master_fd` is valid and must be closed on spawn failure.
                unsafe {
                    libc::close(master_fd);
                }
                Err(err)
            }
        }
    }

    pub fn master_fd(&self) -> RawFd {
        self.master_fd
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let ws = libc::winsize {
            ws_row: rows.max(1),
            ws_col: cols.max(1),
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: `self.master_fd` is an open PTY master fd and `ws` is a valid `winsize`.
        unsafe {
            libc::ioctl(self.master_fd, libc::TIOCSWINSZ, &ws);
        }
    }

    pub fn write_all(&self, data: &[u8]) -> io::Result<()> {
        let mut written = 0;
        while written < data.len() {
            // SAFETY: `self.master_fd` is open and `data[written..]` is a valid byte slice.
            let n = unsafe {
                libc::write(
                    self.master_fd,
                    data[written..].as_ptr().cast(),
                    data.len() - written,
                )
            };
            if n > 0 {
                written += n as usize;
            } else if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "PTY write returned 0",
                ));
            } else {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                if err.kind() == io::ErrorKind::WouldBlock {
                    thread::sleep(Duration::from_millis(1));
                    continue;
                }
                return Err(err);
            }
        }
        Ok(())
    }

    pub fn read_chunk(&self, buf: &mut [u8]) -> io::Result<usize> {
        // SAFETY: `self.master_fd` is open and `buf` is a valid writable byte slice.
        let n = unsafe { libc::read(self.master_fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n >= 0 {
            Ok(n as usize)
        } else {
            Err(io::Error::last_os_error())
        }
    }

    pub fn try_wait(&mut self) -> io::Result<Option<i32>> {
        match self.child.try_wait()? {
            Some(status) => Ok(Some(status.code().unwrap_or(-1))),
            None => Ok(None),
        }
    }

    /// Terminates the entire session process group (`SIGHUP` + `SIGTERM`, escalating to `SIGKILL`)
    /// including any nested grandchildren (such as `session-manager-plugin` or port-forwarders)
    /// and reaps the child so no zombie processes remain.
    pub fn terminate(&mut self) {
        if self.terminated {
            return;
        }
        self.terminated = true;

        if self.pgid > 0 {
            // SAFETY: `self.pgid` is the child's positive process group created via `setsid()`.
            unsafe {
                libc::killpg(self.pgid, libc::SIGHUP);
                libc::killpg(self.pgid, libc::SIGTERM);
            }
        }

        let deadline = Instant::now() + Duration::from_millis(250);
        while Instant::now() < deadline {
            let leader_reaped = matches!(self.child.try_wait(), Ok(Some(_)));
            // SAFETY: `kill(-pgid, 0)` probes whether any process remains in the session group.
            let group_gone = self.pgid <= 0 || unsafe { libc::kill(-self.pgid, 0) != 0 };
            if leader_reaped && group_gone {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }

        if self.pgid > 0 {
            // SAFETY: Escalate to SIGKILL on the session process group if any process ignored SIGTERM.
            unsafe {
                libc::killpg(self.pgid, libc::SIGKILL);
            }
        }

        // Bounded reap after SIGKILL so an uninterruptible process can never hang a thread.
        let reap_deadline = Instant::now() + Duration::from_millis(200);
        while Instant::now() < reap_deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for PtyProcess {
    fn drop(&mut self) {
        self.terminate();
        // SAFETY: `self.master_fd` is owned exclusively by `PtyProcess` and closed once on Drop.
        unsafe {
            libc::close(self.master_fd);
        }
    }
}

fn set_cloexec(fd: RawFd) -> io::Result<()> {
    // SAFETY: `fd` is a valid open file descriptor.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: Setting FD_CLOEXEC on `fd`.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn set_nonblocking(fd: RawFd) -> io::Result<()> {
    // SAFETY: `fd` is a valid open file descriptor.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: Setting O_NONBLOCK on `fd`.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn expand_tilde_path(raw: &str) -> PathBuf {
    PathBuf::from(expand_tilde_if_path(raw))
}

fn expand_tilde_if_path(raw: &str) -> String {
    if raw == "~"
        && let Ok(home) = std::env::var("HOME")
    {
        return home;
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return format!("{home}/{rest}");
    }
    raw.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn pty_spawns_runs_command_and_exits_cleanly() {
        let spec = LaunchSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "echo shellbay-pty-ok".into()],
            working_dir: None,
            env: BTreeMap::new(),
        };
        let mut pty = PtyProcess::spawn(&spec, 80, 24).expect("spawn pty");

        let mut output = Vec::new();
        let mut buf = [0u8; 4096];
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            match pty.read_chunk(&mut buf) {
                Ok(0) => break,
                Ok(n) => output.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if let Ok(Some(_)) = pty.try_wait() {
                        // Drain any remaining bytes
                        if let Ok(n) = pty.read_chunk(&mut buf)
                            && n > 0
                        {
                            output.extend_from_slice(&buf[..n]);
                        }
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
        let text = String::from_utf8_lossy(&output);
        assert!(text.contains("shellbay-pty-ok"), "got: {text:?}");
    }

    #[test]
    fn pty_killpg_terminates_nested_grandchild_processes() {
        let spec = LaunchSpec {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "sleep 30 & echo GRANDCHILD_PID=$!; wait".into(),
            ],
            working_dir: None,
            env: BTreeMap::new(),
        };
        let mut pty = PtyProcess::spawn(&spec, 80, 24).expect("spawn pty");

        let mut output = String::new();
        let mut buf = [0u8; 4096];
        let mut grandchild_pid: Option<libc::pid_t> = None;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            match pty.read_chunk(&mut buf) {
                Ok(n) if n > 0 => {
                    output.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if let Some(rest) = output.split("GRANDCHILD_PID=").nth(1) {
                        let digits: String =
                            rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                        if let Ok(pid) = digits.parse::<libc::pid_t>() {
                            grandchild_pid = Some(pid);
                            break;
                        }
                    }
                }
                Ok(_) => break,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }

        let pid = grandchild_pid.expect("should capture nested grandchild PID");
        // SAFETY: `kill(pid, 0)` checks process existence without sending a signal.
        assert_eq!(
            unsafe { libc::kill(pid, 0) },
            0,
            "grandchild should be alive before terminate"
        );

        pty.terminate();

        // Give the OS a brief moment to complete process teardown.
        let mut dead = false;
        for _ in 0..20 {
            // SAFETY: `kill(pid, 0)` checks whether grandchild process has exited.
            if unsafe { libc::kill(pid, 0) } != 0 {
                dead = true;
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        assert!(
            dead,
            "nested grandchild pid {pid} should be terminated by killpg"
        );
    }
}
