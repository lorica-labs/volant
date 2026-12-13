// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the controller's own files and Ansible's well-known files are, for the platform it
//! runs on. Every read of `HOME`, `USERPROFILE`, `LOCALAPPDATA`, `PROGRAMDATA`, `SystemRoot` and the `XDG_*`
//! variables, and every `/etc/ansible` or `/usr/share/ansible` the controller names, is here.
//!
//! | What | Linux and macOS | Windows |
//! |---|---|---|
//! | home (`~`) | `HOME` | `USERPROFILE`, then `HOMEDRIVE` + `HOMEPATH` |
//! | cache | `$XDG_CACHE_HOME/volant`, else `~/.cache/volant` | `%LOCALAPPDATA%\volant\cache` |
//! | data | `$XDG_DATA_HOME/volant`, else `~/.local/share/volant` (`~/Library/Application Support/volant` on macOS) | `%LOCALAPPDATA%\volant` |
//! | system configuration | `/etc/ansible` | `%PROGRAMDATA%\ansible` |
//! | system share | `/usr/share/ansible` | none |
//! | path list separator | `:` | `;` |

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The separator of a list of directories (`roles_path`, `ANSIBLE_LIBRARY`): `C:\x:D:\y` is not
/// a list on Windows.
pub(crate) const LIST_SEPARATOR: char = if cfg!(windows) { ';' } else { ':' };

/// [`LIST_SEPARATOR`] as text, to join a list for a message.
pub(crate) const LIST_SEPARATOR_TEXT: &str = if cfg!(windows) { ";" } else { ":" };

/// The `PATH` the controller looks a program up in. A test sets its own for its thread through
/// `testing::SearchPath`, so it need not change the environment every other test reads.
pub(crate) fn search_path() -> Option<OsString> {
    #[cfg(test)]
    if let Some(path) = crate::testing::search_path() {
        return Some(path);
    }
    std::env::var_os("PATH")
}

/// How a message names a list of [`LIST_SEPARATOR`]-separated entries.
pub(crate) const LIST_KIND: &str = if cfg!(windows) {
    "semicolon-separated"
} else {
    "colon-separated"
};

/// The user's home directory, the `~` of every path setting.
pub(crate) fn home() -> Option<PathBuf> {
    home_in(&var, cfg!(windows))
}

/// `$XDG_CACHE_HOME/volant` or `~/.cache/volant`, `%LOCALAPPDATA%\volant\cache` on Windows:
/// the agents and the unions. Only an absolute directory counts: a relative one would put the
/// cache wherever the run started.
pub(crate) fn cache_root() -> Option<PathBuf> {
    cache_root_in(&var, cfg!(windows))
}

