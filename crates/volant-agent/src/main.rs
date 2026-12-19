// SPDX-License-Identifier: GPL-3.0-or-later
//! Volant agent: runs task batches on a managed host, talking frames on stdin and stdout.

mod blobs;
mod clock;
mod interpreter;
mod jobs;
mod made_tmp;
mod modules;
mod natives;
#[cfg(unix)]
mod place;
mod put_file;
mod python;
mod runner;
#[cfg(test)]
mod testing;

use std::io::{self, BufReader, BufWriter};
use std::sync::mpsc;
use std::thread;

use volant_protocol::frame::write_frame;
use volant_protocol::{FromAgent, LogLevel, PROTOCOL_VERSION, ToAgent};

fn main() {
    // SIGUSR1 changes nothing, as for the controller; a handler rather than `SIG_IGN`, which the
    // commands the agent starts would inherit.
    #[cfg(unix)]
    {
        extern "C" fn nothing(_: libc::c_int) {}
        // SAFETY: the handler does nothing, which is async-signal-safe.
        unsafe {
            libc::signal(libc::SIGUSR1, nothing as *const () as libc::sighandler_t);
        }
    }
    let mut args = std::env::args().skip(1).peekable();
    // The options a local host's agent starts with, in any order, before anything else.
    while let Some(option) = args.next_if(|a| a == "--remote-tmp" || a == "--open-files") {
        match (option.as_str(), args.next()) {
            // A local host's `remote_tmp`: an ssh host's is in the agent's own path.
            ("--remote-tmp", Some(dir)) => blobs::name_remote_tmp(dir),
            #[cfg(unix)]
            ("--open-files", Some(soft)) => set_open_file_limit(&soft),
            _ => {}
        }
    }
    match args.next().as_deref() {
        // What the live comparison of facts reads: the keys the native `setup` can produce.
        Some("--native-fact-keys") => {
            for key in volant_protocol::facts::NATIVE_FACT_KEYS {
                println!("{key}");
            }
            return;
        }
        // The native `setup` alone, outside any conversation: its result, or why it hands back.
        Some("--native-facts") => {
            let subset = args.next().unwrap_or_else(|| "min".into());
            let interpreter = args.next().unwrap_or_else(|| "python3".into());
            std::process::exit(natives::setup::print(&subset, &interpreter));
        }
        // The two halves of a background job, started by the agent itself: see `jobs`.
        Some("--async-job") => std::process::exit(jobs::watch()),
        Some("--async-run") => std::process::exit(jobs::run()),
        // A target with no shell: the agent puts itself in its cache directory. See `place`.
        #[cfg(unix)]
        Some("--place") => {
            let remote_tmp = args.next();
            let from_copy = args.next().as_deref() == Some("--from-copy");
            std::process::exit(place::run(remote_tmp, from_copy));
        }
        _ => {}
    }
    if std::env::args().nth(1).as_deref() == Some("--version") {
        if std::env::args().nth(2).as_deref() != Some("--build-id") {
            println!("volant-agent {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        match own_hash() {
            Ok(hash) => println!("volant-agent {} {hash}", env!("CARGO_PKG_VERSION")),
            Err(err) => {
                eprintln!("volant-agent: reading its own file: {err}");
                std::process::exit(1);
            }
        }
        return;
    }
    #[cfg(unix)]
    outlive_the_hangup();
    let remote_tmp = blobs::remote_tmp();
    blobs::sweep(&remote_tmp);
    made_tmp::claim();
    // A link that only text crosses whole, such as a Session Manager shell: the frames travel
    // as base64 lines. See `volant_protocol::lines`.
    let lines = std::env::args().nth(1).as_deref() == Some("--lines");
    let served = serve(&remote_tmp, lines);
    python::stop_all();
    // Whichever way the conversation ended. A panic on this thread unwinds past this line, and a
    // killed agent never reaches it: both leave their directory to the next agent's sweep.
    blobs::end_connection(&remote_tmp);
    if let Err(err) = served {
        eprintln!("volant-agent: {err}");
        std::process::exit(1);
    }
}

/// Sets this process's soft limit on open files to `soft`, capped at the hard limit. A local
/// host's controller raised its own limit for its links, and its agent hands its modules the
/// limit the run started with, as `ansible-playbook` does. Setting it here rather than through
/// a shell in front of the agent lets it start where there is no `sh`, as in an image built
/// `FROM scratch`. A value that does not parse, or a limit the system refuses, leaves it as is.
#[cfg(unix)]
fn set_open_file_limit(soft: &str) {
    let Ok(soft) = soft.parse::<libc::rlim_t>() else {
        return;
    };
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `getrlimit` writes into the struct it is given, which lives for the whole call.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return;
    }
    limit.rlim_cur = soft.min(limit.rlim_max);
    // SAFETY: as above; the struct is only read.
    unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) };
}

/// A `SIGHUP` that does nothing, for an agent behind `su`: its terminal hangs up when the link
/// ends, and it then reads the end of its input and stops its tasks as it does when a pipe
/// closes, where the default action would kill it with them still running. A handler, unlike an
/// ignored signal, does not survive `exec`, so the commands the agent runs keep the default.
#[cfg(unix)]
fn outlive_the_hangup() {
    extern "C" fn nothing(_: libc::c_int) {}
    // SAFETY: the handler touches nothing, `action` is fully initialised before the call, and
    // `SA_RESTART` keeps a read the signal lands in from failing with `EINTR`.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = nothing as extern "C" fn(libc::c_int) as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGHUP, &action, std::ptr::null_mut());
    }
}

