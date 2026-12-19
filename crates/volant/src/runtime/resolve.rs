// SPDX-License-Identifier: GPL-3.0-or-later
//! Which Python the controller runs ansible-core under: the one order the helper, the union cache
//! key and `volant runtime status` all read.
//!
//! 1. `VOLANT_PYTHON`, alone when it is set, whatever the mode: it names the interpreter;
//! 2. Volant's runtime, when it is installed (not under `system`);
//! 3. `$VIRTUAL_ENV/bin/python`, then 4. `python3` from `PATH` (not under `managed`);
//! 5. when none of them has ansible-core, Volant's runtime installed there and then (not under
//!    `system`, and never for a run that only gathers facts).

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};

use super::install::{self, Installed};
use super::manifest::Manifest;
use super::runtimes_dir;

/// `[volant] runtime`, or `VOLANT_RUNTIME`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Volant's runtime when it is installed, else the system's Python, else Volant's runtime
    /// installed on first need.
    #[default]
    Auto,
    /// Volant's runtime only, installed on first need.
    Managed,
    /// The system's Python only; nothing is installed.
    System,
}

impl Mode {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Mode::Auto => "auto",
            Mode::Managed => "managed",
            Mode::System => "system",
        }
    }

    pub(crate) fn parse(word: &str) -> Option<Mode> {
        match word {
            "auto" => Some(Mode::Auto),
            "managed" => Some(Mode::Managed),
            "system" => Some(Mode::System),
            _ => None,
        }
    }
}

/// Why an interpreter is a candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    Explicit,
    Managed,
    VirtualEnv,
    Path,
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Origin::Explicit => "VOLANT_PYTHON",
            Origin::Managed => "Volant's runtime",
            Origin::VirtualEnv => "VIRTUAL_ENV",
            Origin::Path if cfg!(windows) => "python3 on the WSL distribution's PATH",
            Origin::Path => "python3 on PATH",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub(crate) python: String,
    pub(crate) origin: Origin,
}

static MODE: OnceLock<Mode> = OnceLock::new();

/// Sets the mode for the rest of the process from the configuration a run has just read.
pub(crate) fn configured(config: crate::config::Config) -> crate::config::Config {
    _ = MODE.set(config.runtime);
    config
}

/// The mode the run set. Before that, or in a process that never reads a configuration (the
/// library's own tests), `system`: nothing is installed behind a caller's back.
pub(crate) fn mode() -> Mode {
    MODE.get().copied().unwrap_or(Mode::System)
}

/// The interpreters to try, in order, without running anything. `managed` is Volant's runtime's
/// interpreter when it is installed.
pub(crate) fn candidates(
    mode: Mode,
    explicit: Option<&str>,
    virtual_env: Option<&str>,
    managed: Option<PathBuf>,
) -> Vec<Candidate> {
    let candidate = |python: String, origin| Candidate { python, origin };
    if let Some(python) = explicit {
        return vec![candidate(python.to_owned(), Origin::Explicit)];
    }
    let mut out = Vec::new();
    if mode != Mode::System
        && let Some(python) = managed
    {
        out.push(candidate(python.display().to_string(), Origin::Managed));
    }
    if mode != Mode::Managed {
        if let Some(env) = virtual_env {
            out.push(candidate(format!("{env}/bin/python"), Origin::VirtualEnv));
        }
        out.push(candidate("python3".to_owned(), Origin::Path));
    }
    out
}

/// `VIRTUAL_ENV`, the active virtual environment. Never on Windows, where the interpreter is a
/// Linux one in WSL and a virtual environment the controller's shell activated is a Windows one.
pub(crate) fn virtual_env() -> Option<String> {
    std::env::var("VIRTUAL_ENV").ok().filter(|_| !cfg!(windows))
}

/// This process's candidates: the environment, the mode, and Volant's runtime when it is
/// installed, which costs two `stat`s once the manifest has been read.
pub(crate) fn current(explicit: Option<&str>, virtual_env: Option<&str>) -> Vec<Candidate> {
    let mode = mode();
    let managed = (explicit.is_none() && mode != Mode::System)
        .then(managed)
        .flatten()
        .map(|done| done.python);
    candidates(mode, explicit, virtual_env, managed)
}

/// The interpreter the controller reports as its own, fixed for the process by the first thing
/// that needs it: the helper starting, or [`controller_python`].
static CONTROLLER_PYTHON: OnceLock<Option<String>> = OnceLock::new();

/// Records the interpreter the Python helper runs under. Only the first one counts: a value
/// already read stays what every host and task saw.
pub(crate) fn note_helper_python(python: &str) {
    _ = CONTROLLER_PYTHON.set(Some(python.to_owned()));
}

/// `python` as a file that exists: a path as it is, a bare name looked up on `PATH`. On Windows
/// the interpreter is in WSL, and it is named as it was given.
#[cfg(any(unix, not(test)))]
fn locate(python: &str) -> Option<String> {
    if cfg!(windows) {
        return Some(python.to_owned());
    }
    if python.contains('/') {
        return Path::new(python).is_file().then(|| python.to_owned());
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(python))
        .find(|path| path.is_file())
        .map(|path| path.display().to_string())
}

