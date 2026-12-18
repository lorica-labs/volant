// SPDX-License-Identifier: GPL-3.0-or-later

use crate::value::{Map, Value, json};
use crate::value::{TaskResult, failed_when_decides};
use volant_protocol::MODULE_END;
use volant_protocol::modules::short_name;

use crate::executor::prepare::{Item, label_warned};
use crate::playbook::PlayTask;
use crate::template::{Templar, TemplateError};
use crate::vars::HostVars;

use super::argspec::refusal;
use super::conditions::{CONDITION_KEY, condition_failure, unevaluable};
use super::local::set_fact_data;
use super::output::{
    CAUSE_KEY, RAISED_SKIP, brief_message, chain_cause, grouped_segment, python_falsy,
    shown_traceback,
};
use super::projections::{lay_registered, reads_loop, results_before};
use super::raise::{settled_raise, was_raised};

/// One module result, ready to report: `changed_when` and `failed_when` decide its outcome
/// wherever the module ran, controller side as well as on the agent.
pub(in crate::executor) fn finish(
    task: &PlayTask,
    item: &Item,
    result: TaskResult,
    templar: &Templar,
) -> TaskResult {
    // A run that hit the `timeout` keyword is reported as it stands. In ansible-core 2.19.12 the
    // timeout is an exception raised out of the handler's run, past everything that would have
    // judged the result, so `failed_when: false` cannot make a pass of it. A refused raw
    // argument is raised before the handler runs, and stands the same way.
    let mut r = if timed_out(&result) || refusal(task).is_some() {
        result
    } else if was_raised(&result) {
        settled_raise(result, task)
    } else {
        let mut r = apply_conditions(task, item, result, templar);
        settle_failure(&mut r, task);
        r
    };
    if let Some(message) = &item.label_error {
        label_warned(task, message, &mut r);
    }
    super::exported::drop_unset(&mut r);
    r
}

/// Whether a task's results fail it, a loop's items included: what its facts, its notified
/// handlers and the inventory it changed wait on. [`TaskResult::is_failed`] reads the result, so
/// a task whose retries ran out under `failed_when: false` passes.
pub(in crate::executor) fn task_fails(results: &[(Option<Value>, TaskResult)]) -> bool {
    let decided = failed_when_decides(results.iter().map(|(_, r)| r));
    let broken = |r: &TaskResult| r.0.contains_key(crate::render::WHOLE_KEY);
    results
        .iter()
        .any(|(_, r)| r.is_failed_among(decided) || broken(r))
}

/// Whether a result is the one [`TaskResult::timed_out`] builds: a failure carrying the period
/// it ran out of.
pub(super) fn timed_out(result: &TaskResult) -> bool {
    result.failed()
        && result
            .0
            .get("timedout")
            .and_then(|t| t.get("period"))
            .is_some()
}

