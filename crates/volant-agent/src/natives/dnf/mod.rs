// SPDX-License-Identifier: GPL-3.0-or-later
//! `dnf`, answered in the agent when every package the task names is already installed and the
//! repository metadata is still fresh, so the module has nothing to do and nothing to fetch.
//! Every other task goes to the Python module, handed back before anything on the host changed.
//!
//! Read from `modules/dnf.py` of ansible-core 2.19.12 and from `modules/dnf.py` plus
//! `module_utils/_embed/dnf.py` of 2.22.1, whose answer for such a task, in normal and in check
//! mode, is `{"msg": "Nothing to do", "changed": false, "results": [], "rc": 0}`. The native
//! only reads the host, so it answers in check mode as well.
//!
//! The decision, in order, each step a hand-back: the arguments (plain package names, `state`
//! present or installed), the root user, no dnf lock file, the Python bindings of dnf, the
//! configuration (`dnf.conf` and the `.repo` files, read as plain INI), metadata of every
//! enabled repository younger than its `metadata_expire`, and `rpm -q` finding every name.
//!
//! Known limits: dnf plugins that change repositories or excludes at run time are not modelled;
//! with several cache directories for one repository the native hands back; the bindings check
//! looks at `/usr/lib/python3*` only. The cache directory of a repository is taken by its name
//! and not by the hash of its URL: after a change of `$releasever` or of a URL that leaves the
//! `.repo` file's modification time alone, the module would fetch into a new directory, and
//! the native answers from the old one while it is fresh.

use std::collections::{BTreeMap, BTreeSet};
use std::time::SystemTime;

use serde_json::{Map, Value, json};

use super::common::{clock, native_run};
use super::runtime::{Clock, Root, Stop, bin_path, run as run_program};
use super::{Native, NativeRun};
use crate::modules::Context;

mod repos;
mod request;
#[cfg(all(test, target_os = "linux"))]
pub(super) mod tests;

pub const NATIVE: Native = Native {
    name: "dnf",
    aliases: &[],
    enabled: true,
    run,
};

const CACHE: &str = "/var/cache/dnf";

fn run(args: &Map<String, Value>, context: &Context, cancelled: &dyn Fn() -> bool) -> NativeRun {
    let mut env: BTreeMap<String, String> = std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    env.extend(context.environment.clone());
    // SAFETY: `geteuid` reads the calling process's own credentials and cannot fail.
    let uid = unsafe { libc::geteuid() };
    native_run(
        answer(
            args,
            &Root::real(),
            &env,
            uid,
            SystemTime::now(),
            clock(context, cancelled),
        ),
        context,
    )
}

fn answer(
    args: &Map<String, Value>,
    root: &Root,
    env: &BTreeMap<String, String>,
    uid: u32,
    now: SystemTime,
    clock: Clock,
) -> Result<Map<String, Value>, Stop> {
    let names = request::names(args)?;
    if uid != 0 {
        return Err("the task does not run as root".into());
    }
    let cache = std::fs::read_dir(root.path(CACHE))
        .map_err(|error| format!("{CACHE} cannot be read: {}", error.kind()))?
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    if cache.iter().any(|name| name.ends_with("_lock.pid")) {
        return Err(format!("{CACHE} holds a dnf lock file").into());
    }
    if !has_bindings(root) {
        return Err("the dnf Python bindings are not under /usr/lib/python3*".into());
    }
    repos::check_fresh(root, &cache, now)?;
    installed(root, env, clock, &names)?;
    let Value::Object(result) =
        json!({"msg": "Nothing to do", "changed": false, "results": [], "rc": 0})
    else {
        unreachable!("a JSON object");
    };
    Ok(result)
}

/// Whether some `/usr/lib/python3*/site-packages/dnf/__init__.py` exists.
fn has_bindings(root: &Root) -> bool {
    std::fs::read_dir(root.path("/usr/lib")).is_ok_and(|entries| {
        entries.filter_map(Result::ok).any(|entry| {
            entry.file_name().to_string_lossy().starts_with("python3")
                && entry.path().join("site-packages/dnf/__init__.py").is_file()
        })
    })
}

/// `rpm -q` finds every name: it exits 0 and prints exactly the names asked, a name more than
/// once when several versions are installed.
fn installed(
    root: &Root,
    env: &BTreeMap<String, String>,
    clock: Clock,
    names: &[String],
) -> Result<(), Stop> {
    let rpm = bin_path(root, env, "rpm").ok_or("rpm is not on the task's PATH")?;
    let mut args = vec!["-q", "--qf", "%{NAME}\\n", "--"];
    args.extend(names.iter().map(String::as_str));
    let Some((rc, stdout)) = run_program(env, clock, &rpm, &args)? else {
        return Err("rpm could not be started".into());
    };
    if rc != 0 {
        return Err(format!("rpm -q exited with status {rc}").into());
    }
    let printed: BTreeSet<&str> = stdout.lines().filter(|line| !line.is_empty()).collect();
    let asked: BTreeSet<&str> = names.iter().map(String::as_str).collect();
    if printed != asked {
        return Err("rpm -q printed names other than the ones asked".into());
    }
    Ok(())
}
