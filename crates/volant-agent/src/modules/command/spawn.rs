// SPDX-License-Identifier: GPL-3.0-or-later
//! The process side of a run: its pipes and pseudo-terminal, the wait on its output, the kill.

use std::io::Read;
#[cfg(unix)]
use std::process::Stdio;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// How often the wait wakes up to look at the cancellation flag. The process's own end no longer
/// costs a wait: the reaping thread signals it. Only a cancellation waits for a tick, and only
/// while something is still running.
pub(crate) const CANCEL_POLL: Duration = Duration::from_millis(50);

/// Waits for one pipe thread under what is left of the task's deadline, waking on `CANCEL_POLL` to
/// look at the cancellation flag -- a pipe a descendant holds open has to be abandonable both ways,
/// and a task without a `timeout:` has only the flag. `None` means the wait ended without the
/// thread: the caller kills the group, which closes the pipes and ends the thread, and reports
/// whichever of the two endings applies. What a reader had read is lost, which is what a timed-out
/// or cancelled task reports anyway; the writer sends an empty string and has nothing to lose.
///
/// A thread that disconnected without sending is read as empty output, the way joining a panicked
/// reader was: turning it into an expiry would report a deadline that was never reached.
pub(super) fn collect(
    rx: &mpsc::Receiver<String>,
    deadline: Option<Instant>,
    cancelled: &dyn Fn() -> bool,
) -> Option<String> {
    loop {
        let left = match deadline {
            Some(d) => match d.checked_duration_since(Instant::now()) {
                Some(left) => left.min(CANCEL_POLL),
                // Past the deadline, but the reader may already have sent: the wait loop can
                // break with most of a `CANCEL_POLL` of the deadline spent, so take what is in
                // the channel rather than report an expiry over output that is complete.
                None => return rx.try_recv().ok(),
            },
            None => CANCEL_POLL,
        };
        match rx.recv_timeout(left) {
            Ok(text) => return Some(text),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Some(String::new()),
            Err(mpsc::RecvTimeoutError::Timeout) if cancelled() => return None,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

/// Kills a whole process group by its id, so pipelines and backgrounded grandchildren go too.
pub(crate) fn kill_group(pgid: u32) {
    #[cfg(unix)]
    {
        // Negative pid targets the group. SIGKILL: the module was already asked to stop.
        unsafe {
            libc::kill(-(pgid as libc::pid_t), libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pgid;
    }
}

/// A pseudo-terminal: the master end the output is read from, and the slave end the command runs
/// on. Neither is inherited by what the command starts.
#[cfg(unix)]
pub(super) fn open_pty() -> std::io::Result<(std::fs::File, [Stdio; 3])> {
    use std::os::fd::{FromRawFd, OwnedFd};
    let (mut master, mut slave) = (0, 0);
    // SAFETY: both descriptors are written by the call; the name, terminal settings and window
    // size are optional and left to their defaults, which turn a newline into CR LF on output.
    let opened = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if opened != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `openpty` returned these two descriptors and nothing else owns them.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    for fd in [&master, &slave] {
        use std::os::fd::AsRawFd;
        // SAFETY: the descriptor is open for as long as the borrow.
        if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    let again = || slave.try_clone().map(Stdio::from);
    Ok((
        std::fs::File::from(master),
        [again()?, again()?, Stdio::from(slave)],
    ))
}

/// Makes the command it starts the leader of a group of its own, which `kill_group` reaches.
/// Without `shared` it leads a session of its own too, as ansible-core's workers do, so it cannot
/// open the controller's terminal when the agent runs there; the controller asks for the agent's
/// session when the task's `ansible_worker_session_isolation` is off.
#[cfg(unix)]
pub(super) fn own_session(command: &mut std::process::Command, shared: bool) {
    use std::os::unix::process::CommandExt;
    if shared {
        command.process_group(0);
        return;
    }
    // SAFETY: `setsid` is async-signal-safe and touches no memory of the parent.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Ansible reports a signal death as the negative signal number, like Python's `Popen`.
pub(super) fn exit_code(status: std::process::ExitStatus) -> i64 {
    if let Some(code) = status.code() {
        return i64::from(code);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return -i64::from(signal);
        }
    }
    -1
}

/// Drains a pipe on its own thread and sends each chunk it reads, then `None` at its end. A
/// channel rather than a join handle, because the deadline has to be able to stop waiting for a
/// reader that a descendant is keeping open, and `JoinHandle` has no timed join.
pub(super) fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> mpsc::Receiver<Option<Vec<u8>>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        if let Some(mut pipe) = pipe {
            // What a pipe holds, so a large output is not sent on in thousands of pieces.
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(Some(buffer[..n].to_vec())).is_err() {
                            return;
                        }
                    }
                }
            }
        }
        let _ = tx.send(None);
    });
    rx
}

/// How long a pipe may stay quiet, once the process has exited, before what it gave is taken as
/// all of it: ansible-core's `run_command` stops reading after a `select` of one second finds
/// nothing, so a descendant left in the background holding the pipe does not hold the task.
const QUIET: Duration = Duration::from_secs(1);

/// What one output pipe gave, read once the process has exited: up to its end, or up to a
/// [`QUIET`] second with nothing on it, under what is left of the deadline. `None` is the
/// deadline or a cancellation, as for [`collect`].
pub(super) fn collect_output(
    rx: &mpsc::Receiver<Option<Vec<u8>>>,
    deadline: Option<Instant>,
    cancelled: &dyn Fn() -> bool,
) -> Option<String> {
    let mut bytes = Vec::new();
    let mut quiet_until = Instant::now() + QUIET;
    loop {
        let now = Instant::now();
        let Some(quiet) = quiet_until.checked_duration_since(now) else {
            break;
        };
        let left = match deadline {
            Some(d) => match d.checked_duration_since(now) {
                Some(left) => left.min(quiet).min(CANCEL_POLL),
                None => match rx.try_recv() {
                    Ok(Some(chunk)) => {
                        bytes.extend(chunk);
                        continue;
                    }
                    Ok(None) | Err(mpsc::TryRecvError::Disconnected) => break,
                    Err(mpsc::TryRecvError::Empty) => return None,
                },
            },
            None => quiet.min(CANCEL_POLL),
        };
        match rx.recv_timeout(left) {
            Ok(Some(chunk)) => {
                bytes.extend(chunk);
                quiet_until = Instant::now() + QUIET;
            }
            Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) if cancelled() => return None,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    // Only an output that is not UTF-8 is copied.
    Some(
        String::from_utf8(bytes)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
    )
}

#[cfg(all(test, target_os = "linux"))]
mod session_tests {
    /// Whether the command `own_session` started leads its own session: the sixth field of
    /// `/proc/<pid>/stat` is the session id.
    #[rstest::rstest]
    #[case::isolated(false, true)]
    #[case::shared(true, false)]
    fn a_command_leads_a_session_unless_shared(#[case] shared: bool, #[case] leads: bool) {
        let mut command = std::process::Command::new("sh");
        command.args(["-c", r#"set -- $(cat /proc/$$/stat); [ "$6" = "$$" ]"#]);
        super::own_session(&mut command, shared);
        assert_eq!(command.status().unwrap().success(), leads);
    }
}
