// SPDX-License-Identifier: GPL-3.0-or-later
//! The failures an action raised rather than returned, which its task's conditions never judge.

use crate::playbook::PlayTask;
use crate::value::{TaskResult, Value};

use super::judge::{UNEXPECTED_ACTION_FAIL, settle_failure};
use super::output::CAUSE_KEY;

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