/// Applies `changed_when` and `failed_when` to one result, with `result` bound to it.
///
/// First, `failed` is settled: filled in when the result does not carry it, with the value
/// [`TaskResult::failed`] reads off `rc`, and made `true` on a result that fails by a truthy
/// non-boolean. ansible-core's `TaskExecutor._execute` fills it in on every result that ran,
/// before the conditions and before `register`, and registers `True` for a failure. A skipped
/// item never comes here, and the reference leaves `failed` off it too.
pub(super) fn apply_conditions(
    task: &PlayTask,
    item: &Item,
    mut result: TaskResult,
    templar: &Templar,
) -> TaskResult {
    // A skip an action plugin raised ends `_execute` before `failed` is filled in.
    if result.0.shift_remove(RAISED_SKIP).is_some() {
        return result;
    }
    // `_execute` fills in a missing `failed`, then a missing `changed`: a `true` marker, the
    // agent's or the helper's, stands before the `changed` they added, which follows `failed`.
    let added = result.0.get(MODULE_END) == Some(&Value::Bool(true));
    result.0.insert(MODULE_END.into(), Value::Bool(false));
    result.settle_failed();
    if added && let Some(changed) = result.0.shift_remove("changed") {
        result.0.insert("changed".into(), changed);
    }
    // `_execute` judges a result with the conditions only when it is not a skip, as check mode
    // makes of a command it will not run.
    if result.0.contains_key("skipped")
        || (task.changed_when.is_empty() && task.failed_when.is_empty())
    {
        return result;
    }
    let vars = condition_vars(
        task,
        item,
        &result,
        templar,
        &[&task.changed_when, &task.failed_when],
    );
    if !task.changed_when.is_empty() {
        match all_hold(&task.changed_when, &vars, templar) {
            Ok(changed) => {
                result.0.insert("changed".into(), json!(changed));
                result
                    .0
                    .insert("changed_when_result".into(), json!(changed));
            }
            // A condition that reads an unknown value keeps the recorded decision.
            Err(e) if crate::template::unknown::reason_in(&e.0).is_some() => {}
            Err(e) => return unevaluable(result, task, "changed", &e),
        };
    }
    if !task.failed_when.is_empty() {
        // ansible-core 2.22 sets the module's `exception` aside whatever the condition says, and
        // a condition that holds raises one of its own. An action that returned a failure has one
        // too.
        let returned = result.failed().then(|| json!("(traceback unavailable)"));
        if let Some(exception) = result.0.shift_remove("exception").or(returned) {
            result
                .0
                .insert("failed_when_suppressed_exception".into(), exception);
        }
        let failed = match all_hold(&task.failed_when, &vars, templar) {
            Ok(failed) => failed,
            Err(e) if crate::template::unknown::reason_in(&e.0).is_some() => result.failed(),
            Err(e) => return unevaluable(result, task, "failed", &e),
        };
        result.0.insert("failed_when_result".into(), json!(failed));
        // Over a non-zero rc too: the condition has spoken.
        result.0.insert("failed".into(), json!(failed));
        if failed {
            result.0.insert(
                CONDITION_KEY.into(),
                json!({"brief": "A 'failed_when' expression evaluated to 'True'."}),
            );
        }
    }
    result
}

/// Whether the loop ends after this item: every `break_when` condition holds against the item's
/// variables with the result under the registered name, the way the reference evaluates it
/// right after the item. A condition that cannot be evaluated fails the item instead, and the
/// loop ends there too.
pub(in crate::executor) fn break_after(
    task: &PlayTask,
    item: &Item,
    result: &mut TaskResult,
    before: &[(Option<Value>, TaskResult)],
    templar: &Templar,
) -> bool {
    if task.break_when.is_empty() {
        return false;
    }
    let mut vars = item.vars.clone();
    // The reference evaluates `break_when` against the loop's variables once the item's facts
    // are in them, `delegate_facts` or not.
    lay_returned_facts(&mut vars, task, item, result, templar, false);
    let before = reads_loop(task).then_some(before);
    lay_registered(&mut vars, task, item.element.as_ref(), result, before);
    for condition in &task.break_when {
        crate::profile::count(crate::profile::Counter::RenderWhen, 1);
        let held = templar.condition(condition, &vars);
        // As for `when`: a condition that is one template is deprecated when it renders to
        // anything but an expression.
        if held.is_ok()
            && crate::playbook::possibly_all_template(condition.trim())
            && templar
                .render(condition.trim(), &vars)
                .is_ok_and(|rendered| !rendered.is_string())
        {
            crate::playbook::deprecate_conditional_template(
                task.value_origins.get("loop_control.break_when"),
            );
        }
        match held {
            Ok(true) => {}
            Ok(false) => {
                result.0.insert("break_when_result".into(), json!(false));
                return false;
            }
            Err(err) => {
                *result = unevaluable(std::mem::take(result), task, "break", &err);
                settle_failure(result, task);
                return true;
            }
        }
    }
    // Measured on ansible-core 2.22.1: every item a `break_when` was evaluated after carries
    // its verdict.
    result.0.insert("break_when_result".into(), json!(true));
    true
}

