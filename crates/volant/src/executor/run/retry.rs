// SPDX-License-Identifier: GPL-3.0-or-later

use std::time::Duration;

use crate::value::TaskResult;
use crate::value::{Value, json};

use crate::executor::prepare::Item;
use crate::playbook::PlayTask;
use crate::template::{Templar, TemplateError};
use crate::vars::HostVars;

use super::conditions::all_hold;
use super::judge::{apply_conditions, condition_vars, settle_failure, timed_out};
use super::noted::{note, noting};
use super::raise::{settled_raise, was_raised};

/// What `until`, `retries` and `delay` ask of one task, rendered against its own variables.
///
/// The rule is ansible-core 2.19.12's `TaskExecutor._execute` (`task_executor.py`, the attempt
/// loop): `retries: R` is **R + 1 runs**, the first plus R retries, and `until` with no `retries`
/// is R = 3. A retry line and the `delay` follow each of the first R failed runs, never the last;
/// the line after run `i` says `(R - i retries left)` (ansible-core 2.22), so the last says `(0 retries left)`
/// and is followed by one more run. A run out of attempts reports `attempts: R`, not R + 1.
/// Measured there on the dev machine: `retries: 2` on a failing `shell` that appends a line to a
/// file prints both retry lines, reports `"attempts": 2`, and leaves **three** lines in the file.
/// Also measured: `retries` with no `until` retries while the result is failed; `retries` under 1
/// (0 and -1) turns the whole machinery off, so the task runs once, prints no retry line, carries
/// no `attempts` and is not failed by a condition that never held; the default `delay` is five
/// seconds.
#[derive(Clone)]
pub(in crate::executor) struct Retry {
    /// R: the runs after the first, never zero.
    pub(in crate::executor) retries: u32,
    pub(in crate::executor) delay: Duration,
    /// The conditions that end the loop. Empty means "the result did not fail".
    until: Vec<String>,
    /// What `time.sleep(delay)` raises in the reference, for a delay it refuses.
    unsleepable: Option<&'static str>,
}

/// `time.sleep` on a value Python's clock, nanoseconds in a signed 64-bit integer, cannot hold.
pub(super) const PYTIME_OUT_OF_RANGE: &str = "Task failed: timestamp out of range for C PyTime_t";

/// `time.sleep(float('nan'))`.
const SLEEP_NAN: &str = "Task failed: Invalid value NaN (not a number)";

impl Retry {
    /// The failure the reference's wait between two attempts raises for a `delay` its
    /// `time.sleep` refuses, in place of the wait: the item ends there, after the retry line.
    /// Measured on ansible-core 2.19.12: `retries: 1` on a failing `command` with `delay: 1e20`
    /// prints `(1 retries left)`, then fails the item with `{"changed": false, "msg": "Task
    /// failed: timestamp out of range for C PyTime_t"}`, and `delay: nan` with `Task failed:
    /// Invalid value NaN (not a number)`.
    pub(in crate::executor) fn sleep_failure(&self) -> Option<TaskResult> {
        self.unsleepable.map(|msg| {
            let mut failed = TaskResult::failed_with(msg);
            failed.0.insert("changed".into(), json!(false));
            failed
        })
    }
}

