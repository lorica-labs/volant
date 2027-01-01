// SPDX-License-Identifier: GPL-3.0-or-later
//! What `include_tasks` and `include_role` take beside their arguments.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::bail;
use saphyr::{Mapping, Scalar, Yaml};
use volant_protocol::modules::{include_module, short_name};

use crate::keywords::handler_keyword;
use crate::yaml::field;

use super::model::Apply;
use super::origin::{located, located_at_key};
use super::task::block_keywords;

/// The task keywords an include takes, `VALID_INCLUDE_KEYWORDS` in ansible-core 2.22.1.
const TAKEN: &[&str] = &[
    "action",
    "args",
    "collections",
    "debugger",
    "ignore_errors",
    "loop",
    "loop_control",
    "name",
    "no_log",
    "register",
    "run_once",
    "tags",
    "timeout",
    "vars",
    "when",
];

/// `[defaults] invalid_task_attribute_failed`, on unless the file turns it off.
static REFUSED: AtomicBool = AtomicBool::new(true);

/// Sets what `[defaults] invalid_task_attribute_failed` says.
pub(crate) fn set_invalid_attribute_failed(refused: bool) {
    REFUSED.store(refused, Ordering::Relaxed);
}

/// `INVALID_TASK_ATTRIBUTE_FAILED`: `ANSIBLE_INVALID_TASK_ATTRIBUTE_FAILED` wins over the file.
pub(crate) fn invalid_attribute_failed() -> bool {
    std::env::var("ANSIBLE_INVALID_TASK_ATTRIBUTE_FAILED")
        .ok()
        .and_then(|flag| crate::config::switch(&flag))
        .unwrap_or_else(|| REFUSED.load(Ordering::Relaxed))
}

/// Refuses the first keyword of the task `map` that its action does not take: any but [`TAKEN`]
/// on an include, and `listen` on a task that is no handler.
///
/// Measured on ansible-core 2.22.1: exit 4 at the task, whatever the value is, and a null counts.
/// With `invalid_task_attribute_failed` off the run warns and goes on without the keyword.
pub(super) fn refuse_keywords(
    map: &Mapping<'_>,
    module: &str,
    handler: bool,
) -> anyhow::Result<()> {
    let class = match include_module(module) {
        // A handler that includes a role has a refusal of its own.
        Some(true) if handler => "HandlerTaskInclude",
        Some(false) | None if handler => return Ok(()),
        Some(false) => "IncludeRole",
        Some(true) => "TaskInclude",
        None => "Task",
    };
    for (key, value) in map {
        let Some(key) = key.as_str() else { continue };
        let listens = handler_keyword(key).is_some();
        let taken = match class {
            "Task" => !listens,
            _ => TAKEN.contains(&key) || key.starts_with("with_") || key == module,
        };
        if taken || (listens && handler) {
            continue;
        }
        // The reference reads `local_action` as the action and a `delegate_to`.
        let key = if key == "local_action" {
            "delegate_to"
        } else {
            key
        };
        if !invalid_attribute_failed() {
            crate::render::warn_once(&format!("[WARNING]: Ignoring invalid attribute: {key}\n"));
            continue;
        }
        if class == "Task" {
            return Err(located_at_key(
                format!(
                    "'{key}' is not a valid attribute for a Task\nThis error can be suppressed as a warning using the \"invalid_task_attribute_failed\" configuration"
                ),
                value,
            ));
        }
        let message = format!("'{key}' is not a valid attribute for a {class}");
        return Err(located(message, map));
    }
    Ok(())
}

/// The `apply:` of an `include_tasks` or `include_role` statement.
///
/// Measured on ansible-core 2.19.12: the reference loads it as a block, so it takes every block
/// keyword and nothing else, and an empty mapping is the same as none. A value that is not a
/// mapping stops the load at exit 4. A key that is not a block keyword stops the run at exit 4
/// when the statement runs, which is why it is kept as a sentence in [`Apply::Refused`].
pub(super) fn apply_of(module: &str, value: &Yaml, yaml: &Yaml) -> anyhow::Result<Option<Apply>> {
    if !matches!(short_name(module), "include_tasks" | "include_role") {
        return Ok(None);
    }
    let node =
        field(value, "apply").or_else(|| field(yaml, "args").and_then(|a| field(a, "apply")));
    let Some(node) = node else {
        return Ok(None);
    };
    let Yaml::Mapping(map) = node else {
        let kind = match node {
            Yaml::Sequence(_) => "a list",
            Yaml::Value(Scalar::String(_)) => "a string",
            Yaml::Value(Scalar::Null) => "null",
            Yaml::Value(Scalar::Boolean(_)) => "a boolean",
            _ => "a number",
        };
        bail!("Expected a dict for apply but got {kind} instead");
    };
    if map.is_empty() {
        return Ok(None);
    }
    Ok(Some(match block_keywords(node, "apply") {
        Ok(keywords) => Apply::Keywords(Arc::new(keywords)),
        Err(err) => Apply::Refused(format!("{err:#}").into()),
    }))
}