/// Walks the items `from` up to `upto` and says which one `break_when` ends the loop at, if any,
/// and how many items it passed without one. A skipped item counts, as in the reference; an item
/// that never ran has no result and is passed. The reference pauses after every item that does
/// not end the loop and has another behind it, so the caller owes one pause per item passed,
/// less one when `upto` is the end of the loop.
pub(in crate::executor) fn broke_before(
    task: &PlayTask,
    items: &[Item],
    received: &mut [Option<TaskResult>],
    from: &mut usize,
    upto: usize,
    templar: &Templar,
) -> (Option<usize>, usize) {
    let mut passed = 0;
    while *from < upto {
        let ii = *from;
        *from += 1;
        let mut result = match (&items[ii].skipped, &received[ii]) {
            (Some(s), _) => s.clone(),
            (None, Some(r)) => r.clone(),
            (None, None) => {
                passed += 1;
                continue;
            }
        };
        let before = results_before(task, &items[..ii], received);
        if break_after(task, &items[ii], &mut result, &before, templar) {
            received[ii] = Some(result);
            return (Some(ii), passed);
        }
        passed += 1;
    }
    (None, passed)
}

/// The variables `changed_when`, `failed_when` and `until` read for one result: the item's, with
/// the facts the result returned laid over them, then the registered name and `result`.
///
/// ansible-core's `TaskExecutor._execute` updates its copy of the variables with
/// `result['ansible_facts']` before it judges, and registers the result again after that, so a
/// fact never hides the registered name. `set_fact` and `include_vars` write theirs as they are,
/// unless `delegate_facts` sends them to the delegate, which leaves them out of sight here; any
/// other module's go through [`HostVars::returned_facts`], `delegate_facts` or not. `debug` is
/// the one module whose facts are never read. Measured on ansible-core 2.19.12: `set_fact:
/// {seen: 1}` passes `failed_when: seen is not defined`, a module's fact wins over a `-e` of the
/// same name, and a delegated `set_fact` under `delegate_facts: true` does not see its own fact.
pub(super) fn condition_vars(
    task: &PlayTask,
    item: &Item,
    result: &TaskResult,
    templar: &Templar,
    conditions: &[&[String]],
) -> HostVars {
    let mut vars = item.vars.clone();
    let delegated =
        task.delegate_to.as_deref().is_some_and(|to| !to.is_empty()) && task.delegates_facts();
    lay_returned_facts(&mut vars, task, item, result, templar, delegated);
    // A result can hold megabytes of output: it is copied in only for a condition that may read
    // it, which `changed_when: false` never does.
    let names: Vec<&str> = ["result", "vars", "hostvars", crate::template::TASK_KEY]
        .into_iter()
        .chain(task.register.names())
        .collect();
    let renders = |name: &str| vars.get(name).is_some_and(crate::template::holds_template);
    let reads = conditions.iter().flat_map(|c| c.iter()).any(|c| {
        let text = if Templar::is_template(c) {
            std::borrow::Cow::Borrowed(c.as_str())
        } else {
            std::borrow::Cow::Owned(format!("{{{{ {c} }}}}"))
        };
        templar.may_read_via(&text, &names, renders)
    });
    if !reads {
        return vars;
    }
    // Without the marker, which only orders the result's keys.
    let mut read = result.clone();
    read.0.shift_remove(MODULE_END);
    lay_registered(&mut vars, task, item.element.as_ref(), &read, None);
    vars.insert_from_host("result".into(), Value::from(read.0));
    vars
}

/// Lays the `ansible_facts` a result returned over `vars`. `hidden` leaves out the facts of a
/// `set_fact` or `include_vars` that `delegate_facts` sends to the delegate.
fn lay_returned_facts(
    vars: &mut HostVars,
    task: &PlayTask,
    item: &Item,
    result: &TaskResult,
    templar: &Templar,
    hidden: bool,
) {
    let Some(facts) = result.0.get("ansible_facts").and_then(Value::as_object) else {
        return;
    };
    match short_name(&task.module) {
        "debug" => {}
        "set_fact" | "include_vars" if hidden => {}
        // The trust `record_local_facts` gives the same names once they are written.
        name @ ("set_fact" | "include_vars") => {
            let data = set_fact_data(task, item, templar);
            let tags = super::include_vars::result_tags(result);
            for (key, value) in facts {
                if name == "set_fact" && data.contains(key) {
                    vars.insert_from_host(key.clone(), value.clone());
                } else {
                    vars.insert_tagged(key.clone(), value.clone(), tags.get(key).cloned());
                }
            }
        }
        _ => vars.returned_facts(facts),
    }
}

