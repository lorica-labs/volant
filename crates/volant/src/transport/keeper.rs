// SPDX-License-Identifier: GPL-3.0-or-later
//! Links kept between runs on Windows, where `ssh` shares no connection: what `ControlPersist`
//! does for a Linux controller. A process of this program, the keeper, starts each link's `ssh`
//! for the run that asks and relays its three streams over a named pipe. When the run closes a
//! link whose agent is idle, the keeper keeps the `ssh` and its agent for [`KEPT_FOR`], and the
//! next run that asks for the same link gets them without a handshake. The keeper exits once it
//! has held nothing for as long.
//!
//! The pipe is this user's alone: it is created with an access list of one entry, this user, and
//! a run talks to it only once it has checked that the pipe is this user's and that nobody else
//! may write to it ([`crate::owner_only::check_pipe`]), so a pipe of that name another user
//! created first is never used. The run connects at identification level, so the other end cannot
//! act as the run's user.
//!
//! A link is filed under its socket name ([`super::control::control_path_for`] and
//! [`SshTarget::resolved`]) and the whole command line, the remote command that starts the agent
//! included, along with the working directory: a link is only ever handed to a run that would
//! have started the same `ssh` with the same command. A link that offers a password is never
//! kept, as its socket name holds the run that opened it.

use std::io;
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::IntoRawHandle as _;
use std::os::windows::process::ExitStatusExt as _;
use std::path::Path;
use std::process::ExitStatus;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};
use tokio::net::windows::named_pipe::NamedPipeClient;
use tokio::sync::{oneshot, watch};

use super::defaults::SshTarget;

mod serve;

pub use serve::serve_if_asked;

/// How long the keeper holds a link nobody uses, and how long it waits with none before it exits:
/// the time a Linux controller's master outlives its last `ssh`.
pub(super) const KEPT_FOR: Duration = super::control::CONTROL_PERSIST;

/// The environment variable that turns this program into the keeper of the pipe it names.
const KEEPER: &str = "VOLANT_LINK_KEEPER";

/// The frames on the pipe: a tag byte, the body's length as four bytes little-endian, the body.
mod tag {
    /// From the run, first: a [`super::Request`] as JSON.
    pub const LEND: u8 = 1;
    /// From the run, first and only: close every idle link of the socket name in the body.
    pub const FORGET: u8 = 2;
    /// From the run: bytes for the agent's stdin.
    pub const STDIN: u8 = 3;
    /// From the run: close the agent's stdin.
    pub const CLOSE_STDIN: u8 = 4;
    /// From the run: the link is done with and its agent idle; keep it. The keeper answers
    /// [`EXIT`] 0 once the link is filed, or closed if it cannot be kept.
    pub const RELEASE: u8 = 5;
    /// From the run: stop the `ssh`.
    pub const KILL: u8 = 6;
    /// From the keeper, first: one byte, 1 when the link was kept from an earlier run.
    pub const LENT: u8 = 7;
    /// From the keeper, first: `ssh` did not start, and why.
    pub const FAILED: u8 = 8;
    /// From the keeper: what `ssh` wrote on stdout.
    pub const STDOUT: u8 = 9;
    /// From the keeper: what `ssh` wrote on stderr.
    pub const STDERR: u8 = 10;
    /// From the keeper, last: `ssh`'s exit code, four bytes little-endian.
    pub const EXIT: u8 = 11;
}

/// The longest frame either side accepts.
const FRAME_MAX: usize = 16 << 20;

/// What a run asks the keeper for.
#[derive(Serialize, Deserialize)]
struct Request {
    /// The socket name, which [`tag::FORGET`] names.
    name: String,
    /// What the link is filed under.
    key: String,
    argv: Vec<String>,
    env: Vec<(String, String)>,
    cwd: String,
}

async fn send<W: AsyncWrite + Unpin>(to: &mut W, tag: u8, body: &[u8]) -> io::Result<()> {
    let len = u32::try_from(body.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut head = [tag, 0, 0, 0, 0];
    head[1..].copy_from_slice(&len.to_le_bytes());
    to.write_all(&head).await?;
    to.write_all(body).await?;
    to.flush().await
}

async fn receive<R: AsyncRead + Unpin>(from: &mut R) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0u8; 5];
    from.read_exact(&mut head).await?;
    let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > FRAME_MAX {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut body = vec![0u8; len];
    from.read_exact(&mut body).await?;
    Ok((head[0], body))
}

