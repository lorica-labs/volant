// SPDX-License-Identifier: GPL-3.0-or-later
//! The failures an action raised rather than returned, which its task's conditions never judge.

use crate::playbook::PlayTask;
use crate::value::{TaskResult, Value};
use volant_protocol::surrogates::NOT_UTF8;

use super::judge::{UNEXPECTED_ACTION_FAIL, settle_failure};
use super::output::CAUSE_KEY;
use super::retry::raised;

/// Whether the action raised this failure rather than returned it. Measured on ansible-core
/// 2.22.1 with a `copy` source that is not there: the error leaves `_execute` before its
/// conditions and its `until`, so `failed_when: false` cannot make a pass of it.
pub(super) fn was_raised(result: &TaskResult) -> bool {
    [super::RAISED_FAIL, super::RAISED_KEY]
        .iter()
        .any(|key| result.0.contains_key(*key))
        || result.0.get(CAUSE_KEY).and_then(|c| c.get("raised")) == Some(&Value::Bool(true))
        || (result.0.get("msg").and_then(Value::as_str))
            .is_some_and(|msg| msg.starts_with(UNEXPECTED_ACTION_FAIL))
}

/// A [raised](was_raised) failure as the task ends with it.
pub(super) fn settled_raise(mut result: TaskResult, task: &PlayTask) -> TaskResult {
    result.settle_failed();
    settle_failure(&mut result, task);
    result
}

/// What stands for a result whose text was not UTF-8, which the agent sent with `?` in its place.
/// Measured on ansible-core 2.22.1: `MODULE_STRICT_UTF8_RESPONSE` raises before anything reads the
/// result. `None` when the result stands, as `raw`'s always does.
pub(super) fn refused_text(result: &mut TaskResult) -> Option<TaskResult> {
    let refusal = result.0.shift_remove(NOT_UTF8)?;
    let refusal = refusal.as_str().unwrap_or_default();
    if refusal.is_empty() || !crate::config::strict_utf8() {
        crate::template::warn_replaced();
        return None;
    }
    let cause = format!(
        "{refusal} This check can be disabled with the `MODULE_STRICT_UTF8_RESPONSE` setting."
    );
    Some(raised(
        &format!("Task failed: {refusal}"),
        vec![crate::render::cause(&cause, None, None)],
    ))
}
