// SPDX-License-Identifier: GPL-3.0-or-later
//! The key a run files its union under, and the interpreter and files it is read from.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::relocate::{reads_through, relative_to};
use super::{CacheKey, FORMAT, InterpreterId, Place, Source};

impl Place {
    /// This run's place, or `None` when there is no cache directory or no interpreter to build
    /// under: the run then builds as it always did.
    pub fn here(
        modules: &BTreeSet<String>,
        asked: &[String],
        plugin_dirs: &[PathBuf],
    ) -> Option<Place> {
        let explicit = std::env::var("VOLANT_PYTHON").ok();
        let virtual_env = crate::runtime::resolve::virtual_env();
        let interpreter = interpreter_without_running(explicit.as_deref(), virtual_env.as_deref())?;
        Some(Place {
            dir: cache_dir()?,
            key: key(&interpreter, modules, asked, plugin_dirs)?,
            interpreter: interpreter.path,
            real: interpreter.real,
        })
    }
}

/// `$XDG_CACHE_HOME/volant/unions`, else `~/.cache/volant/unions`.
pub fn cache_dir() -> Option<PathBuf> {
    crate::agent::embedded::cache_root().map(|root| root.join("unions"))
}

/// The first candidate `find_python` would try that exists, without asking it whether it has
/// ansible-core. When it has not, `find_python` moves on to the next one, and the union built
/// there is not stored (see `python::union_from`): an entry is only ever filed under the
/// interpreter that built it.
///
/// `None` for a script (`#!`): a pyenv or asdf shim is the same file whatever version it runs,
/// chosen by a variable or a file this cannot see, so no key could name the interpreter behind
/// it and nothing is cached. A shim that is a link to a binary picking the version itself (mise's
/// are links to `mise`) passes here; `python::union_from` stores nothing unless the helper's own
/// `realpath(sys.executable)` is this `real`, which such a link never resolves to.
pub fn interpreter_without_running(
    explicit: Option<&str>,
    virtual_env: Option<&str>,
) -> Option<InterpreterId> {
    let path = crate::runtime::resolve::current(explicit, virtual_env)
        .iter()
        .find_map(|candidate| located(&candidate.python))?;
    interpreter_at(path)
}

/// The interpreter a candidate names, found without running it; `None` as for
/// [`interpreter_without_running`].
pub fn interpreter_id(candidate: &str) -> Option<InterpreterId> {
    interpreter_at(located(candidate)?)
}

fn interpreter_at(path: PathBuf) -> Option<InterpreterId> {
    if cfg!(windows) && !crate::python::crossing::is_windows_absolute(&path.to_string_lossy()) {
        return interpreter_in_wsl(path);
    }
    let mut head = [0u8; 2];
    let mut file = fs::File::open(&path).ok()?;
    if io::Read::read_exact(&mut file, &mut head).is_err() || head == *b"#!" {
        return None;
    }
    let real = fs::canonicalize(&path).ok()?;
    let found = Source::now(&real).ok()?;
    Some(InterpreterId {
        path,
        real,
        len: found.len,
        mtime_ns: found.mtime_ns,
    })
}

/// [`interpreter_at`] on Windows, where the interpreter is a Linux file of the WSL distribution,
/// read there. Its path is the candidate as it was given, which is what the helper is started
/// under.
fn interpreter_in_wsl(path: PathBuf) -> Option<InterpreterId> {
    let python = path.to_str()?;
    let linux = crate::python::crossing::interpreter(python).1;
    let found = match crate::runtime::wsl::known_stat(linux) {
        Some(found) => found,
        None => crate::python::crossing::stat(python, &[linux])?.pop()??,
    };
    (!found.script).then(|| InterpreterId {
        real: found.real.into(),
        len: found.len,
        mtime_ns: found.mtime_ns,
        path,
    })
}

/// The file a candidate names: itself when it holds a `/`, as `Command` reads it, else the first
/// of that name on `PATH`. On Windows the candidate is in WSL, and is named as it was given.
pub fn located(candidate: &str) -> Option<PathBuf> {
    if cfg!(windows) && !crate::python::crossing::is_windows_absolute(candidate) {
        return Some(PathBuf::from(candidate));
    }
    if candidate.contains('/') {
        let path = std::path::absolute(candidate).ok()?;
        return path.is_file().then_some(path);
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(candidate))
        .find(|path| path.is_file())
}