/// The pipe of this user's keeper, as the directory the socket names of [`super::control_dir`]
/// go under: `\\.\pipe\volant-links-` and a hash of the user's SID and this release. `None`, after
/// a warning, when the user's SID cannot be read.
pub(super) fn pipe_dir() -> Option<std::path::PathBuf> {
    let sid = crate::owner_only::user_sid()
        .map_err(|e| eprintln!("[WARNING]: ssh connections are not kept between runs: {e}"))
        .ok()?;
    let hash = blake3::hash(format!("{sid}\0{}", crate::VERSION).as_bytes());
    Some(format!(r"\\.\pipe\volant-links-{}", &hash.to_hex()[..16]).into())
}

/// The streams of a link the keeper relays, and whether it was kept from an earlier run.
pub(crate) struct Relayed {
    pub(crate) lent: Lent,
    pub(crate) stdin: DuplexStream,
    pub(crate) stdout: DuplexStream,
    pub(crate) stderr: DuplexStream,
    pub(crate) kept: bool,
}

/// The `ssh` behind a relayed link, as the link sees a child process.
pub(crate) struct Lent {
    exit: watch::Receiver<Option<i32>>,
    keep: Arc<AtomicBool>,
    kill: Option<oneshot::Sender<()>>,
    pump: Option<tokio::task::JoinHandle<()>>,
    handed_back: bool,
}

impl Lent {
    /// The exit status, once `ssh` ended. A link handed back reads as ended: this run is done
    /// with it.
    pub(crate) fn try_wait(&self) -> Option<ExitStatus> {
        if self.handed_back {
            return Some(ExitStatus::from_raw(0));
        }
        (*self.exit.borrow()).map(status)
    }

    pub(crate) async fn wait(&mut self) -> ExitStatus {
        if self.handed_back {
            return ExitStatus::from_raw(0);
        }
        match self.exit.wait_for(Option::is_some).await {
            Ok(code) => status(code.unwrap_or(-1)),
            Err(_) => status(-1),
        }
    }

    pub(crate) fn start_kill(&mut self) {
        if let Some(kill) = self.kill.take() {
            let _ = kill.send(());
        }
    }

    /// Hands the link back to the keeper, which keeps it: called with the link's stdin, which
    /// this closes once everything written to it is sent. Returns once the keeper has filed the
    /// link, so a [`forget`] that follows finds it.
    pub(crate) async fn hand_back(&mut self, stdin: impl Sized) {
        self.keep.store(true, Ordering::SeqCst);
        drop(stdin);
        let filed = async {
            if let Some(pump) = self.pump.take() {
                let _ = pump.await;
            }
            let _ = self.exit.wait_for(Option::is_some).await;
        };
        let _ = tokio::time::timeout(Duration::from_secs(2), filed).await;
        self.handed_back = true;
    }
}

/// An exit code as Windows gives it, -1 being `ssh`'s own failure.
fn status(code: i32) -> ExitStatus {
    ExitStatus::from_raw(code as u32)
}

impl SshTarget {
    /// The link for `argv`, through the keeper: one it kept, or a new `ssh` it starts. `None` when
    /// this link is not one to keep, or the keeper cannot be reached; `Some(Err)` with why `ssh`
    /// did not start.
    pub(super) async fn relayed(&self, argv: &[String]) -> Option<Result<Relayed, String>> {
        let socket = self.control_path.as_deref()?;
        if self.offers_password() {
            return None;
        }
        let pipe = socket.parent()?.to_str()?;
        let name = socket.file_name()?.to_string_lossy().into_owned();
        let cwd = std::env::current_dir().ok()?.display().to_string();
        let mut hasher = blake3::Hasher::new();
        for word in [name.as_str(), cwd.as_str()]
            .into_iter()
            .chain(argv.iter().map(String::as_str))
        {
            hasher.update(word.as_bytes());
            hasher.update(b"\0");
        }
        // The agent's Python servers keep the profiling switch of the run that started them.
        hasher.update(
            std::env::var("VOLANT_PYTHON_PERF")
                .unwrap_or_default()
                .as_bytes(),
        );
        let request = Request {
            name,
            key: hasher.finalize().to_hex().to_string(),
            argv: argv.to_vec(),
            env: std::env::vars_os()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.to_string_lossy().into_owned(),
                    )
                })
                .collect(),
            cwd,
        };
        lend(pipe, &request).await
    }

    /// Has the keeper close the idle links of this target's socket name: what `ssh -O exit`
    /// does to a master.
    pub(super) async fn forget_kept(&self, socket: &Path) {
        let (Some(pipe), Some(name)) = (socket.parent().and_then(Path::to_str), socket.file_name())
        else {
            return;
        };
        forget(pipe, &name.to_string_lossy()).await;
    }
}