/// `item` is the one whose variables `retries` and `delay` are rendered against.
pub(super) fn retry_plan(
    task: &PlayTask,
    item: Option<&Item>,
    templar: &Templar,
) -> Result<Option<Retry>, TaskResult> {
    let empty = HostVars::default();
    let vars = item.map_or(&empty, |i| &i.vars);
    // `retries` is the reference's `isa='int'`, which refuses a value it would truncate (its
    // `Decimal` check: `'2.5'` and `2.5` fail, `'2.0'` and `true` pass), and `delay` its
    // `isa='float'`. Measured on ansible-core 2.19.12, both messages included.
    let number = |raw: &Value, keyword: &'static str, isa: &str| -> Result<f64, TaskResult> {
        let rendered = templar
            .render_value(raw, vars)
            .map_err(|e| raised(&format!("Task failed: {}", e.0), Vec::new()))?;
        let n = match &rendered {
            Value::Bool(b) => Some(f64::from(u8::from(*b))),
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        };
        n.filter(|n| isa == "float" || (n.is_finite() && n.fract() == 0.0))
            .ok_or_else(|| {
                let keyword_error = format!("Error processing keyword '{keyword}'.");
                let value_error = format!(
                    "The value {} could not be converted to '{isa}'.",
                    crate::playbook::python_repr(&rendered)
                );
                let at = task.value_origins.get(keyword);
                // Measured on ansible-core 2.19.12: the keyword's cause points at the keyword's
                // value, and the conversion's at where the value was written - the same place
                // for a literal (`delay: x`). A value a template produced was written somewhere
                // this engine does not track, so its sentence joins the keyword's, as the
                // reference joins a cause that has no origin of its own.
                let literal = !matches!(raw, Value::String(s) if Templar::is_template(s));
                let causes = if literal {
                    vec![
                        crate::render::cause(&keyword_error, at, None),
                        crate::render::cause(&value_error, at, None),
                    ]
                } else {
                    vec![crate::render::cause(
                        &crate::render::concat_message(&keyword_error, &value_error),
                        at,
                        None,
                    )]
                };
                raised(
                    &format!(
                        "Task failed: {}",
                        crate::render::concat_message(&keyword_error, &value_error)
                    ),
                    causes,
                )
            })
    };
    let retries = match &task.retries {
        Some(raw) => {
            let n = number(raw, "retries", "int")?;
            if n < 1.0 {
                return Ok(None);
            }
            n as u32
        }
        None if task.until.is_empty() => return Ok(None),
        None => 3,
    };
    // `if delay < 0: delay = 1` in ansible-core 2.19.12 `task_executor.py`, then `time.sleep`,
    // which refuses NaN and anything its nanosecond clock cannot hold.
    let (delay, unsleepable) = match &task.delay {
        Some(raw) => match number(raw, "delay", "float")? {
            d if d.is_nan() => (Duration::MAX, Some(SLEEP_NAN)),
            d if d < 0.0 => (Duration::from_secs(1), None),
            d if d * 1e9 > i64::MAX as f64 => (Duration::MAX, Some(PYTIME_OUT_OF_RANGE)),
            d => (Duration::from_secs_f64(d), None),
        },
        None => (Duration::from_secs(5), None),
    };
    Ok(Some(Retry {
        retries,
        delay,
        until: task.until.clone(),
        unsleepable,
    }))
}

/// One item's retry plan, or the failed result it reports instead of running: its `retries` or
/// `delay` did not render, or the task's `timeout` is out of range.
pub(in crate::executor) type ItemRetry = Result<Option<Retry>, TaskResult>;

/// The largest `timeout` the reference accepts (`_alarm_timeout.py`, `_MAX_TIMEOUT`).
const MAX_TIMEOUT: u64 = 100_000_000;

/// Each item's retry plan, rendered against its own variables: the reference post-validates
/// `retries` and `delay` once per item. An item whose render fails reports that failure and the
/// other items run: measured on ansible-core 2.19.12, a loop with `retries: "{{ item.r }}"` over
/// `r: 1`, `r: 2`, `r: x` and `r: 0` retries the first once and the second twice, fails the
/// third alone with `Task failed: Error processing keyword 'retries': The value 'x' could not be
/// converted to 'int'.`, and runs the fourth once with no `attempts`. A skipped item renders
/// nothing.
///
/// A `timeout` over [`MAX_TIMEOUT`] fails each item that runs, after the retry plan rendered, as
/// the reference's alarm refuses it at the first attempt: measured on ansible-core 2.19.12,
/// `timeout: 100000001` fails every item of a loop with `Task failed: Timeout 100000001 is
/// invalid, it must be between 0 and 100000000.` and runs nothing. Every deadline behind this
/// point is then a sum that fits.
pub(in crate::executor) fn retry_plans(
    task: &PlayTask,
    items: &[Item],
    templar: &Templar,
) -> Vec<ItemRetry> {
    items
        .iter()
        .map(|item| {
            if item.skipped.is_some() {
                return Ok(None);
            }
            let plan = retry_plan(task, Some(item), templar)?;
            match task.timeout {
                Some(t) if t > MAX_TIMEOUT => Err(raised(
                    &format!(
                        "Task failed: Timeout {t} is invalid, it must be between 0 and {MAX_TIMEOUT}."
                    ),
                    Vec::new(),
                )),
                _ => Ok(plan),
            }
        })
        .collect()
}