/// The interpreter the helper runs or will run under, chosen as `find_python` chooses: the first
/// candidate with ansible-core; else, when the mode allows an install, the interpreter the
/// install will leave; else none.
#[cfg(any(unix, not(test)))]
pub(super) fn pick(
    list: &[Candidate],
    install_to: impl FnOnce() -> Option<String>,
) -> Option<String> {
    list.iter()
        .find(|candidate| has_ansible(&candidate.python))
        .map(|candidate| locate(&candidate.python).unwrap_or_else(|| candidate.python.clone()))
        .or_else(install_to)
}

/// What the implicit localhost's `ansible_python_interpreter` and `ansible_playbook_python` are,
/// the reference's `sys.executable`. Started through a link named like an ansible-core program
/// and without `VOLANT_PYTHON`, that is the Python of the program the link hides on `PATH`, the
/// one the same command would have started: a tool that installs its Python libraries next to
/// ansible-core, as Molecule does, finds them there. Otherwise it is [`helper_python`].
#[cfg(not(test))]
pub(crate) fn controller_python() -> Option<String> {
    static SHADOWED: OnceLock<Option<String>> = OnceLock::new();
    SHADOWED
        .get_or_init(|| {
            if std::env::var_os("VOLANT_PYTHON").is_some() {
                return None;
            }
            let program = std::env::args_os().next()?;
            crate::cli::subcommand_for(&program)?;
            let own = std::env::current_exe().ok()?.canonicalize().ok()?;
            shadowed(
                Path::new(&program).file_name()?,
                &own,
                &std::env::var_os("PATH")?,
            )
        })
        .clone()
        .or_else(helper_python)
}

/// The interpreter on the `#!` line of the first file named `name` on `path` that is not
/// `own`, when that line names one Python interpreter that exists. A wrapper a shell runs names
/// none: what it starts in turn is not written on its first line.
pub(crate) fn shadowed(
    name: &std::ffi::OsStr,
    own: &Path,
    path: &std::ffi::OsStr,
) -> Option<String> {
    use std::io::BufRead;
    let script = std::env::split_paths(path)
        .map(|dir| dir.join(name))
        .filter(|file| file.is_file())
        .find(|file| file.canonicalize().ok().as_deref() != Some(own))?;
    let mut line = String::new();
    std::io::BufReader::new(std::fs::File::open(script).ok()?)
        .read_line(&mut line)
        .ok()?;
    let python = line.strip_prefix("#!")?.trim();
    let named_python = Path::new(python)
        .file_name()?
        .to_str()?
        .starts_with("python");
    (named_python && !python.contains(char::is_whitespace) && Path::new(python).is_file())
        .then(|| python.to_owned())
}

/// The interpreter the helper runs or will run under. Resolved once per process, on first need;
/// nothing is installed.
#[cfg(not(test))]
pub(crate) fn helper_python() -> Option<String> {
    CONTROLLER_PYTHON
        .get_or_init(|| {
            let explicit = std::env::var("VOLANT_PYTHON").ok();
            let virtual_env = virtual_env();
            pick(
                &current(explicit.as_deref(), virtual_env.as_deref()),
                || {
                    if !may_install(mode(), explicit.as_deref()) {
                        return None;
                    }
                    if cfg!(windows) {
                        return super::wsl::interpreter(&pinned().ok()?.id());
                    }
                    let dir = runtimes_dir().ok()?.join(pinned().ok()?.id());
                    Some(install::interpreter(&dir).display().to_string())
                },
            )
        })
        .clone()
}

