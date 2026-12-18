// SPDX-License-Identifier: GPL-3.0-or-later
//! What crosses between the controller and its Python. ansible-core has no Windows controller, so
//! on Windows the interpreter is a Linux one in WSL: it is started through the launcher
//! ([`crate::wsl`]), and every path that goes into it or comes out of it is translated here, by
//! WSL's rules. On Unix nothing is translated and the interpreter starts as any program does.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;

use crate::value::{Map, Value};

/// The interpreter `python` names and the distribution it runs in: `wsl:<distro>:<path>` picks
/// one, and anything else runs in the one the launcher chooses.
pub(crate) fn interpreter(python: &str) -> (Option<String>, &str) {
    match python
        .strip_prefix("wsl:")
        .and_then(|rest| rest.split_once(':'))
    {
        Some((distro, path)) if !distro.is_empty() => (Some(distro.to_string()), path),
        _ => (crate::wsl::distro(), python),
    }
}

/// `python args`, with `env` set for it: here on Unix; on Windows in the distribution, with the
/// controller's `ANSIBLE_*` variables carried over, and every value that holds Windows paths
/// translated.
pub(crate) fn command(python: &str, args: &[&str], env: &[(&str, &str)]) -> Command {
    if !cfg!(windows) {
        let mut command = Command::new(python);
        command.args(args).envs(env.iter().copied());
        return command;
    }
    let mut carried: Vec<(String, String)> = env
        .iter()
        .map(|(name, value)| ((*name).to_string(), env_value(value)))
        .collect();
    for (name, value) in std::env::vars() {
        if name.starts_with("ANSIBLE_") && !carried.iter().any(|(given, _)| *given == name) {
            let value = env_value(&value);
            carried.push((name, value));
        }
    }
    let carried: Vec<(&str, &str)> = carried
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let (distro, path) = interpreter(python);
    crate::wsl::command(distro.as_deref(), None, path, args, &carried)
}

/// A controller path as the helper reads it: on Windows, `C:\work` is `/mnt/c/work` and a
/// relative path keeps its place with `/` between its parts.
pub(crate) fn path_in(path: &str) -> String {
    if cfg!(windows) {
        linux_form(path)
    } else {
        path.to_string()
    }
}

/// [`path_in`] for every element of a list.
pub(crate) fn paths_in(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|path| path_in(&path.to_string_lossy()))
        .collect()
}

/// A path the helper names, as the controller reads it: on Windows `/mnt/c/work` is `C:\work`,
/// and a file of the distribution's own is under `\\wsl.localhost\<distro>`.
pub(crate) fn path_out(linux: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(crate::wsl::windows_path(linux, distro_name().as_deref()))
    } else {
        PathBuf::from(linux)
    }
}

/// The play variables that hold controller paths, which a filter, a lookup or an action plugin
/// reads to find a file. Any other variable is data, and a Windows path in it is meant for the
/// host that reads it.
const PATH_VARS: [&str; 7] = [
    "playbook_dir",
    "inventory_dir",
    "inventory_file",
    "role_path",
    "ansible_config_file",
    "ansible_search_path",
    "_volant_search_path",
];

/// [`PATH_VARS`] in `vars` as the helper reads them, a list element by element.
pub(crate) fn vars_in(vars: &mut Map<String, Value>) {
    if cfg!(windows) {
        linux_vars(vars);
    }
}

/// Marks in `vars`, the variables of `from` an action plugin reads, every template the playbook
/// wrote that is still unrendered inside a list or a mapping: `{UNRENDERED: text}`, which the
/// helper trusts as a template again. ansible-core renders such a value when the plugin reads it,
/// so `template` under `--diff` renders `{{ c.m }}` of `ents: [{m: "{{ am }}"}]` as it does
/// without. A managed host's text stays data. Answers the names that hold a mark.
pub(crate) fn templates_in(
    vars: &mut Map<String, Value>,
    from: &crate::vars::HostVars,
) -> Vec<String> {
    let mut marked = Vec::new();
    for (name, value) in vars.iter_mut() {
        if let Some(tree) = from.tree(name)
            && crate::template::holds_trusted_template(value, Some(tree))
        {
            mark(value, tree);
            marked.push(name.clone());
        }
    }
    marked
}

/// The run's `-e` as an inventory plugin of the helper reads them, each template marked.
pub(crate) fn extra_in(vars: &crate::tags::Tagged) -> Value {
    let mut out = vars.as_map().clone();
    for (name, value) in out.iter_mut() {
        if let Some(tree) = vars.tree(name) {
            mark(value, tree);
        }
    }
    Value::from(out)
}

/// [`templates_in`] for one value and its tags.
fn mark(value: &mut Value, tree: &crate::tags::TagTree) {
    match value {
        Value::String(_) => {
            if crate::tags::is_trusted(tree.own()) && crate::template::holds_template(value) {
                let text = value.take();
                *value = crate::value::json!({ crate::template::UNRENDERED: text });
            }
        }
        Value::Array(items) => {
            for (i, item) in Arc::make_mut(items).iter_mut().enumerate() {
                if let Some(tree) = tree.index(i) {
                    mark(item, tree);
                }
            }
        }
        Value::Object(map) => {
            for (at, (key, item)) in Arc::make_mut(map).iter_mut().enumerate() {
                if let Some(tree) = tree.at_nth(at, key) {
                    mark(item, tree);
                }
            }
        }
        _ => {}
    }
}

