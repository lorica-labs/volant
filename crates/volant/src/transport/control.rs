// SPDX-License-Identifier: GPL-3.0-or-later
//! The shared connection of a host: its socket directory, `ssh` options and the file limit.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use crate::spawn::SpawnAlone as _;

use super::defaults::SshTarget;

/// How long a shared connection outlives its last `ssh`. Long enough to carry a host from one
/// task to the next and across a barrier; the reference keeps its own for 60 seconds.
pub(super) const CONTROL_PERSIST: Duration = Duration::from_secs(30);

/// The longest `ControlPath` every platform can bind. `ssh` binds the master's socket under a
/// temporary name first, the path plus `.` and 16 random characters, and renames it after, so
/// the path gets 17 bytes less than `sun_path`, which is 104 bytes with its NUL on macOS and
/// 108 on Linux. Measured with OpenSSH 10.2 on Linux: a 90-byte path binds, a 91-byte one
/// fails with `unix_listener: path "<path>.<16 characters>" too long for Unix domain socket`
/// and exit 255, which would report the host unreachable.
pub(super) const CONTROL_PATH_MAX: usize = 104 - 1 - 17;

/// `ServerAliveInterval` and `ServerAliveCountMax` of a shared connection: a master whose host
/// stopped answering exits after 3 probes 5 seconds apart.
pub(super) const SERVER_ALIVE_INTERVAL: u32 = 5;
pub(super) const SERVER_ALIVE_COUNT_MAX: u32 = 3;

/// The client a connection runs unless `ansible_ssh_executable` names another.
pub(super) const SSH_PROGRAM: &str = "ssh";

/// Whether this platform's `ssh` can share a connection. OpenSSH for Windows cannot: measured
/// with OpenSSH_for_Windows_9.5p2, a `ControlMaster auto` and a `ControlPath` in the operator's
/// `~/.ssh/config` fail every call with `getsockname failed: Not a socket` and exit status -1.
pub(super) const CLIENT_SHARES: bool = cfg!(unix);

/// The client a connection runs unless `ansible_ssh_executable` names another: `ssh` from
/// `PATH`, and on Windows the system's own OpenSSH client when `PATH` has none.
pub(super) fn ssh_program() -> String {
    #[cfg(windows)]
    {
        static FOUND: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        FOUND
            .get_or_init(|| {
                windows_ssh(
                    std::env::var_os("PATH").as_deref(),
                    crate::dirs::system_ssh(),
                )
            })
            .clone()
    }
    #[cfg(not(windows))]
    SSH_PROGRAM.to_string()
}

/// `ssh` when a directory of `path` holds `ssh.exe`, else `system` when that file is there.
#[cfg(windows)]
pub(super) fn windows_ssh(path: Option<&std::ffi::OsStr>, system: Option<PathBuf>) -> String {
    let on_path =
        path.is_some_and(|path| std::env::split_paths(path).any(|d| d.join("ssh.exe").is_file()));
    match system {
        Some(system) if !on_path && system.is_file() => system.display().to_string(),
        _ => SSH_PROGRAM.to_string(),
    }
}

/// Why `ssh` did not start, after `starting ssh: `. On Windows a client that is not there names
/// the optional feature that installs it.
pub(super) fn not_started(e: &std::io::Error) -> String {
    if cfg!(windows) && e.kind() == std::io::ErrorKind::NotFound {
        format!(
            "{e}: install the OpenSSH Client optional feature of Windows, or name the client in ansible_ssh_executable"
        )
    } else {
        e.to_string()
    }
}

/// Warns, once a run, when the operator's own `ssh` arguments set connection sharing on a client
/// that has none. They are left on the command line, after the options that turn sharing off.
pub(super) fn warn_unshared(common: &[String], extra: &[String]) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    if !CLIENT_SHARES && common.iter().chain(extra).any(|w| names_control(w)) {
        ONCE.call_once(|| {
            eprintln!(
                "[WARNING]: ControlMaster is not supported by OpenSSH for Windows: each ssh call opens its own connection"
            );
        });
    }
}

/// The `ssh -G` keywords that only time a connection and say nothing of where it goes. A
/// socket name must not change with them: `reboot`'s `connect_timeout` changes
/// `connecttimeout` for its reconnection only.
pub(super) const TIMING_ONLY: &[&str] = &[
    "connecttimeout",
    "connectionattempts",
    "serveraliveinterval",
    "serveralivecountmax",
];

/// How long `ssh -O exit` may take. It only talks to a local socket, so this is never reached
/// unless the master itself is wedged.
pub(super) const STOP_MASTER_TIMEOUT: Duration = Duration::from_secs(5);