/// A controller-side task its `timeout` ended. Measured on ansible-core 2.19.12: its error block
/// chains `Timed out after N second(s).` behind `Task failed.`, where a module's timeout prints
/// one line.
pub(in crate::executor) fn local_timed_out(seconds: u64) -> TaskResult {
    let mut r = TaskResult::timed_out(seconds);
    r.0.insert(
        crate::render::CHAIN_KEY.into(),
        json!([crate::render::cause(
            &format!("Timed out after {seconds} second(s)."),
            None,
            None
        )]),
    );
    r
}

/// Marks a result [`raised`] built, which carries nothing a module would add, such as the
/// interpreter the host was found to use. Dropped with the other `_volant_` keys.
pub(crate) const RAISED_KEY: &str = "_volant_raised";

/// A failure the executor raised rather than a module returned: `changed: false` and the message,
/// measured on ansible-core 2.19.12, and the causes its error block chains, if any.
pub(super) fn raised(msg: &str, causes: Vec<Value>) -> TaskResult {
    let mut failed = TaskResult::failed_with(msg);
    failed.0.insert("changed".into(), json!(false));
    failed.0.insert(RAISED_KEY.into(), json!(true));
    if !causes.is_empty() {
        failed
            .0
            .insert(crate::render::CHAIN_KEY.into(), Value::from(causes));
    }
    failed
}

/// Whether any item of [`retry_plans`] retries or failed to render, which sends the task down
/// the one-item-at-a-time path.
pub(in crate::executor) fn any_retried(plans: &[ItemRetry]) -> bool {
    plans.iter().any(|plan| !matches!(plan, Ok(None)))
}

/// Whether a remote task runs its items one at a time, each on its own trip to the agent: one
/// that retries, pauses or can break, since the agent cannot be told to stop after an item it has
/// not answered yet; a job that is waited for, each look at it a trip of its own; and a loop
/// whose items escalate differently, each over its own link, or read the items before them.
pub(in crate::executor) fn item_by_item(
    task: &PlayTask,
    plans: &[ItemRetry],
    items: &[Item],
) -> bool {
    any_retried(plans)
        || !task.break_when.is_empty()
        || task.loop_pause.is_some()
        || super::async_job::polls(task)
        || items
            .iter()
            .any(|item| item.escalation.is_some() || item.previous.is_some())
}

/// Whether the attempt loop stops here: the `until` conditions all hold, or - when the task gave
/// none - the result did not fail.
///
/// Measured on ansible-core 2.19.12, both halves: a task whose `failed_when` makes it fail while
/// its `until` holds stops at once (`attempts: 1`, no retry line), and a task whose
/// `changed_when` makes `until: r.changed` false retries although the module itself succeeded.
/// So the conditions decide the result first and `until` reads what they decided, with the
/// registered name bound to it.
pub(super) fn until_holds(
    task: &PlayTask,
    item: &Item,
    result: &TaskResult,
    retry: &Retry,
    templar: &Templar,
) -> Result<bool, TemplateError> {
    if retry.until.is_empty() {
        return Ok(!result.failed());
    }
    match all_hold(
        task,
        "until",
        &retry.until,
        &condition_vars(task, item, result, templar, &[&retry.until]),
        templar,
    ) {
        // A condition that reads an unknown value ends at the attempt the recording ended at.
        Err(e) if crate::template::unknown::reason_in(&e.0).is_some() => {
            Ok(result.0.contains_key(crate::shadow::replay::FINAL))
        }
        held => held,
    }
}

/// One `FAILED - RETRYING` line: the count it shows and the attempt that failed.
pub(in crate::executor) type RetryLine = (u32, TaskResult);

