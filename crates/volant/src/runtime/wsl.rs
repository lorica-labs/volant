// SPDX-License-Identifier: GPL-3.0-or-later
//! Volant's runtime on a Windows controller. The interpreter that runs ansible-core there is a
//! Linux one in the WSL distribution ([`crate::python::crossing`]), so the runtime lives in the
//! distribution too, under `~/.local/share/volant/runtime`, and every step that touches it runs
//! there: `wsl.sh` downloads, checks the hashes, unpacks, installs and holds the lock, with the
//! pins this side reads from the manifest. Nothing is downloaded, unpacked or hashed by a Windows
//! process.

use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

mod facts;

use super::install::Installed;
use super::manifest::{Manifest, Wheel};

/// The operations, as one POSIX shell script.
const SCRIPT: &str = include_str!("wsl.sh");

/// What a refusal says needed WSL.
const FEATURE: &str = "Volant's Python runtime";

/// `sh -c <script> volant <op> <args>` in the distribution: here on Unix, where only the tests
/// run it.
pub(crate) fn command(op: &str, args: &[&str]) -> Command {
    let mut argv = vec!["-c", SCRIPT, "volant", op];
    argv.extend_from_slice(args);
    if cfg!(windows) {
        crate::wsl::command(crate::wsl::distro().as_deref(), None, "/bin/sh", &argv, &[])
    } else {
        let mut command = Command::new("sh");
        command.args(argv);
        command
    }
}

