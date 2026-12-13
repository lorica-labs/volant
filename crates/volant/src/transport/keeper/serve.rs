// SPDX-License-Identifier: GPL-3.0-or-later
//! The keeper itself: serves the pipe, starts each link's `ssh`, relays it, and holds the links
//! runs hand back until [`KEPT_FOR`] has passed without one asking for them.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::mpsc;

use super::{KEEPER, KEPT_FOR, Request, receive, send, tag};

/// When this program was started as a keeper, serves its pipe until it has held nothing for
/// [`KEPT_FOR`], then exits; otherwise returns.
pub fn serve_if_asked() {
    let Some(pipe) = std::env::var_os(KEEPER) else {
        return;
    };
    let pipe = pipe.to_string_lossy().into_owned();
    if let Ok(runtime) = tokio::runtime::Runtime::new() {
        runtime.block_on(serve(&pipe));
    }
    std::process::exit(0);
}

/// One link the keeper holds: the `ssh`, its stdin, and what it writes, read as it comes so a
/// held link never blocks on a full pipe.
struct Link {
    name: String,
    child: Child,
    stdin: Option<ChildStdin>,
    output: mpsc::Receiver<(u8, Vec<u8>)>,
    since: Instant,
}

#[derive(Default)]
struct Pool {
    idle: HashMap<String, Vec<Link>>,
    lent: usize,
    last: Option<Instant>,
}

type Shared = Arc<Mutex<Pool>>;

fn pool(shared: &Shared) -> std::sync::MutexGuard<'_, Pool> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Serves `pipe` until nothing has been held or lent for [`KEPT_FOR`]. Returns at once when the
/// pipe exists already: another keeper serves it, or it is not this user's to serve.
pub(super) async fn serve(pipe: &str) {
    let Ok(mut server) = create(pipe, true) else {
        return;
    };
    let shared = Shared::new(Mutex::new(Pool {
        last: Some(Instant::now()),
        ..Pool::default()
    }));
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
    loop {
        tokio::select! {
            connected = server.connect() => {
                let Ok(next) = create(pipe, false) else { break };
                let conn = std::mem::replace(&mut server, next);
                if connected.is_ok() {
                    tokio::spawn(answer(conn, Arc::clone(&shared)));
                }
            }
            _ = tick.tick() => {
                if reap(&shared) {
                    break;
                }
            }
        }
    }
    let all: Vec<Link> = pool(&shared).idle.drain().flat_map(|(_, v)| v).collect();
    let closing: Vec<_> = all.into_iter().map(close).collect();
    for wait in closing {
        wait.await;
    }
}

fn create(pipe: &str, first: bool) -> std::io::Result<NamedPipeServer> {
    crate::owner_only::owner_only_attributes(|attributes| {
        // SAFETY: `attributes` is a `SECURITY_ATTRIBUTES` valid for this call.
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(pipe, attributes)
        }
    })?
}

/// Drops the idle links that ended or were held for [`KEPT_FOR`]. True when the keeper has
/// nothing left and has had nothing for as long.
fn reap(shared: &Shared) -> bool {
    let mut gone = Vec::new();
    let mut pool = pool(shared);
    for links in pool.idle.values_mut() {
        let mut kept = Vec::new();
        for mut link in links.drain(..) {
            if link.since.elapsed() < KEPT_FOR && alive(&mut link) {
                kept.push(link);
            } else {
                gone.push(link);
            }
        }
        *links = kept;
    }
    pool.idle.retain(|_, links| !links.is_empty());
    let done = pool.idle.is_empty()
        && pool.lent == 0
        && pool.last.is_none_or(|last| last.elapsed() >= KEPT_FOR);
    drop(pool);
    for link in gone {
        tokio::spawn(close(link));
    }
    done
}

/// Whether a held link's `ssh` still runs, reading away what it wrote meanwhile.
fn alive(link: &mut Link) -> bool {
    loop {
        match link.output.try_recv() {
            Ok(_) => {}
            Err(mpsc::error::TryRecvError::Empty) => {
                return matches!(link.child.try_wait(), Ok(None));
            }
            Err(mpsc::error::TryRecvError::Disconnected) => return false,
        }
    }
}

/// Closes a link's stdin, which ends its agent and then its `ssh`; one still running five
/// seconds later is killed.
async fn close(mut link: Link) {
    drop(link.stdin.take());
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), link.child.wait()).await;
    let _ = link.child.start_kill();
}

/// Answers one connection: a link to lend, or a socket name to forget.
async fn answer(mut conn: NamedPipeServer, shared: Shared) {
    let Ok((kind, body)) = receive(&mut conn).await else {
        return;
    };
    match kind {
        tag::FORGET => {
            let name = String::from_utf8_lossy(&body);
            let mut forgotten = Vec::new();
            pool(&shared).idle.retain(|_, links| {
                let (gone, kept): (Vec<_>, Vec<_>) =
                    links.drain(..).partition(|link| link.name == name);
                forgotten.extend(gone);
                *links = kept;
                !links.is_empty()
            });
            for link in forgotten {
                close(link).await;
            }
            let _ = conn.disconnect();
        }
        tag::LEND => {
            if let Ok(request) = serde_json::from_slice::<Request>(&body) {
                pool(&shared).lent += 1;
                lend(conn, request, &shared).await;
                let mut pool = pool(&shared);
                pool.lent -= 1;
                pool.last = Some(Instant::now());
            }
        }
        _ => {}
    }
}