/// What one run of a retried task decides.
pub(in crate::executor) enum Attempt {
    /// The loop ends with this result.
    Done(TaskResult),
    /// Another run follows, after a retry line showing this count, then the `delay`. The result
    /// is the failed attempt's, with `attempts` and `retries` on it, for that line's `Result was:`.
    Again(u32, TaskResult),
}

/// Run `attempt` (from 1) of a retried task, judged: `changed_when` and `failed_when` first,
/// `attempts` set so `until` can read it, then `until`. The one place the attempt rule lives, for
/// the controller-side, remote and action-plugin loops alike.
///
/// An `until` that cannot be evaluated ends the task there, with no further run and no
/// `attempts` - measured, and the reference's own prefix for a task that dies rather than fails.
/// Running out is a failed task even when the module passed (measured with `changed_when: false`
/// under `until: r.changed`), and it reports `attempts: R` although R + 1 runs happened.
pub(in crate::executor) fn judge_attempt(
    task: &PlayTask,
    item: &Item,
    raw: TaskResult,
    attempt: u32,
    retry: &Retry,
    templar: &Templar,
) -> Attempt {
    // The item's label is rendered once its last attempt is in, as `finish` does it.
    match attempt_verdict(task, item, raw, attempt, retry, templar) {
        Attempt::Done(mut r) => {
            r.0.shift_remove(crate::shadow::replay::FINAL);
            if let Some(message) = &item.label_error {
                crate::executor::prepare::label_warned(task, message, &mut r);
            }
            Attempt::Done(r)
        }
        Attempt::Again(left, mut r) => {
            r.0.shift_remove(crate::shadow::replay::FINAL);
            // ansible-core 2.22 shows a loop item's attempt with the item's keys.
            if let Some(element) = &item.element {
                crate::executor::report::item_keys(task, &mut r.0, element);
            }
            Attempt::Again(left, r)
        }
    }
}

fn attempt_verdict(
    task: &PlayTask,
    item: &Item,
    raw: TaskResult,
    attempt: u32,
    retry: &Retry,
    templar: &Templar,
) -> Attempt {
    // Out of the whole loop, as the reference's timeout exception is: see `finish`.
    if timed_out(&raw) {
        return Attempt::Done(raw);
    }
    if was_raised(&raw) {
        return Attempt::Done(settled_raise(raw, task));
    }
    // Before the conditions, which may read it, and again after them, since a condition that
    // could not be evaluated hands back a result of its own.
    let mut raw = raw;
    // The module's keys end before `attempts`.
    raw.0
        .entry(volant_protocol::MODULE_END.into())
        .or_insert(Value::Bool(false));
    raw.0.insert("attempts".into(), json!(attempt));
    let mut r = noting(|| apply_conditions(task, item, raw, templar));
    r.0.insert("attempts".into(), json!(attempt));
    let (held, said) = crate::playbook::shown_by(|| until_holds(task, item, &r, retry, templar));
    note(&mut r, said);
    match held {
        // Measured on ansible-core 2.19.12: `changed: false`, and a cause pointing at the
        // `until` value.
        Err(e) => {
            let at = crate::executor::prepare::undefined::broken_at(&task.until, &e.0);
            let at = at.as_ref().or(task.value_origins.get("until"));
            let link = "An 'until' expression failed.";
            let (brief, chain) = expression_failed(link, conditional_cause(&e, at));
            return Attempt::Done(raised(&format!("Task failed: {brief}"), chain));
        }
        Ok(true) => {
            settle_failure(&mut r, task);
            return Attempt::Done(r);
        }
        Ok(false) => {}
    }
    if attempt > retry.retries {
        r.0.insert("attempts".into(), json!(retry.retries));
        // Out of attempts the result fails, unless a `failed_when` decided it: ansible-core 2.22
        // reads `failed` off `failed_when_result` when there is one.
        let decided = r.0.get("failed_when_result").and_then(Value::as_bool);
        let own = r.failed();
        r.0.insert("failed".into(), json!(decided.unwrap_or(true)));
        // A result that only ran out of attempts raised nothing: no error is shown for it.
        if own || decided.is_some() {
            settle_failure(&mut r, task);
        } else {
            r.0.insert(crate::render::NO_BLOCK_KEY.into(), Value::Bool(true));
        }
        return Attempt::Done(r);
    }
    // `retries` is the reference's count of runs, R + 1, measured in its `Result was:`, and
    // `attempts` there the attempt about to start since ansible-core 2.22.
    r.0.insert("retries".into(), json!(retry.retries + 1));
    r.0.insert("attempts".into(), json!(attempt + 1));
    // ansible-core 2.22 counts the attempt about to start as made: `(R - i retries left)`.
    Attempt::Again(retry.retries - attempt, r)
}