/// An operation's standard output, or what failed, said with the distribution it ran in.
fn run(op: &str, args: &[&str]) -> Result<String, String> {
    let mut command = command(op, args);
    command.stdin(Stdio::null());
    let out = crate::wsl::output(&mut command, FEATURE).map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(failed(&String::from_utf8_lossy(&out.stderr), out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

/// The script's own message, or the status it ended with, and the distribution.
fn failed(said: &str, status: std::process::ExitStatus) -> String {
    let said: Vec<&str> = said
        .lines()
        .filter(|line| !line.starts_with("volant-say: ") && !line.trim().is_empty())
        .collect();
    let why = if said.is_empty() {
        format!("the runtime script ended with {status}")
    } else {
        said.join("\n")
    };
    format!("{why} (in the WSL distribution {})", distribution())
}

/// The distribution, by name, for a message. Never asks: a failure to ask is said with it.
fn distribution() -> String {
    crate::wsl::distro()
        .or_else(facts::held_distro)
        .map_or_else(
            || "WSL marks as default".to_string(),
            |name| format!("'{name}'"),
        )
}

/// Whether `runtimes` is a directory of the distribution: on Windows, any that is not written the
/// Windows way.
pub(crate) fn holds(runtimes: &Path) -> bool {
    cfg!(windows) && !crate::python::crossing::is_windows_absolute(&runtimes.to_string_lossy())
}

/// `dir` as this controller reads it: a directory of the distribution under
/// `\\wsl.localhost\<distro>`, any other as it is.
pub(crate) fn seen(dir: &Path) -> PathBuf {
    if holds(dir) {
        crate::python::crossing::path_out(&dir.to_string_lossy().replace('\\', "/"))
    } else {
        dir.to_path_buf()
    }
}

/// The pinned runtime's name, empty when there is none to ask about.
fn pinned_id() -> String {
    super::resolve::pinned()
        .map(Manifest::id)
        .unwrap_or_default()
}

/// What the distribution says of itself and of the pinned runtime ([`mod@facts`]).
pub(crate) fn facts() -> Result<facts::Facts, String> {
    facts::facts(&pinned_id())
}

/// The runtimes directory in the distribution: `$XDG_DATA_HOME/volant/runtime`, else
/// `~/.local/share/volant/runtime`.
pub(crate) fn root() -> Result<String, String> {
    facts().map(|facts| facts.root)
}

/// The name of the distribution WSL starts by default.
pub(crate) fn default_distro() -> Option<String> {
    facts().ok()?.distro
}

/// What the facts read of `path`, when it is the pinned runtime's interpreter, record or
/// ansible-core: the stat a run would otherwise start the interpreter for.
pub(crate) fn known_stat(path: &str) -> Option<crate::python::crossing::Stat> {
    facts().ok()?.stat(path).cloned()
}

/// Whether `python` imports ansible-core, when it is the pinned runtime's interpreter: asked
/// with the facts, which are asked again unless this run vouched for them.
pub(crate) fn imports_ansible(python: &str) -> Option<bool> {
    if facts().ok()?.python().as_deref() != Some(python) {
        return None;
    }
    let facts = facts::fresh(&pinned_id()).ok()?;
    Some(facts.python().as_deref() == Some(python) && facts.runtime?.ansible.is_some())
}

pub(crate) use facts::{unvouched, vouch};

/// The manifest triple of the distribution: its architecture and its C library.
pub(crate) fn triple() -> Result<String, String> {
    static TRIPLE: OnceLock<Result<String, String>> = OnceLock::new();
    TRIPLE
        .get_or_init(|| {
            let said = run("triple", &[])?;
            let mut lines = said.lines();
            let arch = lines.next().unwrap_or_default().trim().to_string();
            let ldd = lines.next().unwrap_or_default().to_string();
            let loader = lines.next() == Some("musl-loader");
            super::triple("linux", &arch, || super::is_musl(Some(&ldd), loader))
        })
        .clone()
}

/// The runtime `id` in a directory of the distribution, written as Linux paths.
fn runtime(id: &str, dir: &str) -> Installed {
    Installed {
        id: id.to_string(),
        python: PathBuf::from(format!("{dir}/python/bin/python3")),
        dir: PathBuf::from(dir),
    }
}

/// The runtime `id`, when it is installed in the distribution.
pub(crate) fn installed(id: &str) -> Option<Installed> {
    if id == pinned_id() {
        return Some(runtime(id, &facts().ok()?.runtime?.dir));
    }
    let dir = run("installed", &[id]).ok()?;
    (!dir.is_empty()).then(|| runtime(id, &dir))
}

/// The runtimes installed in the distribution.
pub(crate) fn list() -> Vec<String> {
    run("list", &[])
        .map(|names| names.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

/// The interpreter the runtime `id` has once installed.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn interpreter(id: &str) -> Option<String> {
    Some(format!("{}/{id}/python/bin/python3", root().ok()?))
}

/// Installs the pinned runtime in the distribution, unless it is there already.
pub(crate) fn install(manifest: &Manifest) -> Result<Installed, String> {
    let args = install_args(manifest, &triple()?)?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let dir = talk_and_forget(command("install", &args), |_, _| Ok(()))?;
    Ok(runtime(&manifest.id(), dir.trim()))
}

/// The `install` operation's arguments: the id, the Python build, the ansible-core version, the
/// record, then each wheel as its name, version, URL, SHA-256 and file name.
pub(crate) fn install_args(manifest: &Manifest, triple: &str) -> Result<Vec<String>, String> {
    let id = manifest.id();
    let platform = manifest.platform(triple)?;
    let record = super::install::record(&id, triple, manifest, platform);
    let mut args = vec![
        id.clone(),
        platform.python.url.clone(),
        platform.python.sha256.clone(),
        platform.python.filename()?.to_string(),
        manifest.ansible_core.clone(),
        record,
    ];
    wheel_args(&platform.wheels, &mut args)?;
    Ok(args)
}

/// Each wheel as its name, version, URL, SHA-256 and file name.
fn wheel_args(wheels: &[Wheel], args: &mut Vec<String>) -> Result<(), String> {
    for wheel in wheels {
        args.extend([
            wheel.name.clone(),
            wheel.version.clone(),
            wheel.file.url.clone(),
            wheel.file.sha256.clone(),
            wheel.file.filename()?.to_string(),
        ]);
    }
    Ok(())
}

/// Installs the extras `set` into the runtime `id` in the distribution, unless its record lists
/// the set already.
pub(crate) fn extras(id: &str, set: &str, wheels: &[Wheel]) -> Result<(), String> {
    let args = extras_args(id, set, wheels)?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    talk_and_forget(command("extras", &args), |_, _| Ok(())).map(drop)
}

/// The `extras` operation's arguments: the id, the set, the modules it must import, its record
/// entry, then each wheel.
pub(crate) fn extras_args(id: &str, set: &str, wheels: &[Wheel]) -> Result<Vec<String>, String> {
    let mut args = vec![
        id.to_string(),
        set.to_string(),
        super::manifest::imports(set).to_string(),
        super::extras::listed(wheels).to_string(),
    ];
    wheel_args(wheels, &mut args)?;
    Ok(args)
}

/// Installs the runtime packed in `file`, a controller path, after `check` accepts the record it
/// holds.
pub(crate) fn install_from(
    manifest: &Manifest,
    file: &Path,
    check: impl Fn(&str) -> Result<(), String>,
) -> Result<Installed, String> {
    let id = manifest.id();
    let archive = crate::python::crossing::path_in(&file.to_string_lossy());
    let said = talk_and_forget(
        command("install-from", &[&id, &archive, &manifest.ansible_core]),
        |record, answer| {
            let verdict = check(record);
            answer
                .write_all(if verdict.is_ok() { b"go\n" } else { b"stop\n" })
                .map_err(|e| format!("cannot answer the runtime script: {e}"))?;
            verdict.map_err(|why| {
                format!(
                    "{} is not a runtime this host can install: {why}",
                    file.display()
                )
            })
        },
    )?;
    let dir = said
        .lines()
        .find_map(|line| line.strip_prefix("installed "))
        .ok_or_else(|| format!("the runtime script did not install {id}"))?;
    Ok(runtime(&id, dir))
}

/// Runs a long operation: its `volant-say:` lines go to standard error as they come, a record
/// it prints between `record` and `end` is handed to `check` with the script's input, and the
/// rest of its output is the answer.
pub(crate) fn talk(
    mut command: Command,
    check: impl Fn(&str, &mut dyn std::io::Write) -> Result<(), String>,
) -> Result<String, String> {
    let launcher = |e: std::io::Error| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!(
                "{FEATURE} runs in WSL on a Windows controller: WSL is not installed. Install it with `wsl --install`"
            )
        } else {
            format!("cannot start the runtime script: {e}")
        }
    };
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(launcher)?;
    let stderr = child.stderr.take().expect("stderr was piped");
    let said = std::thread::spawn(move || {
        let mut kept = String::new();
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if let Some(say) = line.strip_prefix("volant-say: ") {
                eprintln!("{say}");
            } else {
                kept.push_str(&line);
                kept.push('\n');
            }
        }
        kept
    });
    let mut answer = child.stdin.take().expect("stdin was piped");
    let mut out = String::new();
    let mut record: Option<String> = None;
    let mut verdict = Ok(());
    for line in BufReader::new(child.stdout.take().expect("stdout was piped"))
        .lines()
        .map_while(Result::ok)
    {
        match (&mut record, line.as_str()) {
            (None, "record") => record = Some(String::new()),
            (Some(text), "end") => {
                verdict = check(text, &mut answer);
                record = None;
            }
            (Some(text), _) => {
                text.push_str(&line);
                text.push('\n');
            }
            (None, _) => {
                out.push_str(&line);
                out.push('\n');
            }
        }
    }
    drop(answer);
    let status = child
        .wait()
        .map_err(|e| format!("cannot wait for the runtime script: {e}"))?;
    let kept = said.join().unwrap_or_default();
    verdict?;
    if status.success() {
        return Ok(out);
    }
    if let Some(why) = crate::wsl::refusal(&kept) {
        return Err(format!(
            "{FEATURE} runs in WSL on a Windows controller: {why}"
        ));
    }
    Err(failed(&kept, status))
}

/// [`talk`], then the facts dropped: the operation changed the runtime they describe.
fn talk_and_forget(
    command: Command,
    check: impl Fn(&str, &mut dyn std::io::Write) -> Result<(), String>,
) -> Result<String, String> {
    let said = talk(command, check);
    facts::forget();
    said
}

/// Deletes the runtime `id` in the distribution, and says whether it was there.
pub(crate) fn remove(id: &str) -> Result<bool, String> {
    let said = run("remove", &[id]);
    facts::forget();
    Ok(said? == "removed")
}

/// Deletes the runtimes directory of the distribution, and returns the runtimes it held.
pub(crate) fn remove_all() -> Result<Vec<String>, String> {
    let said = run("remove-all", &[]);
    facts::forget();
    Ok(said?.lines().map(str::to_string).collect())
}

/// Packs the runtime `id` into `file`, a controller path, and returns the archive's SHA-256.
pub(crate) fn pack(id: &str, file: &Path) -> Result<String, String> {
    run(
        "pack",
        &[
            id,
            &crate::python::crossing::path_in(&file.to_string_lossy()),
        ],
    )
}

/// The SHA-256 of `file`, a controller path, read in the distribution.
pub(crate) fn sha256(file: &Path) -> Result<String, String> {
    run(
        "sha256",
        &[&crate::python::crossing::path_in(&file.to_string_lossy())],
    )
}

#[cfg(test)]
mod tests;