/// What ansible-core's `maybe_raise_on_result` leaves on a failed final result, once the
/// conditions and `until` are done with it: `exception: "(traceback unavailable)"`, and a `msg`
/// when the result carries none. Measured on ansible-core 2.19.12: a `set_fact`, a `ping` and a
/// `ping` loop item under `failed_when: true`, and a `ping` whose `until: false` ran out, all
/// register `msg: "Task failed: Action failed: Unknown error."`; a `debug` keeps its own `msg`
/// and a `command` its empty one. `until` never sees that `msg`: `until: r.msg is defined` over
/// `failed_when: true` retries. A module result that already carried a truthy `exception` was
/// normalised as the module's error, and reads `Module failed` instead; a controller-side action
/// (`fail`, `assert`) is the action's own error whatever it carries, measured too.
pub(super) fn settle_failure(result: &mut TaskResult, task: &PlayTask) {
    let cause = result.0.shift_remove(CAUSE_KEY);
    let raised_fail = result.0.shift_remove(super::RAISED_FAIL).is_some();
    let condition = result.0.shift_remove(CONDITION_KEY);
    if result.failed()
        && let Some(condition) = condition
    {
        condition_failure(result, task, &condition);
    } else if result.failed() {
        // These are the reference's action plugins, whose failure is the action's own.
        let local = volant_protocol::modules::local(&task.module).is_some()
            || ["raw", "add_host", "group_by", "set_stats"].contains(&short_name(&task.module));
        // An error that gathers others is the action's own, measured with `gather_facts`.
        let grouped = cause
            .as_ref()
            .or_else(|| result.0.get("exception"))
            .and_then(grouped_segment);
        let missing = missing_interpreter(result);
        // An error an action put on its result over a link the helper owns.
        let action_cause = cause.as_ref().and_then(|c| c.get("action")) == Some(&Value::Bool(true));
        let by = match result.0.get("exception") {
            Some(e)
                if !local && !missing && !python_falsy(e) && grouped.is_none() && !action_cause =>
            {
                "Module"
            }
            _ => "Action",
        };
        // A module that raised sends no `msg`, only the summary of its exception, which the
        // reference words into the result's `msg` (`result_dict_from_exception`).
        let by_failed = format!("{by} failed.");
        let brief = cause.as_ref().and_then(brief_message);
        let raised = brief.as_ref().map(|brief| {
            crate::render::task_failed(&crate::render::concat_message(&by_failed, brief))
        });
        result.0.entry("msg".into()).or_insert_with(|| {
            json!(raised.unwrap_or_else(|| format!("Task failed: {by} failed: Unknown error.")))
        });
        // The block the reference prints over the failure's line: `Task failed: <by> failed: `
        // and the error's brief message, the module's summary when it sent one.
        let msg = match result.0.get("msg") {
            Some(Value::String(s)) => s.to_string(),
            Some(other) => crate::playbook::python_repr(other),
            None => String::new(),
        };
        let detail = brief.unwrap_or_else(|| msg.clone());
        chain_not_found(result, &msg);
        // `AnsibleError`: an empty message is the default one alone, `Action failed.`.
        // `Unexpected AnsibleActionFail error: ...` is the sentence the reference's own `copy`
        // fails with for a source that is not there, and its block carries it as it is. Any
        // other result starting with it only loses the `Action failed: ` in its error block, as
        // does an `AnsibleActionFail` the plugin raised: only a failure it returned is `Action`.
        let message = if msg.starts_with("Task failed: ") {
            msg
        } else if (raised_fail && grouped.is_none()) || msg.starts_with(UNEXPECTED_ACTION_FAIL) {
            crate::render::task_failed(&msg)
        } else if detail.is_empty() {
            crate::render::task_failed(&by_failed)
        } else {
            crate::render::task_failed(&crate::render::concat_message(&by_failed, &detail))
        };
        // The action raises it with a hint as the cause, measured on ansible-core 2.19.12.
        if missing && !result.0.contains_key(crate::render::CHAIN_KEY) {
            result.0.insert(
                crate::render::CHAIN_KEY.into(),
                json!([
                    crate::render::lead(&crate::render::task_failed(&by_failed)),
                    crate::render::cause(
                        &format!(
                            "{detail} Consider overriding the configured interpreter path for this host. See stdout/stderr for the returned output."
                        ),
                        None,
                        None
                    )
                ]),
            );
        }
        if let Some(mut segment) = grouped
            && !result.0.contains_key(crate::render::CHAIN_KEY)
        {
            if let Some(traceback) = shown_traceback(result) {
                segment = format!("{segment}\n\n{traceback}");
            }
            result.0.insert(
                crate::render::CHAIN_KEY.into(),
                json!([
                    crate::render::lead(&crate::render::task_failed(&by_failed)),
                    crate::render::cause(&segment, None, None)
                ]),
            );
        }
        chain_cause(result, cause.as_ref(), action_cause, &by_failed);
        // A failure raised before the action ran already carries its block's message.
        result
            .0
            .entry(crate::render::ERROR_KEY.into())
            .or_insert_with(|| Value::from(message));
        if shown_traceback(result).is_none() {
            result
                .0
                .insert("exception".into(), json!("(traceback unavailable)"));
        }
    }
}