/// Whether the operator's own `ssh` arguments rule connection sharing out: they already say
/// something about it, by option name (in any case, as `ssh` reads them) or by the `-S` and
/// `-M` flags that set the same two options, or they ask for debug output with `-v`.
///
/// Under `-v` a backgrounded master keeps the standard error of the `ssh` that started it
/// (OpenSSH's `control_persist_detach` leaves it open when debugging to stderr), so the first
/// bootstrap `ssh` of the host would only return once the master exits, `ControlPersist` after
/// its last client, and the link's master would hold Volant's own standard error past its exit.
pub(super) fn user_sets_control(common: &[String], extra: &[String]) -> bool {
    common
        .iter()
        .chain(extra)
        .any(|word| names_control(word) || asks_for_debug(word))
}

/// Whether one word of the operator's `ssh` arguments sets connection sharing.
fn names_control(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    ["controlmaster", "controlpath", "controlpersist"]
        .iter()
        .any(|name| lower.contains(name))
        || word.starts_with("-S")
        || word == "-M"
}

/// Whether one word is a cluster of `ssh` flags holding `-v`. The letter of an option that
/// takes a value ends the cluster, since the rest of the word is that value: `-lvolant` is a
/// user name, not a `-v`.
pub(super) fn asks_for_debug(word: &str) -> bool {
    let Some(flags) = word.strip_prefix('-').filter(|f| !f.starts_with('-')) else {
        return false;
    };
    for c in flags.chars() {
        if c == 'v' {
            return true;
        }
        if "BbcDEeFIiJLlmOoPpQRSWw".contains(c) {
            return false;
        }
    }
    false
}

/// The socket of one inventory host's shared connection: `dir` and the first 16 hex characters
/// of a blake3 over the inventory name, the delegate if the link is a delegated one, and every
/// `ssh` option the host connects with. The inventory name is in it because `ssh`'s own `%C`
/// is not enough: fifty inventory aliases of one machine would share one master and run past
/// the server's `MaxSessions`. The options are in it so a connection opened with one key, user
/// or proxy never serves a host asking for another; what `ssh` itself resolves from its
/// configuration is added when the link opens (see [`SshTarget::resolved`]). `None` when the
/// path would be too long to bind.
pub(super) fn control_path_for(
    dir: &Path,
    host: &str,
    delegate: Option<&str>,
    target: &SshTarget,
) -> Option<Box<Path>> {
    let mut hasher = blake3::Hasher::new();
    hasher.update(host.as_bytes());
    if let Some(delegate) = delegate {
        hasher.update(b"\0delegate\0");
        hasher.update(delegate.as_bytes());
    }
    for word in target.ssh_argv("") {
        hasher.update(b"\0");
        hasher.update(word.as_bytes());
    }
    // A connection that a password opened is not offered to a run that gives another: a master
    // outlives its run by `ControlPersist`, and a wrong password would ride it into the host.
    // The password itself stays out of the name, which `-vvvv` prints.
    if target.offers_password() {
        hasher.update(b"\0run\0");
        hasher.update(run_id().as_bytes());
    }
    let path = dir.join(&hasher.finalize().to_hex()[..16]);
    (path.as_os_str().len() <= CONTROL_PATH_MAX).then(|| path.into_boxed_path())
}

/// What tells this run from every other: its process number and the time it started.
fn run_id() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        format!("{}-{nanos}", std::process::id())
    })
}

/// The directory for the shared connections' sockets, for this user (see `control_dir_in`),
/// or `None` after a warning saying why there is none.
#[cfg(unix)]
pub fn control_dir() -> Option<PathBuf> {
    // SAFETY: `geteuid` reads the calling process's own credentials and cannot fail.
    let uid = unsafe { libc::geteuid() };
    let runtime = crate::dirs::runtime_dir();
    control_dir_in(runtime.as_deref(), Path::new("/tmp"), uid)
        .map_err(|why| eprintln!("[WARNING]: ssh connections are not shared: {why}"))
        .ok()
}

/// OpenSSH for Windows has no connection sharing: the links are kept between runs by a process
/// of this program instead, reached through a pipe whose name stands for the directory.
#[cfg(windows)]
pub fn control_dir() -> Option<PathBuf> {
    super::keeper::pipe_dir()
}

