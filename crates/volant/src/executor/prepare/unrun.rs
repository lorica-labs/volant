// SPDX-License-Identifier: GPL-3.0-or-later
//! The result of a task that failed before it ran.

use crate::playbook::PlayTask;
use crate::template::TemplateError;
use crate::value::{TaskResult, Value};

use super::item::{FINALIZING, NOTIFY_FAILED, failed_result};
use super::undefined::{conditional_causes, mark_keyword};

/// [`failed_result`] with the chain of its error block: `err` failed a task before it ran, and
/// `keyword` says whether it was one of its keywords.
///
/// The reference's own prefix is on the `msg`. Measured: a failing `when` reports `Task failed:
/// Error while evaluating conditional: ...`, so a playbook testing `'Task failed' in result.msg`
/// must still see it. `failed_when` does not get it: there the reference leaves `msg` empty and
/// fills `failed_when_result`.
pub(in crate::executor) fn unrun_result(
    task: &PlayTask,
    err: &TemplateError,
    keyword: bool,
) -> TaskResult {
    let mut result = failed_result(task, err);
    // A keyword that did not render fails the task as an unchanged one, `run_once` apart.
    // Arguments that did not render fail the task as an unchanged one as well.
    if (keyword && !err.0.contains("'run_once'")) || err.0.starts_with(FINALIZING) {
        result.0.insert("changed".into(), Value::Bool(false));
    }
    if let Some(causes) = crate::executor::debugger::causes(task, &err.0)
        .or_else(|| crate::executor::driver::throttle_causes(task, &err.0))
        .or_else(|| conditional_causes(task, &err.0))
        .or_else(|| super::undefined_causes(task, &err.0))
    {
        result.0.insert(crate::render::CHAIN_KEY.into(), causes);
    } else if let Some(detail) = err.0.strip_prefix("Task failed: ")
        && detail.starts_with(NOTIFY_FAILED.trim_start_matches("Task failed: "))
    {
        // Measured: one cause, the keyword's sentence at where its value was written.
        let at = task.value_origins.get("notify");
        result.0.insert(
            crate::render::CHAIN_KEY.into(),
            crate::value::json!([crate::render::cause(detail, at, None)]),
        );
    }
    mark_keyword(task, err, &mut result);
    let traceback = Value::from("(traceback unavailable)");
    result.0.insert("exception".into(), traceback);
    result
}