/// What the reference's `copy` puts before an error it did not expect.
pub(super) const UNEXPECTED_ACTION_FAIL: &str = "Unexpected AnsibleActionFail error: ";

/// `copy`'s `AnsibleFileNotFound` behind its `Unexpected AnsibleActionFail error.`, measured on
/// ansible-core 2.22.1: the sentence and its help as the link behind the action's.
fn chain_not_found(result: &mut TaskResult, msg: &str) {
    if let Some(why) = msg.strip_prefix(UNEXPECTED_ACTION_FAIL)
        && why.starts_with("Could not find or access '")
        && !result.0.contains_key(crate::render::CHAIN_KEY)
    {
        result.0.insert(
            crate::render::CHAIN_KEY.into(),
            json!([
                crate::render::lead("Task failed: Unexpected AnsibleActionFail error."),
                crate::render::cause(
                    why,
                    None,
                    Some(crate::action_plugins::files::NOT_FOUND_HELP)
                )
            ]),
        );
    }
}

/// Whether `result` is the agent's report of a module whose interpreter is not there: the shell's
/// rc 127, no output, and the reference's sentence, which its action raises rather than the
/// module returning it.
fn missing_interpreter(result: &TaskResult) -> bool {
    result.0.get("rc").and_then(Value::as_i64) == Some(127)
        && result.0.get("module_stdout").and_then(Value::as_str) == Some("")
        && result
            .0
            .get("msg")
            .and_then(Value::as_str)
            .is_some_and(|msg| {
                msg.starts_with("The module interpreter '") && msg.ends_with("' was not found.")
            })
}

pub(super) fn all_hold(
    conditions: &[String],
    vars: &HostVars,
    templar: &Templar,
) -> Result<bool, TemplateError> {
    for c in conditions {
        if c.starts_with(crate::playbook::NOT_A_CONDITION) {
            return Err(TemplateError(crate::playbook::MUST_BE_STRINGS.into()));
        }
        crate::profile::count(crate::profile::Counter::RenderWhen, 1);
        if !templar.condition(c, vars)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// What a loop over an empty list reports and registers. The reference shows the task as
/// `skipping` and gives `skipped_reason` this exact wording, with no items behind it.
pub(in crate::executor) fn empty_loop_result() -> TaskResult {
    let mut r = Map::new();
    r.insert("changed".into(), json!(false));
    r.insert("skipped".into(), json!(true));
    r.insert("skipped_reason".into(), json!("No items in the list"));
    TaskResult(r)
}

/// Whether a task's results are a loop's, given its first item's element. A loop whose list was
/// an undefined variable and whose `when` left it out has one item with no element, and it is
/// reported and registered as a plain task: the reference's `items` is `None` there, so the task
/// goes through `_execute` once, never through `_run_loop`.
pub(in crate::executor) fn loops(task: &PlayTask, first: Option<&Option<Value>>) -> bool {
    task.loop_items.is_some() && !matches!(first, Some(None))
}