/// `<runtime>/volant-cm` when `runtime` is a directory `uid` owns and nobody else can write to,
/// `<tmp>/volant-cm-<uid>` otherwise, created at mode 0700. Anybody who can create a socket in
/// it can hand the next `ssh` a connection of their own, so an existing directory is used only
/// if it is a real directory, owned by `uid`, at mode 0700; anything else is refused with the
/// reason. Its parent must not let anybody else rename it away and plant their own: not
/// writable by group or others, unless it is sticky as `/tmp` is.
///
/// A runtime directory whose path holds anything but letters, digits and `/._-` is passed
/// over too: `ssh` reads `-o ControlPath=...` as a configuration line, where a space ends the
/// value and `%` starts a token.
#[cfg(unix)]
pub(super) fn control_dir_in(
    runtime: Option<&Path>,
    tmp: &Path,
    uid: u32,
) -> Result<PathBuf, String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let plain = |p: &Path| {
        p.to_str().is_some_and(|text| {
            text.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
        })
    };
    let owned = |p: &Path| {
        std::fs::symlink_metadata(p)
            .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o022 == 0)
    };
    let dir = if let Some(runtime) = runtime.filter(|r| plain(r) && owned(r)) {
        runtime.join("volant-cm")
    } else {
        let parent = std::fs::metadata(tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        if parent.mode() & 0o022 != 0 && parent.mode() & 0o1000 == 0 {
            return Err(format!(
                "{} is writable by others and not sticky",
                tmp.display()
            ));
        }
        tmp.join(format!("volant-cm-{uid}"))
    };
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("{}: {e}", dir.display())),
    }
    let meta = std::fs::symlink_metadata(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o777 != 0o700 {
        return Err(format!(
            "{} is not a directory of mode 0700 owned by uid {uid}",
            dir.display()
        ));
    }
    Ok(dir)
}

/// Raises this process's soft limit on open files to its hard limit, capped at 2^20. Every
/// link costs the controller three descriptors, and a soft limit of 1024 left hosts
/// unreachable with `Too many open files` on a run of a few hundred. Nothing is lowered, and
/// a limit the system refuses to raise stays where it was.
#[cfg(unix)]
pub fn raise_open_file_limit() {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `getrlimit` writes into the struct it is given, which lives for the whole call.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return;
    }
    let wanted = limit.rlim_max.min(1 << 20);
    let _ = STARTED_SOFT.set(limit.rlim_cur);
    if limit.rlim_cur < wanted {
        limit.rlim_cur = wanted;
        // SAFETY: as above; the struct is only read. A refusal leaves the limit unchanged.
        unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) };
    }
}

#[cfg(not(unix))]
pub fn raise_open_file_limit() {}

/// The soft limit on open files this process started with, before [`raise_open_file_limit`].
#[cfg(unix)]
static STARTED_SOFT: std::sync::OnceLock<libc::rlim_t> = std::sync::OnceLock::new();

/// The soft limit on open files this process started with, when [`raise_open_file_limit`] moved
/// it. A local host's agent runs its modules with what they would get under `ansible-playbook`,
/// not with the limit raised for this controller's own links: measured on ansible-core 2.19.12,
/// `ulimit -n` in a local task prints the soft limit of the shell that started the run.
#[cfg(unix)]
pub(crate) fn started_open_file_limit() -> Option<libc::rlim_t> {
    let soft = *STARTED_SOFT.get()?;
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `getrlimit` writes into the struct it is given, which lives for the whole call.
    let read = unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } == 0;
    (read && limit.rlim_cur != soft && soft != libc::RLIM_INFINITY).then_some(soft)
}

#[cfg(not(unix))]
pub(crate) fn started_open_file_limit() -> Option<u64> {
    None
}

/// Whether an `ssh -G` dump shows connection sharing already set up. Measured with OpenSSH
/// 10.2: nothing configured prints `controlmaster false` and `controlpersist no` and no
/// `controlpath` line at all. Never on a client that cannot share, whose calls turn sharing off.
pub(super) fn config_sets_control(dump: &str) -> bool {
    CLIENT_SHARES
        && dump.lines().any(|line| match line.split_once(' ') {
            Some(("controlpath", _)) => true,
            Some(("controlmaster", value)) => value != "false",
            Some(("controlpersist", value)) => value != "no",
            _ => false,
        })
}

/// The machine an `ssh -G` dump says the connection goes to.
pub(super) fn dump_hostname(dump: &str) -> Option<String> {
    dump.lines()
        .find_map(|line| line.strip_prefix("hostname "))
        .map(str::to_string)
}

/// What `ssh -G` prints for this target: its configuration as `ssh` resolves it, without
/// connecting. `None` when `ssh -G` cannot run or fails.
pub(super) async fn ssh_dump(bare: &SshTarget) -> Option<String> {
    let mut argv = bare.ssh_argv(":");
    argv.insert(1, "-G".into());
    let out = Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn_alone()
        .ok()?
        .wait_with_output()
        .await
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}