#[cfg(test)]
thread_local! {
    static TEST_PYTHON: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// In a test the answer is whatever the test set on its own thread, `None` otherwise, so the
/// machine running the tests never shows through.
#[cfg(test)]
pub(crate) fn controller_python() -> Option<String> {
    TEST_PYTHON.with_borrow(Clone::clone)
}

#[cfg(test)]
pub(crate) fn helper_python() -> Option<String> {
    controller_python()
}

#[cfg(test)]
pub(crate) fn set_test_python(python: Option<&str>) {
    TEST_PYTHON.with_borrow_mut(|held| *held = python.map(str::to_owned));
}

/// The flag that keeps the working directory off the interpreter's module path. Without it,
/// `python -c` and `python -m` import `ansible.py` or `json.py` from the directory the run starts
/// in, ahead of the real module, as `ansible-playbook` (a script) never does. It leaves
/// `PYTHONPATH` and the user site alone: they are how a user's own interpreter finds its
/// ansible-core. Python 3.11 added it, and ansible-core 2.19 needs that version too.
pub(crate) const NO_CWD_IMPORTS: &str = "-P";

/// Whether `python` imports ansible-core. The probe is the import itself rather than a version
/// string: an interpreter that cannot import `ansible` cannot build a payload, whatever it reports.
pub(crate) fn has_ansible(python: &str) -> bool {
    // Once per path and process: the helper's choice and the controller's interpreter variable
    // read the same answer, and no interpreter is started twice.
    static PROBED: Mutex<BTreeMap<String, bool>> = Mutex::new(BTreeMap::new());
    if let Some(known) = PROBED
        .lock()
        .ok()
        .and_then(|seen| seen.get(python).copied())
    {
        return known;
    }
    let has = imports_ansible(python);
    if let Ok(mut seen) = PROBED.lock() {
        seen.insert(python.to_owned(), has);
    }
    has
}

/// [`imports`] of `ansible`, taken from the union cache's directory while a yes kept there still
/// stands, and kept there when it is a yes: see `union_cache::probe`. On Windows the pinned
/// runtime's answer comes with the runtime's facts (`wsl::facts`), in the same start of `wsl.exe`.
fn imports_ansible(python: &str) -> bool {
    if cfg!(windows)
        && let Some(known) = super::wsl::imports_ansible(python)
    {
        return known;
    }
    let dir = crate::union_cache::cache_dir();
    if dir
        .as_deref()
        .is_some_and(|dir| crate::union_cache::recalled(dir, python))
    {
        return true;
    }
    let Some(found) = imports(python, "ansible", None) else {
        return false;
    };
    if let Some(dir) = dir {
        crate::union_cache::remember(&dir, python, Path::new(&found));
    }
    true
}

/// The file `module` is imported from when `python`, started in `dir` (the working directory when
/// `None`), imports it, empty for a module without one; `None` when it does not.
pub(super) fn imports(python: &str, module: &str, dir: Option<&Path>) -> Option<String> {
    let mut probe = crate::python::crossing::command(
        python,
        &[
            NO_CWD_IMPORTS,
            "-c",
            &format!("import sys, {module}; sys.stdout.write({module}.__file__ or '')"),
        ],
        &[],
    );
    if let Some(dir) = dir {
        probe.current_dir(dir);
    }
    let out = probe
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// What `volant runtime status` says about the resolution: the mode, the interpreter the next
/// run would use and why, and every candidate in order.
pub(crate) fn describe() -> Vec<String> {
    let explicit = std::env::var("VOLANT_PYTHON").ok();
    let virtual_env = virtual_env();
    let mode = mode();
    let list = current(explicit.as_deref(), virtual_env.as_deref());
    let next = match list.iter().find(|candidate| has_ansible(&candidate.python)) {
        Some(found) => format!("{} ({})", found.python, found.origin),
        None if may_install(mode, explicit.as_deref()) => {
            "Volant's runtime, installed when the run needs it".to_owned()
        }
        None => "nothing: no candidate has ansible-core".to_owned(),
    };
    let mut lines = vec![
        format!("runtime mode: {}", mode.name()),
        format!("next run uses: {next}"),
    ];
    lines.extend(
        list.iter()
            .map(|candidate| format!("  candidate: {} ({})", candidate.python, candidate.origin)),
    );
    lines
}

/// The pinned manifest, read once per process.
pub(crate) fn pinned() -> Result<&'static Manifest, String> {
    static PINNED: OnceLock<Result<Manifest, String>> = OnceLock::new();
    PINNED
        .get_or_init(Manifest::pinned)
        .as_ref()
        .map_err(Clone::clone)
}

/// Volant's runtime, when it is installed.
pub(crate) fn managed() -> Option<Installed> {
    install::installed(&runtimes_dir().ok()?, &pinned().ok()?.id())
}

/// Whether a run may install the runtime when no candidate has ansible-core.
pub(crate) fn may_install(mode: Mode, explicit: Option<&str>) -> bool {
    explicit.is_none() && mode != Mode::System
}

/// Installs Volant's runtime and returns its interpreter. A runtime already in place that has
/// lost its ansible-core (a file deleted by hand, a disk error) is refused rather than handed back.
pub(crate) fn install_now() -> Result<String, String> {
    let done = install::install(&runtimes_dir()?, pinned()?)?;
    let python = done.python.display().to_string();
    if !has_ansible(&python) {
        let id = done.id;
        return Err(format!(
            "Volant's runtime {id} is installed but cannot import ansible-core: run \
             `volant runtime remove {id}`, then `volant runtime install`"
        ));
    }
    Ok(python)
}

/// What the refusal adds when no candidate has ansible-core: the way to Volant's own runtime
/// the mode leaves open. Nothing under `VOLANT_PYTHON`, which wins over the runtime.
pub(crate) fn hint(mode: Mode, explicit: bool) -> &'static str {
    match mode {
        _ if explicit => "",
        Mode::System => {
            ". Volant can also install its own with `volant runtime install`, used when \
             `[volant] runtime` is not `system`"
        }
        Mode::Auto | Mode::Managed => ", or run `volant runtime install`",
    }
}