/// The key of this run's union, read from the process: its environment, its working directory
/// when [`reads_through`] says the build can read a file through it,
/// every `ansible.cfg` ansible-core might read (`configs`), and the files the playbooks' and
/// roles' plugin directories hold (`plugin_files`). `None` when one of those files is too recent
/// to vouch for: the run then builds and keeps nothing, as it does without a cache directory.
pub fn key(
    interpreter: &InterpreterId,
    modules: &BTreeSet<String>,
    asked: &[String],
    plugin_dirs: &[PathBuf],
) -> Option<CacheKey> {
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let cfgs = configs(
        std::env::var_os("ANSIBLE_CONFIG").as_deref(),
        crate::dirs::home().as_deref(),
        Path::new("."),
    );
    let mut stamped = plugin_files(plugin_dirs, SystemTime::now())?;
    // The `-M` directories hold modules directly, not under a `library/`.
    stamped.extend(module_path_files(
        &crate::python::module_path(),
        SystemTime::now(),
    )?);
    let files = (cfgs, stamped);
    let cwd = std::env::current_dir().unwrap_or_default();
    let pinned = reads_through(&cwd, &env, &files.0, plugin_dirs);
    let controller = std::env::current_exe()
        .and_then(|exe| Source::now(&exe))
        .ok();
    Some(key_from(
        controller.as_ref(),
        interpreter,
        modules,
        asked,
        &env,
        &files.0.into_iter().chain(files.1).collect::<Vec<_>>(),
        &cwd,
        pinned,
    ))
}

/// Each directory of `dirs`, then every file under its `library/` and `module_utils/`: which
/// module a name finds, and what its `module_utils` import reads, is decided there. The sources
/// an entry keeps cannot see it: a `library/` created after the entry was written has no mtime in
/// them, and a module shadowing one of ansible-core's would go unseen.
///
/// A file is stamped, not read: the real path it leads to, its size and its mtime, the same
/// check a kept source gets, so a warm run over a large `module_utils/` tree stats it rather
/// than reading every byte. A link to a directory is followed, and a directory reached a second
/// time is not walked again, which ends a loop of links.
///
/// `None` when a file changed less than two seconds before `now`, the helper's racy-timestamp
/// rule (`sources`): rewritten within the same tick of a coarse clock, it would keep its size
/// and mtime and the key would still name the union built from what it held before.
pub(super) fn plugin_files(dirs: &[PathBuf], now: SystemTime) -> Option<Vec<(PathBuf, Vec<u8>)>> {
    let mut out = Vec::new();
    let mut walked = BTreeSet::new();
    for dir in dirs {
        out.push((dir.clone(), Vec::new()));
        for sub in ["library", "module_utils"] {
            files_under(&dir.join(sub), &mut walked, &mut out);
        }
    }
    recent_free(out, now)
}

/// `out`, unless a stamp in it is under two seconds old.
fn recent_free(out: Vec<(PathBuf, Vec<u8>)>, now: SystemTime) -> Option<Vec<(PathBuf, Vec<u8>)>> {
    let now_ns = i128::try_from(now.duration_since(UNIX_EPOCH).ok()?.as_nanos()).ok()?;
    let recent = out.iter().any(|(_, stamp)| {
        stamp
            .rchunks_exact(16)
            .next()
            .and_then(|mtime| mtime.try_into().ok())
            .is_some_and(|mtime| i128::from_le_bytes(mtime) > now_ns - 2_000_000_000)
    });
    (!recent).then_some(out)
}

/// The `-M` directories and every file under them, with the same rule as [`plugin_files`]: `None`
/// when one was written too recently to vouch for.
fn module_path_files(dirs: &[PathBuf], now: SystemTime) -> Option<Vec<(PathBuf, Vec<u8>)>> {
    let mut out = Vec::new();
    let mut walked = BTreeSet::new();
    for dir in dirs {
        out.push((dir.clone(), Vec::new()));
        files_under(dir, &mut walked, &mut out);
    }
    recent_free(out, now)
}