/// What an `until` that cannot be evaluated reports.
///
/// Measured on ansible-core 2.19.12: `Task failed: Error while evaluating conditional: object of
/// type 'dict' has no attribute 'nosuchkey'`, with no further attempt and no `attempts`. The
/// prefix is the reference's, which is what a playbook testing `'Task failed' in result.msg`
/// reads; the sentence behind it is this engine's own wording for the same fault.
///
/// An untrusted expression is refused in the reference's own words, with no prefix.
pub(super) fn conditional_error(err: &TemplateError) -> String {
    format!("Task failed: {}", conditional_sentence(err))
}

/// The sentence of a condition that cannot be evaluated, without `Task failed: `.
pub(super) fn conditional_sentence(err: &TemplateError) -> String {
    // Jinja's syntax error and a result that is no boolean are sentences of their own too.
    if err.0 == crate::template::UNTRUSTED
        || err.0 == crate::playbook::MUST_BE_STRINGS
        || err.0.starts_with("Syntax error in ")
        || err.0.starts_with(crate::template::NOT_BOOLEAN)
    {
        err.0.clone()
    } else if let Some(python) = err.0.strip_prefix("Error rendering template: ") {
        // Python's error in a condition is worded as one in an expression, measured on
        // ansible-core 2.22.1 for `changed_when: 1 / 0`.
        format!("Error rendering expression: {python}")
    } else if err.0.starts_with(crate::vault::UNDECRYPTABLE) {
        format!("Error rendering expression: {}", err.0)
    } else {
        format!("Error while evaluating conditional: {}", err.0)
    }
}

/// The brief message and the chain of a condition that cannot be evaluated, `cause`, raised
/// behind `link`, the sentence ansible-core 2.22 puts in front of it (`An 'until' expression
/// failed.`) at the same place. `format_event_verbose_message` merges the two links into one when
/// the condition's carries no help.
pub(super) fn expression_failed(link: &str, cause: Value) -> (String, Vec<Value>) {
    let sentence = cause.get("msg").and_then(Value::as_str).unwrap_or_default();
    let brief = crate::render::concat_message(link, sentence);
    if cause.get("help").is_some() {
        let mut head = cause.clone();
        if let Value::Object(map) = &mut head {
            let map = std::sync::Arc::make_mut(map);
            map.insert("msg".into(), link.into());
            map.shift_remove("help");
        }
        return (brief, vec![head, cause]);
    }
    let mut merged = cause;
    if let Value::Object(map) = &mut merged {
        std::sync::Arc::make_mut(map).insert("msg".into(), brief.clone().into());
    }
    let mut links = vec![merged];
    crate::executor::prepare::undecryptable::behind(&mut links);
    (brief, links)
}

/// The help the reference prints under the error of a condition, if any.
pub(super) fn condition_help(err: &TemplateError) -> Option<&'static str> {
    match err.0.as_str() {
        crate::template::UNTRUSTED => Some(crate::template::UNTRUSTED_HELP),
        crate::playbook::MUST_BE_STRINGS => Some(crate::playbook::MUST_BE_STRINGS_HELP),
        text => crate::template::broken_help(text),
    }
}

/// The cause a condition that cannot be evaluated gives at `origin`, with the reference's help
/// under an untrusted expression.
pub(super) fn conditional_cause(
    err: &TemplateError,
    origin: Option<&crate::playbook::Origin>,
) -> Value {
    crate::render::cause(&conditional_sentence(err), origin, condition_help(err))
}