/// Has the keeper of `pipe`, if there is one, close every idle link filed under socket `name`.
async fn forget(pipe: &str, name: &str) {
    if let Some(mut pipe) = connect(pipe, false).await {
        let _ = send(&mut pipe, tag::FORGET, name.as_bytes()).await;
        // The keeper closes the pipe once the links are gone.
        let _ = receive(&mut pipe).await;
    }
}

/// Asks the keeper of `pipe` for the link of `request`, starting the keeper if there is none.
async fn lend(pipe: &str, request: &Request) -> Option<Result<Relayed, String>> {
    let mut pipe = connect(pipe, true).await?;
    send(&mut pipe, tag::LEND, &serde_json::to_vec(request).ok()?)
        .await
        .ok()?;
    // A keeper answers at once, having only started a process; one that does not is wedged.
    let answer = tokio::time::timeout(Duration::from_secs(5), receive(&mut pipe));
    let (tag, body) = answer.await.ok()?.ok()?;
    match tag {
        tag::LENT => Some(Ok(relay(pipe, body.first() == Some(&1)))),
        tag::FAILED => Some(Err(String::from_utf8_lossy(&body).into_owned())),
        _ => None,
    }
}

/// The streams of a link whose first frame said it was lent.
fn relay(pipe: NamedPipeClient, kept: bool) -> Relayed {
    let (from_keeper, to_keeper) = tokio::io::split(pipe);
    let (stdin, stdin_far) = tokio::io::duplex(64 << 10);
    let (stdout, stdout_far) = tokio::io::duplex(64 << 10);
    let (stderr, stderr_far) = tokio::io::duplex(64 << 10);
    let (exit_tx, exit) = watch::channel(None);
    let (kill, kill_rx) = oneshot::channel();
    let keep = Arc::new(AtomicBool::new(false));
    tokio::spawn(demux(from_keeper, stdout_far, stderr_far, exit_tx));
    let pump = tokio::spawn(pump(stdin_far, to_keeper, Arc::clone(&keep), kill_rx));
    Relayed {
        lent: Lent {
            exit,
            keep,
            kill: Some(kill),
            pump: Some(pump),
            handed_back: false,
        },
        stdin,
        stdout,
        stderr,
        kept,
    }
}

/// Sends what the link writes to the keeper; at the end of it, asks the keeper to keep the link
/// when [`Lent::hand_back`] said so, else to close the agent's stdin. A kill, or the link
/// dropped, stops the `ssh`.
async fn pump(
    mut from: DuplexStream,
    mut to: impl AsyncWrite + Unpin,
    keep: Arc<AtomicBool>,
    mut kill: oneshot::Receiver<()>,
) {
    let mut chunk = vec![0u8; 32 << 10];
    let mut open = true;
    loop {
        tokio::select! {
            biased;
            read = from.read(&mut chunk), if open => match read {
                Ok(n @ 1..) => {
                    if send(&mut to, tag::STDIN, &chunk[..n]).await.is_err() {
                        return;
                    }
                }
                _ if keep.load(Ordering::SeqCst) => {
                    let _ = send(&mut to, tag::RELEASE, &[]).await;
                    return;
                }
                _ => {
                    open = false;
                    if send(&mut to, tag::CLOSE_STDIN, &[]).await.is_err() {
                        return;
                    }
                }
            },
            _ = &mut kill => {
                let _ = send(&mut to, tag::KILL, &[]).await;
                return;
            }
        }
    }
}