/// Every file under `dir`, at any depth, in a stable order, each with its stamp: the real path,
/// then the size and the mtime in nanoseconds, little-endian, the mtime last.
fn files_under(dir: &Path, walked: &mut BTreeSet<PathBuf>, out: &mut Vec<(PathBuf, Vec<u8>)>) {
    let Ok(real) = fs::canonicalize(dir) else {
        return;
    };
    if !walked.insert(real) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            files_under(&path, walked, out);
            continue;
        }
        let (Ok(real), Ok(source)) = (fs::canonicalize(&path), Source::now(&path)) else {
            continue;
        };
        let mut stamp = real.as_os_str().as_encoded_bytes().to_vec();
        stamp.extend_from_slice(&source.len.to_le_bytes());
        stamp.extend_from_slice(&source.mtime_ns.to_le_bytes());
        out.push((path, stamp));
    }
}

/// The largest configuration file whose contents go into the key. A larger file contributes its
/// size and its mtime instead: no real `ansible.cfg` comes near this, and a file that big is
/// not worth reading for a key.
pub(super) const CONFIG_BOUND: u64 = 1 << 20;

/// What a configuration file adds to the key: its contents when it is a regular file of at most
/// [`CONFIG_BOUND`] bytes, its size and mtime when it is larger, nothing otherwise.
///
/// Nothing for a FIFO, a device or a directory: the file is opened without waiting for a writer,
/// and its type is read from the open file, so a FIFO cannot stall the run and a device such as
/// `/dev/zero` is never read. A link to a regular file is followed, as the helper follows it.
fn config_stamp(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let file = open_without_waiting(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let stamp = || {
        let mtime = Source::now(path).map_or(0, |found| found.mtime_ns);
        let mut stamp = b"over the bound:".to_vec();
        stamp.extend_from_slice(&meta.len().to_le_bytes());
        stamp.extend_from_slice(&mtime.to_le_bytes());
        stamp
    };
    if meta.len() > CONFIG_BOUND {
        return Some(stamp());
    }
    let mut text = Vec::new();
    file.take(CONFIG_BOUND + 1).read_to_end(&mut text).ok()?;
    // It grew while it was read.
    Some(if text.len() as u64 > CONFIG_BOUND {
        stamp()
    } else {
        text
    })
}

#[cfg(unix)]
fn open_without_waiting(path: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
}

#[cfg(not(unix))]
fn open_without_waiting(path: &Path) -> io::Result<fs::File> {
    fs::File::open(path)
}

/// Every configuration file ansible-core's `find_ini_config_file` may pick, with its contents:
/// `$ANSIBLE_CONFIG` as a file, or as a directory holding `ansible.cfg`, then `cwd/ansible.cfg`
/// (not when `cwd` is world-writable, which the reference skips), `~/.ansible.cfg` and
/// `/etc/ansible/ansible.cfg` ([`crate::dirs::system_config`]).
///
/// All of those that exist, not the one it picks: which one wins depends on rules (a missing
/// `ANSIBLE_CONFIG` falls through) that a copy here could get wrong, and a file hashed for
/// nothing costs a rebuild, never a stale union. A world-writable working directory is the one
/// rule copied, because the file in it is the one a stranger can write. Only regular files are
/// read, up to [`CONFIG_BOUND`] bytes (see [`config_stamp`]).
pub(super) fn configs(
    ansible_config: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
    cwd: &Path,
) -> Vec<(PathBuf, Vec<u8>)> {
    let mut candidates = Vec::new();
    if let Some(explicit) = ansible_config {
        let mut forms = vec![PathBuf::from(explicit)];
        if let Some(text) = explicit.to_str() {
            forms.push(PathBuf::from(expanded(text, home, |name| {
                std::env::var(name).ok()
            })));
        }
        for form in forms {
            candidates.push(form.join("ansible.cfg"));
            candidates.push(form);
        }
    }
    if !crate::config::is_world_writable(cwd) {
        candidates.push(cwd.join("ansible.cfg"));
    }
    if let Some(home) = home {
        candidates.push(home.join(".ansible.cfg"));
    }
    candidates.push(crate::dirs::system_config().join("ansible.cfg"));
    candidates
        .into_iter()
        .filter_map(|path| config_stamp(&path).map(|text| (path, text)))
        .collect()
}

/// `text` as ansible-core's `unfrackpath` reads a path: `$VAR` and `${VAR}` replaced by their
/// values (an unset one left as written, as `os.path.expandvars` does), then a leading `~` by
/// `home`. `ANSIBLE_CONFIG='~/proj/ansible.cfg'` is left unexpanded by a Dockerfile `ENV`, a
/// systemd `Environment=` or a CI variable, and ansible-core still reads the file.
pub(super) fn expanded(
    text: &str,
    home: Option<&Path>,
    var: impl Fn(&str) -> Option<String>,
) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let (name, used) = if let Some(braced) = after.strip_prefix('{') {
            match braced.find('}') {
                Some(end) => (&braced[..end], end + 2),
                None => ("", 0),
            }
        } else {
            let end = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(after.len());
            (&after[..end], end)
        };
        match (!name.is_empty()).then(|| var(name)).flatten() {
            Some(value) => out.push_str(&value),
            None => out.push_str(&rest[at..=at + used]),
        }
        rest = &after[used..];
    }
    out.push_str(rest);
    match (home, out.strip_prefix('~')) {
        (Some(home), Some(tail)) if tail.is_empty() || tail.starts_with('/') => {
            format!("{}{tail}", home.display())
        }
        _ => out,
    }
}

