// SPDX-License-Identifier: GPL-3.0-or-later
//! What of a module's result ansible-core 2.22 exports: its own fields only when they are set,
//! `ansible_parsed`, and no `invocation`.

use crate::playbook::PlayTask;
use crate::value::{Map, TaskResult, Value};

/// The key a module's result keeps what ansible-core 2.22 registers as `ansible_parsed` under:
/// a `_volant_` key, so no callback shows it, renamed when the result is registered.
pub(crate) const PARSED_KEY: &str = "_volant_parsed";

/// The keys `UnifiedTaskResult` exports from fields of its own, in the order it declares them.
const FIELDS: &[&str] = &[
    "changed",
    "failed",
    "unreachable",
    "skipped",
    "warnings",
    "deprecations",
    "ansible_facts",
    "async_result",
    "ansible_parsed",
    "exception",
    "finished",
    "msg",
    "rc",
    "module_stderr",
    "module_stdout",
    "attempts",
    "retries",
    "diff",
    "ansible_stats",
    "ansible_job_id",
    "skip_reason",
    "skipped_reason",
    "false_condition",
    "changed_when_result",
    "failed_when_result",
    "break_when_result",
    "changed_when_suppressed_exception",
    "failed_when_suppressed_exception",
    "break_when_suppressed_exception",
    "ansible_loop_var",
    "ansible_index_var",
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
        .retain(|key, value| !value.is_null() || !FIELDS.contains(&key.as_str()));
}

/// The warnings an item of a loop is registered with, once [`super::take_warnings`] took them off
/// to be shown.
pub(crate) const WARNINGS_KEY: &str = "_volant_warnings";

/// Puts the keys of a registered `result` in the order ansible-core 2.22 exports them
/// (`as_result_dict`): its own fields, the variables of the loop `task` runs when `result` is one
/// of its items, then what the module returned, in the module's order.
pub(in crate::executor) fn export_order(result: &mut Map<String, Value>, item: Option<&PlayTask>) {
    let rank = |key: &String| {
        if let Some(task) = item {
            let vars = [Some(&task.loop_var), task.index_var.as_ref()];
            if let Some(at) = vars.iter().position(|var| *var == Some(key)) {
                return FIELDS.len() + at;
            }
            if key == "ansible_loop" {
                return FIELDS.len() + vars.len();
            }
        }
        let own = FIELDS.iter().position(|field| field == key);
        own.unwrap_or(usize::MAX)
    };
    result.sort_by_cached_key(|key, _| rank(key));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::json;

    /// The order of `r.results[0].keys()` under ansible-core 2.22.1, for a module that returned
    /// `zebra, changed, msg, apple, rc`.
    #[test]
    fn the_keys_of_a_result_come_in_the_reference_s_order() {
        let mut result: Map<String, Value> = [
            "zebra",
            "changed",
            "msg",
            "apple",
            "rc",
            "failed",
            "ix",
            "item",
            "ansible_loop_var",
        ]
        .into_iter()
        .map(|key| (key.to_string(), json!(1)))
        .collect();
        let task = PlayTask {
            loop_var: "item".into(),
            index_var: Some("ix".into()),
            ..PlayTask::default()
        };
        export_order(&mut result, Some(&task));
        let keys: Vec<&str> = result.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "changed",
                "failed",
                "msg",
                "rc",
                "ansible_loop_var",
                "item",
                "ix",
                "zebra",
                "apple"
            ]
        );
    }
}