/// `args` of an action plugin as the helper reads them: its `src`, when it names a controller
/// file by an absolute path.
pub(crate) fn args_in(args: &mut Map<String, Value>) {
    if cfg!(windows)
        && let Some(Value::String(src)) = args.get_mut("src")
        && is_windows_absolute(src)
    {
        *src = Arc::new(linux_form(src));
    }
}

/// [`vars_in`]'s translation, on every platform.
fn linux_vars(vars: &mut Map<String, Value>) {
    for name in PATH_VARS {
        match vars.get_mut(name) {
            Some(Value::String(path)) => *path = Arc::new(linux_form(path)),
            Some(Value::Array(list)) => {
                for entry in Arc::make_mut(list).iter_mut() {
                    if let Value::String(path) = entry {
                        *path = Arc::new(linux_form(path));
                    }
                }
            }
            _ => {}
        }
    }
}

/// [`path_in`]'s translation, on every platform.
fn linux_form(path: &str) -> String {
    crate::wsl::linux_path(path).unwrap_or_else(|| path.replace('\\', "/"))
}

/// Whether `path` is an absolute Windows path: a drive and its root, or a share. On Windows such a
/// path is a file of the controller's, and anything else a Linux path of the distribution.
pub(crate) fn is_windows_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with(r"\\")
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/'))
}

/// An environment value as the helper reads it: a Windows path, or a `;` list of them, becomes a
/// Linux path or a `:` list. Anything else is left as it is: most `ANSIBLE_*` variables hold no
/// path at all.
fn env_value(value: &str) -> String {
    let parts: Vec<&str> = value.split(';').filter(|part| !part.is_empty()).collect();
    if parts.is_empty() || !parts.iter().all(|part| is_windows_absolute(part)) {
        return value.to_string();
    }
    parts
        .iter()
        .map(|part| linux_form(part))
        .collect::<Vec<_>>()
        .join(":")
}

/// The distribution the helper runs in, by name: the one named, else the one WSL starts by
/// default, as the runtime's facts say it.
pub(crate) fn distro_name() -> Option<String> {
    crate::wsl::distro().or_else(crate::runtime::wsl::default_distro)
}

/// What [`stat`] reports of a file or a directory: the path it was found at, where its links lead, its size and
/// mtime, and whether it starts with `#!`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stat {
    pub(crate) found: String,
    pub(crate) real: String,
    pub(crate) len: u64,
    pub(crate) mtime_ns: i128,
    pub(crate) script: bool,
}

/// A Python `stat(paths)` that lists each path's [`Stat`] as a JSON array, `None` for a path that
/// is not there.
pub(crate) const STAT: &str = "import json, os, shutil, sys\n\
    def stat(paths):\n\
    \x20   out = []\n\
    \x20   for p in paths:\n\
    \x20       f = p if '/' in p else shutil.which(p)\n\
    \x20       try:\n\
    \x20           s = os.stat(f)\n\
    \x20           head = b''\n\
    \x20           if os.path.isfile(f):\n\
    \x20               with open(f, 'rb') as h:\n\
    \x20                   head = h.read(2)\n\
    \x20           out.append([f, os.path.realpath(f), s.st_size, s.st_mtime_ns, head == b'#!'])\n\
    \x20       except (OSError, TypeError):\n\
    \x20           out.append(None)\n\
    \x20   return out\n";

/// Reads each path's [`Stat`] as the helper would, run under `python` in the distribution: the
/// files it reads there are Linux files, which the controller cannot `stat` through the
/// `\\wsl.localhost` share (its symbolic links do not resolve and its mtimes are not the ones
/// Linux reads). A name without a `/` is looked up on the distribution's `PATH`. `None` when the
/// interpreter did not answer; a path that is not there is `None` in the list.
pub(crate) fn stat(python: &str, paths: &[&str]) -> Option<Vec<Option<Stat>>> {
    use std::io::Write as _;
    let script = format!("{STAT}sys.stdout.write(json.dumps(stat(json.load(sys.stdin))))\n");
    // `-I` rather than `-P`, which needs 3.11: nothing of the working directory or of `PYTHON*`
    // decides what this script imports.
    let mut child = command(python, &["-I", "-c", &script], &[])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let asked = serde_json::to_vec(paths).ok()?;
    let wrote = child
        .stdin
        .take()
        .is_some_and(|mut stdin| stdin.write_all(&asked).is_ok());
    let out = child.wait_with_output().ok()?;
    if !wrote || !out.status.success() {
        return None;
    }
    let answer: Vec<Value> = serde_json::from_slice(&out.stdout).ok()?;
    (answer.len() == paths.len()).then(|| answer.iter().map(stat_of).collect())
}

/// One [`Stat`] of the list [`STAT`] writes.
pub(crate) fn stat_of(value: &Value) -> Option<Stat> {
    let [found, real, len, mtime_ns, script] = value.as_array()?.as_slice() else {
        return None;
    };
    Some(Stat {
        found: found.as_str()?.to_string(),
        real: real.as_str()?.to_string(),
        len: len.as_u64()?,
        mtime_ns: i128::from(mtime_ns.as_i64()?),
        script: script.as_bool()?,
    })
}

#[cfg(test)]
mod tests;
