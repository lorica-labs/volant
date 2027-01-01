// SPDX-License-Identifier: GPL-3.0-or-later
//! The failure of a `changed_when`, `failed_when` or `break_when`: one that could not be
//! evaluated, and one that failed the result.

use crate::value::{TaskResult, Value, json};
use volant_protocol::modules::short_name;

use crate::playbook::PlayTask;
use crate::template::{Templar, TemplateError};
use crate::vars::HostVars;

use super::output::python_falsy;

/// The key a result whose `changed_when`, `failed_when` or `break_when` failed it carries the
/// error's brief message and links under, for [`super::judge::settle_failure`]: a `_volant_` key, taken off
/// before anything shows or registers the result.
pub(super) const CONDITION_KEY: &str = "_volant_condition";

/// A result whose `changed_when`, `failed_when` or `break_when` could not be evaluated, as
/// ansible-core's `_execute` leaves it: every key the module returned kept, `failed` set, the
/// error under `changed_when_result`, `failed_when_result` or `break_when_result`, the conditions
/// after it not evaluated, and the module's `exception` set aside. Measured on ansible-core
/// 2.22.1: the error is raised as `A 'failed_when' expression failed.` at the condition, with the
/// condition's own error behind it. `command: "true"` under `failed_when: nosuch == 1` registers
/// `failed_when_result: "Error while evaluating conditional: 'nosuch' is undefined"` beside its
/// `rc`; a syntax error reads `Syntax error in template: unexpected '*'`. The prefixes are the
/// reference's; what follows them is this engine's wording of the same fault.
pub(super) fn unevaluable(
    mut result: TaskResult,
    task: &PlayTask,
    condition: &str,
    err: &TemplateError,
) -> TaskResult {
    let text = match err.0.strip_prefix("syntax error: ") {
        Some(rest) => format!("Syntax error in template: {rest}"),
        None => super::retry::conditional_sentence(err),
    };
    let (list, key) = match condition {
        "changed" => (&task.changed_when, "changed_when"),
        "failed" => (&task.failed_when, "failed_when"),
        _ => (&task.break_when, "loop_control.break_when"),
    };
    let broken = crate::executor::prepare::undefined::broken_at(list, &err.0);
    let origin = broken.as_ref().or(task.value_origins.get(key));
    let cause = crate::render::cause(&text, origin, super::retry::condition_help(err));
    let link = format!("A '{condition}_when' expression failed.");
    let (brief, links) = super::retry::expression_failed(&link, cause);
    if let Some(exception) = result.0.swap_remove("exception") {
        result
            .0
            .insert(format!("{condition}_when_suppressed_exception"), exception);
    }
    result.0.insert("failed".into(), json!(true));
    result
        .0
        .insert(format!("{condition}_when_result"), json!(text));
    result.0.insert(
        CONDITION_KEY.into(),
        json!({"brief": brief, "links": links}),
    );
    result
}