/// The blake3 hash of the file this process runs from, which the controller compares with the
/// agent it would upload before reusing a cached one.
fn own_hash() -> io::Result<String> {
    hash_of_self(
        std::path::Path::new("/proc/self/exe"),
        std::env::args_os().next(),
    )
}

/// `proc_exe` is the running file even when another upload has renamed a new one over its path
/// since. A host without procfs (an sshd `ChrootDirectory`, a container that does not mount
/// `/proc`) has none, and on Linux `current_exe` reads that same link, so the absolute path the
/// controller's probe always starts the agent by comes next. `current_exe` is last, for the
/// platforms where it does not go through `/proc`.
fn hash_of_self(
    proc_exe: &std::path::Path,
    argv0: Option<std::ffi::OsString>,
) -> io::Result<String> {
    let absolute = argv0
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute());
    let bytes = std::fs::read(proc_exe)
        .or_else(|err| absolute.map_or(Err(err), std::fs::read))
        .or_else(|_| std::env::current_exe().and_then(std::fs::read))?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

/// Runs the stdin reader `read`. A reader that ended quietly would look exactly like the
/// controller closing stdin, which mid-batch reads as a cancel, so a panic in it is sent on as an
/// error instead: the batch then ends broken and the agent exits non-zero.
fn guard_reader(
    tx: &mpsc::SyncSender<io::Result<blobs::Incoming>>,
    read: impl FnOnce(&mpsc::SyncSender<io::Result<blobs::Incoming>>),
) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(tx))).is_err() {
        let _ = tx.send(Err(io::Error::other("the agent's stdin reader panicked")));
    }
}

/// A reader thread turns stdin into messages so the executor can notice `Cancel` while a task
/// is running. It also reads the blob frame after each `put_blob`, so nothing else ever takes a
/// blob for a message.
///
/// One message is queued, no more. A file's pieces arrive faster than a slow disk takes them,
/// and a reader that is not read from stops reading the pipe, which stops the controller.
fn read_ahead(
    open: impl FnOnce() -> Box<dyn io::BufRead> + Send + 'static,
) -> mpsc::Receiver<io::Result<blobs::Incoming>> {
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        guard_reader(&tx, |tx| {
            let mut input = open();
            loop {
                match blobs::read_incoming(&mut input) {
                    Ok(Some(Ok(incoming))) => {
                        if tx.send(Ok(incoming)).is_err() {
                            break;
                        }
                    }
                    Ok(Some(Err(err))) => {
                        eprintln!("volant-agent: discarding malformed frame: {err}");
                    }
                    Ok(None) => break,
                    Err(err) => {
                        let _ = tx.send(Err(err));
                        break;
                    }
                }
            }
        });
    });
    rx
}

fn serve(remote_tmp: &str, lines: bool) -> io::Result<()> {
    let rx = read_ahead(move || {
        let stdin = io::stdin().lock();
        if lines {
            Box::new(BufReader::new(volant_protocol::lines::Reader::new(stdin)))
        } else {
            Box::new(BufReader::new(stdin))
        }
    });

    let stdout = io::stdout().lock();
    let mut out: BufWriter<Box<dyn io::Write>> = BufWriter::new(if lines {
        Box::new(volant_protocol::lines::Writer::new(stdout))
    } else {
        Box::new(stdout)
    });
    let mut send = |msg: &FromAgent| -> io::Result<()> {
        write_frame(&mut out, &python::encoded(msg)?)?;
        match msg {
            FromAgent::FileBytes { data, .. } if !data.is_empty() => write_frame(&mut out, data),
            _ => Ok(()),
        }
    };

    while let Ok(msg) = rx.recv() {
        let (msg, frame) = match msg {
            Ok(incoming) => incoming,
            Err(err) => {
                send(&FromAgent::Log {
                    level: LogLevel::Error,
                    message: format!("reading frame from controller: {err}"),
                })?;
                return Err(err);
            }
        };
        match msg {
            ToAgent::Hello {
                protocol,
                python_perf,
                lax_utf8,
            } => {
                python::set_perf(python_perf);
                runner::LAX_UTF8.store(lax_utf8, std::sync::atomic::Ordering::Relaxed);
                if protocol != PROTOCOL_VERSION {
                    send(&FromAgent::Log {
                        level: LogLevel::Warn,
                        message: format!(
                            "controller speaks protocol {protocol}, agent speaks {PROTOCOL_VERSION}"
                        ),
                    })?;
                }
                send(&FromAgent::Ready {
                    protocol: PROTOCOL_VERSION,
                    version: env!("CARGO_PKG_VERSION").to_string(),
                    arch: std::env::consts::ARCH.to_string(),
                    interpreters: interpreter::discover(),
                    natives: natives::enabled_names(),
                })?;
            }
            ToAgent::RunBatch { id, tasks } => runner::run_batch(id, &tasks, &rx, &mut send)?,
            ToAgent::Cancel { .. } => {}
            // Answered from the bytes, not from a file of that name: see the head of `blobs.rs`.
            // The same answer is given mid-batch by `runner::is_cancelled`, which is why it
            // lives in `blobs` rather than here.
            ToAgent::HasBlob { .. }
            | ToAgent::PutBlob { .. }
            | ToAgent::PutBlobPart { .. }
            | ToAgent::EndBlob { .. } => {
                blobs::answer(remote_tmp, &msg, &frame, &mut send)?;
            }
            ToAgent::PutFile { hash, path, mode } => {
                put_file::answer(remote_tmp, &hash, &path, mode, &mut send)?;
            }
            ToAgent::ReadFile { path, offset, len } => send(&put_file::read(&path, offset, len))?,
            ToAgent::Warm { interpreter, blob } => python::warm(remote_tmp, &interpreter, &blob),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
