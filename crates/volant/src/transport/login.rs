// SPDX-License-Identifier: GPL-3.0-or-later
//! The user a connection logs in as.

use super::Transport;

impl Transport {
    /// The user this connection logs in as, the way ansible-core's `_get_remote_user` reads it:
    /// the configured one for a remote connection, none when nothing set one, and the
    /// controller's own for `local`. A connection only ansible-core drives answers for itself.
    pub fn login_user(&self) -> Option<String> {
        match self {
            Transport::Local => Some(login_name()),
            Transport::Ssh(target) => target.user.clone(),
            Transport::Exec(target) => target.user.clone(),
            Transport::Ssm(_) | Transport::Python(_) => None,
        }
    }
}

/// `getpass.getuser()`: `LOGNAME`, `USER`, `LNAME` or `USERNAME`, else the account's name.
pub fn login_name() -> String {
    for name in ["LOGNAME", "USER", "LNAME", "USERNAME"] {
        if let Ok(value) = std::env::var(name)
            && !value.is_empty()
        {
            return value;
        }
    }
    account_name().unwrap_or_default()
}

#[cfg(unix)]
fn account_name() -> Option<String> {
    // SAFETY: `getpwuid` returns a pointer into static storage or null; it is read at once.
    unsafe {
        let entry = libc::getpwuid(libc::getuid());
        if entry.is_null() || (*entry).pw_name.is_null() {
            return None;
        }
        Some(
            std::ffi::CStr::from_ptr((*entry).pw_name)
                .to_string_lossy()
                .into_owned(),
        )
    }
}

#[cfg(not(unix))]
fn account_name() -> Option<String> {
    None
}
