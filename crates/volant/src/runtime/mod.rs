// SPDX-License-Identifier: GPL-3.0-or-later
//! The controller's own Python and ansible-core: the pinned builds of `manifest.toml`, the host
//! platform they are chosen for, their download, checked against the pinned hash before use, and
//! the runtimes installed from them.

pub(crate) mod collections;
pub(crate) mod extras;
pub(crate) mod fetch;
pub(crate) mod install;
pub(crate) mod manifest;
pub(crate) mod pack;
pub(crate) mod resolve;
pub(crate) mod tool;
pub(crate) mod wsl;

pub use resolve::Mode;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What a refusal to manage the runtime tells the user to do instead.
pub(crate) const INSTEAD: &str = "set VOLANT_PYTHON to an interpreter that has ansible-core 2.22.1";

/// The ansible-core series Volant follows, `2.22`: the one of the version it pins.
pub(crate) fn core_series() -> String {
    let pinned = crate::vars::ansible_version();
    format!("{}.{}", pinned["major"], pinned["minor"])
}

/// Whether ansible-core `version` is of the series Volant follows.
pub(crate) fn in_series(version: &str) -> bool {
    version
        .strip_prefix(&core_series())
        .is_some_and(|patch| patch.starts_with('.'))
}

/// The refusal of `python`, whose ansible-core is `found`, when that is outside the series of
/// the ansible-core Volant pins; `None` within it. Later series rename what the helper calls, so
/// it stops here, before the first task, instead of failing each one with a traceback.
pub(crate) fn unsupported_core(python: &str, found: &str) -> Option<String> {
    if in_series(found) {
        return None;
    }
    let pinned = crate::vars::ansible_version();
    let series = core_series();
    let way = if std::env::var_os("VOLANT_PYTHON").is_some() {
        "unset VOLANT_PYTHON and set VOLANT_RUNTIME=managed"
    } else {
        "set VOLANT_RUNTIME=managed"
    };
    Some(format!(
        "{python} has ansible-core {found}, and Volant supports ansible-core {series} only: {way} \
         to run under Volant's own runtime, which has ansible-core {}",
        pinned["full"].as_str().unwrap_or_default()
    ))
}

/// The directory the runtimes are installed in: `<data>/runtime`, under
/// [`crate::dirs::data_root`]. Relative values are ignored, as for the cache.
pub(crate) fn runtimes_dir() -> Result<PathBuf, String> {
    // On Windows the runtime lives in the WSL distribution, where its interpreter runs.
    if cfg!(windows) {
        return wsl::root().map(PathBuf::from);
    }
    crate::dirs::data_root()
        .filter(|data| data.is_absolute())
        .map(|data| data.join("runtime"))
        .ok_or_else(|| {
            if cfg!(windows) {
                format!(
                    "LOCALAPPDATA names no absolute directory to install the Python runtime in: \
                     set LOCALAPPDATA, or {INSTEAD}"
                )
            } else {
                format!(
                    "neither XDG_DATA_HOME nor HOME names an absolute directory to install the \
                     Python runtime in: set HOME, or {INSTEAD}"
                )
            }
        })
}

/// What `volant runtime status` says about the managed runtime: its name, whether and where
/// it is installed, the platform it is for, and the other runtimes left installed.
pub(crate) fn status(runtimes: &Path, manifest: &manifest::Manifest) -> String {
    let id = manifest.id();
    let mut lines = resolve::describe();
    lines.push(format!("managed runtime: {id}"));
    let installed = install::installed(runtimes, &id);
    lines.push(match &installed {
        Some(done) => format!("  installed: {}", done.python.display()),
        None => format!(
            "  not installed: `volant runtime install` puts it in {}",
            if cfg!(windows) {
                format!("{}/{id}", runtimes.display())
            } else {
                runtimes.join(&id).display().to_string()
            }
        ),
    });
    if cfg!(windows) {
        lines.push(format!(
            "  distribution: {} (WSL)",
            crate::python::crossing::distro_name().unwrap_or_else(|| "the default".to_owned())
        ));
    }
    if let Some(done) = &installed {
        let sets = extras::installed_sets(&done.dir);
        lines.push(if sets.is_empty() {
            "  extras: none (`volant runtime install --extras windows,network` adds them)"
                .to_owned()
        } else {
            format!("  extras: {}", sets.join(", "))
        });
    }
    lines.push(match host_triple() {
        Ok(triple) => format!("  platform: {triple}"),
        Err(e) => format!("  platform: {e}"),
    });
    let others: Vec<String> = install::list(runtimes)
        .into_iter()
        .filter(|other| *other != id)
        .collect();
    if !others.is_empty() {
        lines.push(format!(
            "other runtimes (`volant runtime remove <name>` deletes one): {}",
            others.join(", ")
        ));
    }
    lines.join("\n") + "\n"
}

/// The manifest triple whose Python runs on this host: its architecture and, on Linux, its C
/// library. Volant's own build target does not decide it: a static musl controller on a glibc
/// host needs the glibc Python.
pub(crate) fn host_triple() -> Result<String, String> {
    if cfg!(windows) {
        return wsl::triple();
    }
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let musl = || {
        let ldd = Command::new("ldd")
            .arg("--version")
            .stdin(Stdio::null())
            .output()
            .ok()
            .map(|out| {
                let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
                text.push_str(&String::from_utf8_lossy(&out.stderr));
                text
            });
        is_musl(
            ldd.as_deref(),
            Path::new(&format!("/lib/ld-musl-{arch}.so.1")).exists(),
        )
    };
    triple(os, arch, musl)
}

/// The triple for `os` and `arch`; `musl` is only asked on Linux.
fn triple(os: &str, arch: &str, musl: impl FnOnce() -> bool) -> Result<String, String> {
    match (os, arch) {
        ("linux", "x86_64" | "aarch64") => {
            let libc = if musl() { "musl" } else { "gnu" };
            Ok(format!("{arch}-unknown-linux-{libc}"))
        }
        ("macos", "x86_64" | "aarch64") => Ok(format!("{arch}-apple-darwin")),
        _ => Err(format!(
            "a managed Python is not supported on {os} {arch} yet: {INSTEAD}"
        )),
    }
}

/// Whether the host's C library is musl, from what `ldd --version` printed (glibc's names
/// itself, musl's names itself) or, when that says neither, from musl's loader being installed.
fn is_musl(ldd: Option<&str>, musl_loader: bool) -> bool {
    let ldd = ldd.unwrap_or_default().to_ascii_lowercase();
    if ldd.contains("musl") {
        true
    } else if ldd.contains("glibc") || ldd.contains("gnu libc") {
        false
    } else {
        musl_loader
    }
}

#[cfg(test)]
mod tests;
