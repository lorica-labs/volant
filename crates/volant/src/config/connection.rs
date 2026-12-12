// SPDX-License-Identifier: GPL-3.0-or-later
//! The connection and escalation keys the environment sets over the file.

use super::Config;

/// A variable's value, trimmed, or `None` when it is unset or blank: an unset variable an
/// exporting shell passed on as an empty one leaves the file's value alone.
fn word(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub(super) fn env(config: &mut Config) {
    if let Some(name) = word("ANSIBLE_TRANSPORT") {
        config.transport = Some(name);
    }
    if let Some(user) = word("ANSIBLE_BECOME_USER") {
        config.become_user = user;
    }
    // Kept exactly as written, so the escalation check refuses an unsupported method by name
    // rather than falling back to `sudo` for an operator who asked for something else.
    if let Some(method) = word("ANSIBLE_BECOME_METHOD") {
        config.become_method = method;
    }
    if let Some(exe) = word("ANSIBLE_BECOME_EXE") {
        config.become_exe = Some(exe);
    }
    if let Some(flags) = word("ANSIBLE_BECOME_FLAGS") {
        config.become_flags = Some(flags);
    }
    // A word the reference does not know reads as false, as an empty one does.
    if let Ok(flag) = std::env::var("ANSIBLE_BECOME_ALLOW_SAME_USER") {
        config.become_allow_same_user = super::settings::callback_flag(&flag);
    }
}