/// [`key`] with the process's part handed in.
///
/// The environment is `ANSIBLE_*` (every setting ansible-core reads there), `PYTHON*` (which
/// ansible-core the interpreter imports) and `HOME` (where `~` puts the collections). `files` is
/// every file read for the key, with its contents or its stamp. The working directory is in when
/// `pinned` ([`reads_through`]); otherwise every path under it is written relative to it. The controller's own binary (`controller`, its size and mtime) is in because the
/// code that reads an entry back, refusals and fact keys, can change between two builds that
/// share a version number.
#[expect(
    clippy::too_many_arguments,
    reason = "everything a key names, each read from the process by `key`"
)]
pub(super) fn key_from(
    controller: Option<&Source>,
    interpreter: &InterpreterId,
    modules: &BTreeSet<String>,
    asked: &[String],
    env: &[(OsString, OsString)],
    files: &[(PathBuf, Vec<u8>)],
    cwd: &Path,
    pinned: bool,
) -> CacheKey {
    let here = if pinned {
        Vec::new()
    } else {
        cwd.as_os_str().as_encoded_bytes().to_vec()
    };
    let mut hasher = blake3::Hasher::new();
    // Each field carries its length, so no two different lists hash as one.
    let mut field = |bytes: &[u8]| {
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    };
    field(&FORMAT.to_le_bytes());
    field(env!("CARGO_PKG_VERSION").as_bytes());
    match controller {
        Some(exe) => {
            field(&exe.len.to_le_bytes());
            field(&exe.mtime_ns.to_le_bytes());
        }
        None => field(b"no controller binary"),
    }
    field(crate::python::HELPER.as_bytes());
    field(interpreter.path.as_os_str().as_encoded_bytes());
    field(interpreter.real.as_os_str().as_encoded_bytes());
    field(&interpreter.len.to_le_bytes());
    field(&interpreter.mtime_ns.to_le_bytes());
    field(b"modules");
    for module in modules {
        field(module.as_bytes());
    }
    field(b"asked");
    for name in asked {
        field(name.as_bytes());
    }
    field(b"env");
    let mut read: Vec<&(OsString, OsString)> = env
        .iter()
        .filter(|(name, _)| {
            let name = name.as_encoded_bytes();
            name.starts_with(b"ANSIBLE_") || name.starts_with(b"PYTHON") || name == b"HOME"
        })
        .collect();
    read.sort();
    for (name, value) in read {
        field(name.as_encoded_bytes());
        field(&relative_to(value.as_encoded_bytes(), &here));
    }
    field(b"cfg");
    for (path, text) in files {
        field(&relative_to(path.as_os_str().as_encoded_bytes(), &here));
        field(&relative_to(text, &here));
    }
    if pinned {
        field(b"cwd");
        field(cwd.as_os_str().as_encoded_bytes());
    }
    CacheKey(hasher.finalize().to_hex().to_string())
}
