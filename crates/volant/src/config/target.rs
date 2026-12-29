// SPDX-License-Identifier: GPL-3.0-or-later
//! What ansible-core's `_update_module_args` hands a module about the host it runs on: whether it
//! logs to the system log, under which facility, which file systems it treats as unable to keep an
//! SELinux context, where it keeps its temporary files, and whether it returns its arguments.

use std::sync::LazyLock;

use crate::value::{Map, Value};
use volant_protocol::modules::{
    INJECT_INVOCATION_ARG, NO_LOG_ARG, REMOTE_TMP_ARG, SELINUX_SPECIAL_FS_ARG, SYSLOG_FACILITY_ARG,
    TRACEBACKS_ARG,
};

use super::callback_flag;
use super::locate::file_value;
use crate::vars::{HostSettings, host_setting};

/// The environment variable, else the key of the configuration file.
fn setting(env: &str, section: &str, key: &str) -> Option<String> {
    std::env::var(env).ok().or_else(|| file_value(section, key))
}

static NO_TARGET_SYSLOG: LazyLock<bool> = LazyLock::new(|| {
    setting("ANSIBLE_NO_TARGET_SYSLOG", "defaults", "no_target_syslog")
        .is_some_and(|value| callback_flag(&value))
});

static INJECT_INVOCATION: LazyLock<bool> = LazyLock::new(|| {
    setting("ANSIBLE_INJECT_INVOCATION", "defaults", "inject_invocation")
        .is_some_and(|value| callback_flag(&value))
});

/// The configured `remote_tmp`, a blank one read as unset.
static REMOTE_TMP: LazyLock<String> = LazyLock::new(|| {
    let set = |value: String| Some(value.trim().to_string()).filter(|tmp| !tmp.is_empty());
    std::env::var("ANSIBLE_REMOTE_TMP")
        .ok()
        .and_then(set)
        .or_else(|| file_value("defaults", "remote_tmp").and_then(set))
        .unwrap_or_else(|| super::DEFAULT_REMOTE_TMP.to_string())
});

/// The host's variable `name` as a boolean, else `configured`.
fn flag<V: HostSettings + ?Sized>(vars: &V, name: &str, configured: bool) -> bool {
    match host_setting(vars, name) {
        Some(Value::Bool(on)) => *on,
        Some(Value::String(text)) => callback_flag(text),
        Some(other) => callback_flag(&other.to_string()),
        None => configured,
    }
}

/// Whether the modules of the host return their arguments under `invocation`.
pub(crate) fn injects_invocation<V: HostSettings + ?Sized>(vars: &V) -> bool {
    flag(vars, "ansible_inject_invocation", *INJECT_INVOCATION)
}

static SYSLOG_FACILITY: LazyLock<Option<String>> =
    LazyLock::new(|| setting("ANSIBLE_SYSLOG_FACILITY", "defaults", "syslog_facility"));

static SELINUX_SPECIAL_FS: LazyLock<Option<Vec<String>>> = LazyLock::new(|| {
    let list = setting(
        "ANSIBLE_SELINUX_SPECIAL_FS",
        "selinux",
        "special_context_filesystems",
    )?;
    Some(list.split(',').map(|fs| fs.trim().to_string()).collect())
});

/// Puts those settings among a module's arguments, each only where it differs from what
/// `AnsibleModule` does without it, which `remote_tmp` always does. `no_log` is the task's own.
pub(crate) fn target_args<V: HostSettings + ?Sized>(
    vars: &V,
    no_log: bool,
    args: &mut Map<String, Value>,
) {
    for key in [
        NO_LOG_ARG,
        INJECT_INVOCATION_ARG,
        REMOTE_TMP_ARG,
        SYSLOG_FACILITY_ARG,
        SELINUX_SPECIAL_FS_ARG,
        TRACEBACKS_ARG,
    ] {
        args.swap_remove(key);
    }
    let remote_tmp = host_setting(vars, "ansible_remote_tmp")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|tmp| !tmp.is_empty())
        .unwrap_or(&REMOTE_TMP);
    args.insert(REMOTE_TMP_ARG.into(), remote_tmp.into());
    let tracebacks = super::tracebacks();
    if !tracebacks.is_empty() {
        args.insert(TRACEBACKS_ARG.into(), tracebacks.into());
    }
    if injects_invocation(vars) {
        args.insert(INJECT_INVOCATION_ARG.into(), Value::Bool(true));
    }
    let no_syslog = flag(vars, "ansible_no_target_syslog", *NO_TARGET_SYSLOG);
    if no_log || no_syslog {
        args.insert(NO_LOG_ARG.into(), Value::Bool(true));
    }
    let facility = host_setting(vars, "ansible_syslog_facility")
        .cloned()
        .or_else(|| SYSLOG_FACILITY.clone().map(Value::from));
    if let Some(facility) = facility.filter(|f| f.as_str() != Some("LOG_USER")) {
        args.insert(SYSLOG_FACILITY_ARG.into(), facility);
    }
    if let Some(list) = &*SELINUX_SPECIAL_FS {
        args.insert(SELINUX_SPECIAL_FS_ARG.into(), list.clone().into());
    }
}