/// `$XDG_DATA_HOME/volant` or `~/.local/share/volant`, `~/Library/Application Support/volant`
/// on macOS and `%LOCALAPPDATA%\volant` on Windows: the managed runtime.
pub(crate) fn data_root() -> Option<PathBuf> {
    let data = if cfg!(windows) {
        absolute(&var, "LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        home().map(|home| home.join("Library").join("Application Support"))
    } else {
        absolute(&var, "XDG_DATA_HOME").or_else(|| home().map(|home| home.join(".local/share")))
    };
    data.map(|data| data.join("volant"))
}

/// `$XDG_RUNTIME_DIR`, a private directory that lives as long as the login, when one is set.
#[cfg(unix)]
pub(crate) fn runtime_dir() -> Option<PathBuf> {
    var("XDG_RUNTIME_DIR").map(PathBuf::from)
}

/// `/etc/ansible`, `%PROGRAMDATA%\ansible` on Windows: `ansible.cfg`, the default inventory
/// `hosts`, and the system roles.
pub(crate) fn system_config() -> PathBuf {
    // A unit test never reads the machine it runs on: its `/etc/ansible` holds nothing.
    if cfg!(test) {
        return std::env::temp_dir().join("volant-test-no-etc-ansible");
    }
    system_config_in(&var, cfg!(windows))
}

/// `/usr/share/ansible`, which has no Windows counterpart.
pub(crate) fn system_share() -> Option<PathBuf> {
    (!cfg!(windows)).then(|| PathBuf::from("/usr/share/ansible"))
}

/// The OpenSSH client Windows installs as an optional feature,
/// `%SystemRoot%\System32\OpenSSH\ssh.exe`, whether or not it is there.
#[cfg(windows)]
pub(crate) fn system_ssh() -> Option<PathBuf> {
    absolute(&var, "SystemRoot").map(|root| root.join("System32").join("OpenSSH").join("ssh.exe"))
}

/// `ANSIBLE_HOME`, else `~/.ansible`.
pub(crate) fn ansible_home() -> Option<PathBuf> {
    var("ANSIBLE_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join(".ansible")))
}

/// The directories ansible-core reads `kind` plugins from when nothing is set:
/// `~/.ansible/plugins/<kind>`, then `/usr/share/ansible/plugins/<kind>` where there is one.
pub(crate) fn default_plugin_dirs(kind: &str) -> Vec<PathBuf> {
    home()
        .map(|home| home.join(".ansible"))
        .into_iter()
        .chain(system_share())
        .map(|base| base.join("plugins").join(kind))
        .collect()
}

/// Whether a controller path names its place without a base directory: absolute, or on Windows
/// rooted on the current drive (`\etc\a.txt`, `/etc/a.txt`), which no search directory may
/// prefix either.
pub(crate) fn is_absolute(path: &Path) -> bool {
    path.is_absolute() || path.has_root()
}

/// `path` with a leading `~` (alone, or followed by a separator) replaced by the home directory.
/// `None` when it starts with no `~`, or when there is no home.
pub(crate) fn expand_tilde(path: &str) -> Option<PathBuf> {
    let rest = path.strip_prefix('~')?;
    let rest = if rest.is_empty() {
        rest
    } else {
        rest.strip_prefix('/')
            .or_else(|| rest.strip_prefix(std::path::MAIN_SEPARATOR))?
    };
    let home = home()?;
    Some(if rest.is_empty() {
        home
    } else {
        home.join(rest)
    })
}

fn var(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|value| !value.is_empty())
}

fn absolute(get: &dyn Fn(&str) -> Option<OsString>, name: &str) -> Option<PathBuf> {
    get(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn home_in(get: &dyn Fn(&str) -> Option<OsString>, windows: bool) -> Option<PathBuf> {
    if !windows {
        return get("HOME").map(PathBuf::from);
    }
    get("USERPROFILE").map(PathBuf::from).or_else(|| {
        let mut home = get("HOMEDRIVE")?;
        home.push(get("HOMEPATH")?);
        Some(PathBuf::from(home))
    })
}

fn cache_root_in(get: &dyn Fn(&str) -> Option<OsString>, windows: bool) -> Option<PathBuf> {
    if windows {
        return absolute(get, "LOCALAPPDATA").map(|base| base.join("volant").join("cache"));
    }
    absolute(get, "XDG_CACHE_HOME")
        .or_else(|| {
            home_in(get, false)
                .filter(|home| home.is_absolute())
                .map(|home| home.join(".cache"))
        })
        .map(|base| base.join("volant"))
}

fn system_config_in(get: &dyn Fn(&str) -> Option<OsString>, windows: bool) -> PathBuf {
    if windows {
        let base =
            get("PROGRAMDATA").map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from);
        return base.join("ansible");
    }
    Path::new("/etc/ansible").to_path_buf()
}

/// `path` resolved as [`std::fs::canonicalize`] resolves it, without the `\\?\` Windows puts
/// before a drive path. Behind that prefix `/` is not a separator, so `\\?\C:\play/vars.yml`,
/// a directory joined with a playbook's own `/`, names no file.
pub(crate) fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    let real = std::fs::canonicalize(path)?;
    Ok(match real.to_str().and_then(drive_path) {
        Some(plain) => PathBuf::from(plain),
        None => real,
    })
}

/// The drive path behind a `\\?\` prefix, when it fits the 260 characters a plain path may have.
fn drive_path(path: &str) -> Option<&str> {
    let rest = path.strip_prefix(r"\\?\")?;
    let bytes = rest.as_bytes();
    (bytes.len() < 260 && bytes.get(1) == Some(&b':') && bytes[0].is_ascii_alphabetic())
        .then_some(rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An absolute directory on the platform the tests run on.
    fn abs(name: &str) -> PathBuf {
        std::env::temp_dir().join(name)
    }

    fn env(pairs: Vec<(&'static str, PathBuf)>) -> impl Fn(&str) -> Option<OsString> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.clone().into_os_string())
        }
    }

    #[test]
    fn the_home_is_home_on_unix_and_the_profile_on_windows() {
        let both = env(vec![("HOME", abs("h")), ("USERPROFILE", abs("p"))]);
        assert_eq!(home_in(&both, false), Some(abs("h")));
        assert_eq!(home_in(&both, true), Some(abs("p")));
        let split = env(vec![
            ("HOMEDRIVE", abs("d")),
            ("HOMEPATH", PathBuf::from("u")),
        ]);
        let mut joined = abs("d").into_os_string();
        joined.push("u");
        assert_eq!(home_in(&split, true), Some(PathBuf::from(joined)));
        assert_eq!(home_in(&env(vec![("HOME", abs("h"))]), true), None);
    }

    #[test]
    fn the_cache_is_xdg_on_unix_and_local_app_data_on_windows() {
        let all = env(vec![
            ("HOME", abs("h")),
            ("XDG_CACHE_HOME", abs("x")),
            ("LOCALAPPDATA", abs("l")),
        ]);
        assert_eq!(cache_root_in(&all, false), Some(abs("x").join("volant")));
        assert_eq!(
            cache_root_in(&all, true),
            Some(abs("l").join("volant").join("cache"))
        );
        let home_only = env(vec![
            ("HOME", abs("h")),
            ("XDG_CACHE_HOME", "relative".into()),
        ]);
        assert_eq!(
            cache_root_in(&home_only, false),
            Some(abs("h").join(".cache").join("volant"))
        );
        assert_eq!(
            cache_root_in(&env(vec![("HOME", "relative".into())]), false),
            None
        );
        assert_eq!(cache_root_in(&env(vec![("HOME", abs("h"))]), true), None);
    }

    #[test]
    fn the_system_configuration_is_etc_ansible_or_program_data() {
        assert_eq!(
            system_config_in(&env(vec![]), false),
            Path::new("/etc/ansible")
        );
        assert_eq!(
            system_config_in(&env(vec![("PROGRAMDATA", abs("pd"))]), true),
            abs("pd").join("ansible")
        );
    }

    #[test]
    fn a_verbatim_drive_path_loses_its_prefix_and_others_keep_it() {
        assert_eq!(drive_path(r"\\?\C:\play"), Some(r"C:\play"));
        assert_eq!(drive_path(r"\\?\UNC\server\share"), None);
        assert_eq!(drive_path(r"C:\play"), None);
        assert_eq!(drive_path(&format!(r"\\?\C:\{}", "x".repeat(300))), None);
    }
}