/// Hands what the keeper sends to the link's stdout and stderr, and its exit code to the watch.
/// A keeper that went away reads as `ssh` losing the connection.
async fn demux(
    mut from: impl AsyncRead + Unpin,
    mut stdout: DuplexStream,
    mut stderr: DuplexStream,
    exit: watch::Sender<Option<i32>>,
) {
    let code = loop {
        match receive(&mut from).await {
            // A side nobody reads any more is let go, not waited on.
            Ok((tag::STDOUT, bytes)) => drop(stdout.write_all(&bytes).await),
            Ok((tag::STDERR, bytes)) => drop(stderr.write_all(&bytes).await),
            Ok((tag::EXIT, bytes)) => {
                break bytes
                    .get(..4)
                    .map_or(-1, |b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            }
            Ok(_) => {}
            Err(_) => break -1,
        }
    };
    drop((stdout, stderr));
    let _ = exit.send(Some(code));
}

/// `ERROR_PIPE_BUSY`: every instance of the pipe is taken, for a moment.
const PIPE_BUSY: i32 = 231;

/// How long a run tries the keeper's pipe while it is busy or starting, before it opens the
/// link without it. The keeper makes its next instance only once it has taken the last one, so
/// a busy machine can keep every instance taken for a while.
const REACHED_WITHIN: Duration = Duration::from_secs(5);

/// The keeper's pipe, checked to be this user's. With `start`, a keeper is started when there
/// is none, once a run. `None` when there is none to reach, after a warning when a pipe of that
/// name is not this user's.
async fn connect(pipe: &str, start: bool) -> Option<NamedPipeClient> {
    static WARNED: std::sync::Once = std::sync::Once::new();
    let mut started = false;
    let deadline = tokio::time::Instant::now() + REACHED_WITHIN;
    while tokio::time::Instant::now() < deadline {
        match open(pipe) {
            Ok(client) => return Some(client),
            Err(e) if e.raw_os_error() == Some(PIPE_BUSY) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound && start => {
                // Two links starting one each is harmless: the second keeper finds the pipe
                // taken and exits.
                if !std::mem::replace(&mut started, true) && start_keeper(pipe).is_err() {
                    return None;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                WARNED.call_once(|| {
                    eprintln!("[WARNING]: ssh connections are not kept between runs: {e}");
                });
                return None;
            }
            Err(_) => return None,
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    None
}

fn open(pipe: &str) -> io::Result<NamedPipeClient> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OVERLAPPED, SECURITY_IDENTIFICATION};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .custom_flags(FILE_FLAG_OVERLAPPED)
        .open(pipe)?;
    crate::owner_only::check_pipe(&file, Path::new(pipe))?;
    // SAFETY: the handle is a pipe opened for overlapped I/O, owned from here on by the client.
    unsafe { NamedPipeClient::from_raw_handle(file.into_raw_handle()) }
}

/// Starts this program as the keeper of `pipe`, apart from this run's console, so it outlives
/// the run and a Ctrl-C there. It inherits no handle: one it held, such as the pipe a caller
/// reads this run's output from, would stay open until the keeper exits.
fn start_keeper(pipe: &str) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
        PROCESS_INFORMATION, STARTUPINFOW,
    };
    let exe = std::env::current_exe()?;
    let path: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let mut line: Vec<u16> = std::iter::once(u16::from(b'"'))
        .chain(exe.as_os_str().encode_wide())
        .chain([u16::from(b'"'), 0])
        .collect();
    let mut environment = Vec::new();
    let keeper = (KEEPER.into(), pipe.into());
    for (name, value) in std::env::vars_os()
        .filter(|(name, _)| name != KEEPER)
        .chain([keeper])
    {
        environment.extend(name.encode_wide());
        environment.push(u16::from(b'='));
        environment.extend(value.encode_wide());
        environment.push(0);
    }
    environment.push(0);
    let startup = STARTUPINFOW {
        cb: u32::try_from(size_of::<STARTUPINFOW>()).unwrap_or(u32::MAX),
        ..Default::default()
    };
    let mut started = PROCESS_INFORMATION::default();
    // SAFETY: every string is NUL-terminated and outlives the call, the environment block ends
    // with an empty entry, and both handles returned are closed below.
    let done = unsafe {
        CreateProcessW(
            path.as_ptr(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            environment.as_ptr().cast(),
            std::ptr::null(),
            &startup,
            &mut started,
        )
    };
    if done == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both handles were just returned by `CreateProcessW` and are closed once.
    unsafe {
        CloseHandle(started.hProcess);
        CloseHandle(started.hThread);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