/// [`super::judge::settle_failure`] of a result a `changed_when`, `failed_when` or `break_when` failed: the
/// condition's error is the action's, or the module's when the module raised one, whatever the
/// result says, and fills in a `msg` the result holds nothing in (`create_from_exception`).
/// Measured on ansible-core 2.22.1: `debug: var=item` under `failed_when: true` registers
/// `msg: "Task failed: Action failed: A 'failed_when' expression evaluated to 'True'."`, a
/// `debug: msg=a` keeps its `a`, and a `command: "true"` its empty `msg` no more.
pub(super) fn condition_failure(result: &mut TaskResult, task: &PlayTask, condition: &Value) {
    let module = ["failed", "changed", "break"]
        .iter()
        .filter_map(|c| result.0.get(&format!("{c}_when_suppressed_exception")))
        .chain(result.0.get("exception"))
        .any(|e| !python_falsy(e))
        && volant_protocol::modules::local(&task.module).is_none()
        && short_name(&task.module) != "raw";
    let by_failed = if module {
        "Module failed."
    } else {
        "Action failed."
    };
    let brief = condition
        .get("brief")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let message = crate::render::task_failed(&crate::render::concat_message(by_failed, brief));
    if result.0.get("msg").is_none_or(python_falsy) {
        result.0.insert("msg".into(), json!(message.clone()));
    }
    // The loop raises a `break_when` that cannot be evaluated, past the action: measured on
    // ansible-core 2.22.1, its block starts at the condition, with no `Task failed.` in front.
    let links = condition.get("links").and_then(Value::as_array);
    if brief.starts_with("A 'break_when' expression failed")
        && let Some([first, rest @ ..]) = links.map(Vec::as_slice)
    {
        result.0.insert(crate::render::AT_KEY.into(), first.clone());
        if !rest.is_empty() {
            let head = first.get("msg").and_then(Value::as_str).unwrap_or_default();
            let chain = std::iter::once(crate::render::lead(head)).chain(rest.iter().cloned());
            let chain: Vec<Value> = chain.collect();
            result
                .0
                .insert(crate::render::CHAIN_KEY.into(), chain.into());
        }
        result
            .0
            .insert(crate::render::ERROR_KEY.into(), json!(brief));
        result
            .0
            .insert("exception".into(), json!("(traceback unavailable)"));
        return;
    }
    if let Some(links) = links {
        let mut chain = vec![crate::render::lead(&crate::render::task_failed(by_failed))];
        chain.extend(links.iter().cloned());
        result
            .0
            .insert(crate::render::CHAIN_KEY.into(), Value::from(chain));
    }
    result
        .0
        .insert(crate::render::ERROR_KEY.into(), Value::from(message));
    result
        .0
        .insert("exception".into(), json!("(traceback unavailable)"));
}

/// Whether the condition `text`, written under `key`, holds, with the deprecations the reference
/// prints for it: what it read, and a condition that is one template, which is deprecated when
/// it renders to anything but an expression.
pub(in crate::executor) fn holds(
    task: &PlayTask,
    key: &str,
    text: &str,
    vars: &HostVars,
    templar: &Templar,
) -> Result<bool, TemplateError> {
    if text.starts_with(crate::playbook::NOT_A_CONDITION) {
        return Err(TemplateError(crate::playbook::MUST_BE_STRINGS.into()));
    }
    crate::profile::count(crate::profile::Counter::RenderWhen, 1);
    let at = task.value_origins.get(key);
    let (held, read) = crate::template::watch_reads(|| {
        let origin_of = |_: &str| condition_at(task, key, text);
        crate::template::placing(Some(text), &origin_of, || templar.condition(text, vars))
    });
    crate::playbook::deprecate_reads(read, text, at);
    if held.is_ok()
        && crate::playbook::possibly_all_template(text.trim())
        && templar
            .render(text.trim(), vars)
            .is_ok_and(|rendered| !rendered.is_string())
    {
        crate::playbook::deprecate_conditional_template(at);
    }
    held
}

/// Where the condition `text` of `key` was written: the task's own are the last of the list, after
/// those of its blocks.
fn condition_at(task: &PlayTask, key: &str, text: &str) -> Option<crate::playbook::Origin> {
    let list = match key {
        "when" => &task.when,
        "changed_when" => &task.changed_when,
        "failed_when" => &task.failed_when,
        "until" => &task.until,
        _ => return task.value_origins.get(key).cloned(),
    };
    let after = list.iter().rev().position(|c| c == text)?;
    let at = |i: usize| task.value_origins.get(&format!("{key}[{i}]"));
    let own = (0..).take_while(|i| at(*i).is_some()).count();
    let found = if own > 0 {
        own.checked_sub(after + 1).and_then(at)
    } else {
        task.value_origins.get(key).filter(|_| after == 0)
    };
    found
        .cloned()
        .or_else(|| crate::template::written_at(key, text))
}

/// Whether every condition of the list written under `key` holds; the first that does not ends
/// the reading.
pub(super) fn all_hold(
    task: &PlayTask,
    key: &str,
    conditions: &[String],
    vars: &HostVars,
    templar: &Templar,
) -> Result<bool, TemplateError> {
    for text in conditions {
        if !holds(task, key, text, vars, templar)? {
            return Ok(false);
        }
    }
    Ok(true)
}
