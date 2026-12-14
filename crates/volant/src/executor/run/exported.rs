// SPDX-License-Identifier: GPL-3.0-or-later
//! What of a module's result ansible-core 2.22 exports: its own fields only when they are set,
//! `ansible_parsed`, and no `invocation`.

use crate::value::{TaskResult, Value};

/// The key a module's result keeps what ansible-core 2.22 registers as `ansible_parsed` under:
/// a `_volant_` key, so no callback shows it, renamed when the result is registered.
pub(crate) const PARSED_KEY: &str = "_volant_parsed";

/// The keys of a result that are fields of ansible-core 2.22's `UnifiedTaskResult`.
const RESULT_FIELDS: [&str; 21] = [
    "changed",
    "failed",
    "unreachable",
    "skipped",
    "ansible_facts",
    "exception",
    "finished",
    "msg",
    "rc",
    "diff",
    "ansible_stats",
    "ansible_job_id",
    "skip_reason",
    "skipped_reason",
    "false_condition",
    "changed_when_result",
    "failed_when_result",
    "break_when_result",
    "attempts",
    "retries",
    "warnings",
];

/// Marks a result a module sent as one the controller parsed, and takes its `invocation` off:
/// ansible-core 2.22 injects one only under `INJECT_INVOCATION`, off by default. A module that
/// wrote something other than its result is reported with its output (`module_stdout`) and is
/// not parsed, and `raw` runs no module at all.
pub(super) fn mark_parsed(result: &mut TaskResult, module: &str) {
    result.0.swap_remove("invocation");
    if volant_protocol::modules::short_name(module) == "raw" {
        return;
    }
    let parsed = !result.0.contains_key("module_stdout");
    result.0.insert(PARSED_KEY.into(), Value::Bool(parsed));
}

/// The result's fields of ansible-core's own (`UnifiedTaskResult`) taken off when they hold no
/// value: ansible-core 2.22 exports them only when set, so a module's `"rc": null` and a `debug`'s
/// `"msg": null` are gone from what is shown and registered.
pub(super) fn drop_unset(result: &mut TaskResult) {
    result
        .0
        .retain(|key, value| !value.is_null() || !RESULT_FIELDS.contains(&key.as_str()));
}