/// A link held for `request.key` that still runs, if any.
fn take(shared: &Shared, key: &str) -> Option<Link> {
    let mut gone = Vec::new();
    let found = {
        let mut pool = pool(shared);
        let links = pool.idle.get_mut(key)?;
        let mut found = None;
        while let Some(mut link) = links.pop() {
            if alive(&mut link) {
                found = Some(link);
                break;
            }
            gone.push(link);
        }
        found
    };
    for link in gone {
        tokio::spawn(close(link));
    }
    found
}

/// Starts the `ssh` of `request`, in the run's environment and working directory, on the
/// keeper's own console, which has no window.
fn start(request: &Request) -> Result<Link, String> {
    let (program, args) = request
        .argv
        .split_first()
        .ok_or_else(|| "an empty command line".to_string())?;
    let mut child = Command::new(program)
        .args(args)
        .env_clear()
        .envs(request.env.iter().map(|(k, v)| (k, v)))
        .current_dir(&request.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| super::super::control::not_started(&e))?;
    let (tx, output) = mpsc::channel(16);
    if let Some(out) = child.stdout.take() {
        tokio::spawn(forward(out, tag::STDOUT, tx.clone()));
    }
    if let Some(err) = child.stderr.take() {
        tokio::spawn(forward(err, tag::STDERR, tx));
    }
    Ok(Link {
        name: request.name.clone(),
        stdin: child.stdin.take(),
        child,
        output,
        since: Instant::now(),
    })
}

async fn forward(
    mut from: impl tokio::io::AsyncRead + Unpin,
    kind: u8,
    to: mpsc::Sender<(u8, Vec<u8>)>,
) {
    let mut chunk = vec![0u8; 32 << 10];
    while let Ok(n @ 1..) = from.read(&mut chunk).await {
        if to.send((kind, chunk[..n].to_vec())).await.is_err() {
            return;
        }
    }
}

/// Lends a held link or a new one to the run on `conn` and relays it until the run hands it
/// back, which holds it again, or it ends. A run that goes away without handing it back stops it.
async fn lend(conn: NamedPipeServer, request: Request, shared: &Shared) {
    let (mut link, kept) = match take(shared, &request.key) {
        Some(link) => (link, true),
        None => match start(&request) {
            Ok(link) => (link, false),
            Err(why) => {
                let mut conn = conn;
                let _ = send(&mut conn, tag::FAILED, why.as_bytes()).await;
                return;
            }
        },
    };
    let (mut from_run, mut to_run) = tokio::io::split(conn);
    if send(&mut to_run, tag::LENT, &[u8::from(kept)])
        .await
        .is_err()
    {
        tokio::spawn(close(link));
        return;
    }
    // The run's frames are read apart, so a frame half read is never dropped by the `select!`,
    // and written to `ssh` apart, so a full stdin never holds up its output.
    let (frames_tx, mut frames) = mpsc::channel(16);
    tokio::spawn(async move {
        while let Ok(frame) = receive(&mut from_run).await {
            if frames_tx.send(frame).await.is_err() {
                return;
            }
        }
    });
    let (input, input_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let mut writer = tokio::spawn(write_stdin(link.stdin.take(), input_rx));
    let mut input = Some(input);
    loop {
        tokio::select! {
            // The run's frames first: output sent to a run that has just handed the link back
            // would find its pipe closed and stop a link it meant to keep.
            biased;
            frame = frames.recv() => match frame {
                Some((tag::STDIN, bytes)) if !bytes.is_empty() => {
                    if let Some(input) = &input {
                        let _ = input.send(bytes);
                    }
                }
                Some((tag::CLOSE_STDIN, _)) => {
                    if let Some(input) = &input {
                        let _ = input.send(Vec::new());
                    }
                }
                Some((tag::RELEASE, _)) => {
                    drop(input.take());
                    link.stdin = (&mut writer).await.ok().flatten();
                    link.since = Instant::now();
                    if link.stdin.is_some() && alive(&mut link) {
                        pool(shared).idle.entry(request.key).or_default().push(link);
                    } else {
                        tokio::spawn(close(link));
                    }
                    let _ = send(&mut to_run, tag::EXIT, &0i32.to_le_bytes()).await;
                    return;
                }
                Some((tag::KILL, _)) => {
                    let _ = link.child.start_kill();
                }
                Some(_) => {}
                None => {
                    let _ = link.child.start_kill();
                    return;
                }
            },
            output = link.output.recv() => {
                let Some((kind, bytes)) = output else {
                    let code = match link.child.wait().await {
                        Ok(status) => status.code().unwrap_or(-1),
                        Err(_) => -1,
                    };
                    let _ = send(&mut to_run, tag::EXIT, &code.to_le_bytes()).await;
                    return;
                };
                if send(&mut to_run, kind, &bytes).await.is_err() {
                    let _ = link.child.start_kill();
                    return;
                }
            }
        }
    }
}

/// Writes what the run sends to `ssh`'s stdin, and closes it on an empty write; gives the stdin
/// back once the run stops sending.
async fn write_stdin(
    mut stdin: Option<ChildStdin>,
    mut input: mpsc::UnboundedReceiver<Vec<u8>>,
) -> Option<ChildStdin> {
    while let Some(bytes) = input.recv().await {
        if bytes.is_empty() {
            stdin = None;
        } else if let Some(pipe) = &mut stdin
            && (pipe.write_all(&bytes).await.is_err() || pipe.flush().await.is_err())
        {
            stdin = None;
        }
    }
    stdin
}
