// SPDX-License-Identifier: GPL-3.0-or-later
//! Turning one task's results into the events the coordinator shows.

use crate::value::{TaskResult, Value, failed_when_decides};
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

use crate::playbook::{Flag, PlayTask};
use crate::render::{DIFF_KEY, Dump, ERROR_KEY, ErrorBlock, UNREAD};

use super::coordinator::Event;
use super::debugger::{self, Answer, Hold, Kind};
use super::run::{
    RetryLine, asks_to_be_hidden, classify_as, empty_loop_result, loops, registered_item,
    registered_summary,
};

/// The key an item's result carries the host it was delegated to under, when the task's items
/// do not agree on one: a string, or null for an item that ran on its own host. Taken off with
/// the other `_volant_` keys.
const DELEGATE_KEY: &str = "_volant_delegate";

/// An extended loop's own variable, which each item's result holds too.
const LOOP_STATE: &str = "ansible_loop";

/// The key an item's result carries its own `no_log` under, when the task's is a template.
const NO_LOG_KEY: &str = "_volant_no_log";

/// Marks the result `r` of `item` with what its line and registration need of the item: its tags,
/// its own `no_log`, and the host it was delegated to when that is its own.
pub(super) fn mark_item(
    task: &PlayTask,
    item: &super::prepare::Item,
    r: &mut TaskResult,
    templar: &crate::template::Templar,
) {
    super::run::keep_item_tags(task, item, r);
    loop_keys(task, item, r, templar);
    if let Some(delegate) = &item.delegate {
        r.0.insert(DELEGATE_KEY.into(), delegate.name.clone().into());
        // Measured on ansible-core 2.19.12: under `delegate_facts` each item's facts go to its
        // own delegate.
        if task.delegates_facts() {
            let to = delegate.name.as_ref().unwrap_or(&delegate.host);
            r.0.insert(super::run::FACT_HOST_KEY.into(), to.clone().into());
        }
    }
}

/// Puts in the result `r` of `item` what the loop gives each item's result beyond the item
/// itself, a skipped item's included: its own `no_log` among them.
pub(super) fn loop_keys(
    task: &PlayTask,
    item: &super::prepare::Item,
    r: &mut TaskResult,
    templar: &crate::template::Templar,
) {
    if let Some(hidden) = super::prepare::item_no_log(task, item, templar) {
        r.0.insert(NO_LOG_KEY.into(), hidden.into());
    }
    // Measured on ansible-core 2.19.12: an item's result holds its `index_var` beside
    // `ansible_index_var`, registered and shown.
    if let Some(name) = &task.index_var
        && item.element.is_some()
        && let Some(index) = item.vars.get(name)
    {
        r.0.insert(name.clone(), index.clone());
    }
    // And an `extended` loop's item holds its `ansible_loop`. The reference puts `allitems` in
    // it too, one list every item shares: here each item would hold a copy of its own, which
    // grows with the square of the loop's length.
    if item.element.is_some()
        && task.loop_extended.is_some()
        && super::prepare::extended(task, &item.vars, templar)
        && let Some(state) = item.vars.get(LOOP_STATE)
    {
        r.0.insert(LOOP_STATE.into(), state.clone());
    }
}

/// Sends the result lines of one task and its `TaskDone`. Returns the result a rescue would be
/// given as `ansible_failed_result` when the task failed for good, and `None` when it did not:
/// for a loop that is the aggregate, `results` and all, as the reference hands it over.
///
/// `labels` is parallel to `results`: each item's display label, honouring a custom
/// `loop_control.label` template where the playbook gave one. `rescuable` says whether a
/// `rescue` around this step takes a failure here, which is what tells a `fatal:` line that
/// counts `failed` from one that counts `rescued`.
///
/// `retries` is parallel to `results` too: the retry lines of the attempts that item needed, in
/// order. They are sent from here rather than as they happen because the reference
/// prints each item's retry lines directly in front of that item's own result line - measured
/// with a loop whose first item passed and whose second needed two attempts.
///
/// `ignored` is parallel to `results` too: each item's `ignore_errors` as `prepare` rendered it,
/// where the task wrote a template, and the task's own keyword for an item it is missing.
/// Measured on ansible-core 2.22.1: a loop ignores its failures as soon as one of its items,
/// failed or not, has a true `ignore_errors`.
///
/// `names` is parallel to `results` as well: each item's task name, already templated. The
/// `FAILED - RETRYING` line shows it rather than the raw `task.name` - measured, a templated name
/// like `probe {{ n }}` renders there the way it does everywhere else.
///
/// A result that opens the debugger prompt is held there: the host waits for the operator's
/// answer before the task's `TaskDone`, without its fork, and `r` comes back as the result
/// [`debugger::redo_of`] reads, with no `TaskDone` sent, for the driver to run the step again.
#[expect(
    clippy::too_many_arguments,
    reason = "four lists parallel to results: labels, ignored, retries and names; folding them into a struct hides which is parallel to what"
)]
#[expect(clippy::too_many_lines)]
pub(super) async fn report_task(
    tx: &mpsc::Sender<Event>,
    host: &str,
    index: usize,
    task: &PlayTask,
    mut results: Vec<(Option<Value>, TaskResult)>,
    labels: &[Option<String>],
    ignored: &[Option<bool>],
    retries: &[Vec<RetryLine>],
    names: &[String],
    dump: Dump,
    rescuable: bool,
    delegate: Option<&str>,
    hold: Hold<'_>,
) -> Option<TaskResult> {
    // Measured on ansible-core 2.19.12: a task delegated to its own host shows no arrow,
    // `changed: [h1]` under `delegate_to: h1`, as the default callback's `host_label` compares the
    // two names.
    let delegate = delegate.filter(|to| *to != host);
    let is_loop = loops(task, results.first().map(|(element, _)| element));
    let censored = task.censors();
    let whole_hidden = hides_whole(task);
    let own = |i: usize| {
        ignored
            .get(i)
            .copied()
            .flatten()
            .unwrap_or_else(|| task.ignores_errors())
    };
    let any_ignored = (0..results.len()).any(own);
    let ignores = |i: usize| if is_loop { any_ignored } else { own(i) };
    // Whether a failed item stands: one that `ignore_errors` did not cover. An item fails
    // the task by its `failed_when_result` when one of the items has it: a result whose retries
    // ran out says `failed: true` and passes under `failed_when: false`.
    let decided = failed_when_decides(results.iter().map(|(_, r)| r));
    let failure_stands = results
        .iter()
        .enumerate()
        .any(|(i, (_, r))| r.is_failed_among(decided) && !ignores(i));
    let mut any_failed = results.iter().any(|(_, r)| r.is_failed_among(decided));
    let mut aggregate = is_loop.then(|| aggregate(task, &results, dump, any_failed, whole_hidden));
    // A `register` expression that failed fails the task, whatever its results say.
    let broken = results
        .last()
        .is_some_and(|(_, r)| r.0.contains_key(crate::render::WHOLE_KEY));
    // Measured on ansible-core 2.22.1: over an empty list `ignore_errors` does not cover it.
    let over_nothing = broken && !is_loop && results[0].1.0.contains_key("results");
    let ignores = |i: usize| ignores(i) && !(over_nothing && task.loop_items.is_some());
    let failure_stands = failure_stands || (broken && !ignores(results.len() - 1));
    any_failed |= broken;
    if broken && let Some((aggregate, show)) = &mut aggregate {
        // The block is the loop's, and an item's line has none of it.
        let last = results.last_mut().map(|(_, r)| &mut r.0);
        if let Some(whole) = last.and_then(|r| r.swap_remove(crate::render::WHOLE_KEY)) {
            aggregate.0.insert(crate::render::WHOLE_KEY.into(), whole);
        }
        aggregate.0.insert("failed".into(), Value::Bool(true));
        *show = dump == Dump::Debug && !whole_hidden;
    }
    // The result the debugger judges: the task's own, or the loop's aggregate.
    let judged = match &aggregate {
        Some((aggregate, _)) => Some(classify_as(
            aggregate,
            any_failed,
            !failure_stands,
            rescuable,
        )),
        None => results
            .first()
            .map(|(_, r)| classify_as(r, any_failed, ignores(0), rescuable)),
    };
    let answer = match judged {
        Some(outcome) if debugger::opens_for(task, hold.by_default, Kind::of(outcome)) => {
            let (reply, answer) = oneshot::channel();
            let _ = tx
                .send(Event::Debug {
                    host: host.to_string(),
                    index,
                    reply,
                })
                .await;
            Some(answer)
        }
        _ => None,
    };
    // `-vv` only, and the caller passes nothing below it. Measured on ansible-core 2.19.12: a
    // loop's lines come after its items, a single result's before its line.
    let say_saved = || async {
        for name in hold.saved {
            let _ = tx
                .send(Event::Display {
                    host: host.to_string(),
                    index,
                    line: format!("Notification for handler {name} has been saved."),
                    shade: crate::executor::coordinator::Shade::Plain,
                    banner: true,
                })
                .await;
        }
    };
    if !is_loop {
        say_saved().await;
    }
    let written = task.register.projections().iter();
    let reserved: Vec<String> = written
        .map(|p| (p.name.as_str(), p.key.as_ref()))
        .chain(
            (task.register.name().into_iter())
                .map(|name| (name, task.value_origins.get("register"))),
        )
        .filter_map(|(name, at)| crate::vars::reserved::register_warning(name, at))
        .collect();
    let say_reserved = || async {
        for message in &reserved {
            let _ = tx
                .send(Event::Warning {
                    host: host.to_string(),
                    index,
                    message: message.clone(),
                    censored: false,
                })
                .await;
        }
    };
    let mut first_failure: Option<TaskResult> = None;
    // A loop's items go into its aggregate once their lines are out. Each line carries a copy,
    // which the coordinator drops once printed: the aggregate built first would hold every
    // item twice for as long as the loop's lines take.
    let mut kept = Vec::with_capacity(if aggregate.is_some() {
        results.len()
    } else {
        0
    });
    for (i, (element, r)) in results.into_iter().enumerate() {
        let censored =
            r.0.get(NO_LOG_KEY)
                .and_then(Value::as_bool)
                .unwrap_or(censored);
        let unsent = |(_, attempt): &&RetryLine| !attempt.0.contains_key(super::run::SHOWN);
        for (left, attempt) in retries.get(i).into_iter().flatten().filter(unsent) {
            let _ = tx
                .send(Event::Retrying {
                    host: host.to_string(),
                    index,
                    name: names.get(i).cloned().unwrap_or_else(|| task.name.clone()),
                    left: *left,
                    result: attempt.clone(),
                    censored: censored || asks_to_be_hidden(attempt),
                })
                .await;
        }
        let fails = r.is_failed_among(decided) || (broken && !is_loop);
        let outcome = classify_as(
            &r,
            r.is_failed() || (broken && !is_loop),
            ignores(i),
            rescuable,
        );
        if fails && first_failure.is_none() {
            first_failure = Some(r.clone());
        }
        let label = labels.get(i).cloned().flatten();
        let error = (r.failed() && !r.0.contains_key(crate::render::NO_BLOCK_KEY)).then(|| {
            let origin = task.origin.as_ref().filter(|_| !task.implicit);
            let mut block = ErrorBlock::of(&r, origin, censored);
            if origin.is_none() && !censored {
                block.unknown = generated::generated_source(task);
            }
            block
        });
        // A loop item's line shows the loop's own keys, as its registered result holds them:
        // measured on ansible-core 2.19.12 for a failed item and an `assert`'s, on the agent path
        // and the controller side alike. The `_ansible_` keys stay for the renderer to read.
        let hidden = censored || asks_to_be_hidden(&r) || r.0.contains_key(UNREAD);
        let to = match r.0.get(DELEGATE_KEY) {
            Some(to) => to.as_str().filter(|to| *to != host).map(str::to_string),
            None => delegate.map(str::to_string),
        };
        let mut shown = if aggregate.is_some() {
            let line = r.clone();
            kept.push((element.clone(), r));
            line
        } else {
            r
        };
        shown.0.swap_remove(ERROR_KEY);
        if censored {
            shown.0.swap_remove(UNREAD);
        }
        if is_loop && let Some(element) = &element {
            item_keys(task, &mut shown.0, element);
        }
        // A templated `diff` was rendered per item for the module, which only reports a diff
        // when it is on, so a result that carries one stands for an asked-for diff; one that
        // rendered false carries none and is not counted as asked.
        let asked = match task.diff {
            None | Some(Flag::Fixed(false)) => false,
            Some(Flag::Fixed(true)) => true,
            Some(Flag::Template(_)) => shown.0.contains_key("diff"),
        };
        if asked {
            shown.0.insert(DIFF_KEY.into(), Value::Bool(true));
        }
        if !is_loop {
            say_reserved().await;
        }
        let _ = tx
            .send(Event::Result {
                host: host.to_string(),
                index,
                label,
                outcome,
                result: shown,
                dump,
                show: true,
                counts: !is_loop,
                // A result that asks to be hidden (`include_vars` of a vaulted file) is censored
                // on its own line whatever the task's `no_log` says. Its error block is not: the
                // reference words that block from the task's own `no_log` alone.
                censored: hidden,
                delegate: to,
                error: error.map(Box::new),
                task_origin: task.origin.clone(),
            })
            .await;
    }
    if is_loop {
        say_saved().await;
    }
    let mut failure = first_failure.map(|r| without_error(&r));
    if is_loop {
        say_reserved().await;
    }
    if let Some((aggregate, show)) = aggregate {
        let mut aggregate = aggregate;
        if let Some(slot) = aggregate.0.get_mut(crate::render::LOOP_RESULTS) {
            let items = kept
                .into_iter()
                .map(|(element, r)| registered_item(task, element.as_ref(), r));
            *slot = items.collect();
        }
        let outcome = classify_as(&aggregate, any_failed, !failure_stands, rescuable);
        let error = broken.then(|| Box::new(ErrorBlock::of(&aggregate, None, whole_hidden)));
        aggregate.0.swap_remove(crate::render::WHOLE_KEY);
        // Measured on ansible-core 2.19.12: a rescue reading `ansible_failed_result.results`
        // after a loop whose second item failed sees all three items. The aggregate is the
        // whole task's result, which is what the reference hands over - an item's own result
        // would lose the ones behind it.
        if any_failed {
            failure = Some(aggregate.clone());
        }
        let _ = tx
            .send(Event::Result {
                host: host.to_string(),
                index,
                label: None,
                outcome,
                result: aggregate,
                dump,
                show,
                counts: true,
                censored: whole_hidden,
                delegate: delegate.map(str::to_string),
                error,
                task_origin: None,
            })
            .await;
    }
    if let Some(answer) = answer {
        hold.release();
        // A coordinator that went away without answering leaves the result as it is.
        if let Ok(Answer::Redo(edited)) = answer.await {
            return Some(debugger::redo_result(edited));
        }
    }
    let _ = tx
        .send(Event::TaskDone {
            host: host.to_string(),
            index,
        })
        .await;
    if failure_stands {
        failure.or_else(|| Some(TaskResult::default()))
    } else {
        None
    }
}

/// Whether the result of a whole loop is hidden. Measured on ansible-core 2.22.1: each item renders
/// its own `no_log` and the loop never does, so a template hides the loop's result whatever its
/// items rendered it to.
pub(super) fn hides_whole(task: &PlayTask) -> bool {
    task.censors() || task.deferred.no_log.is_some()
}

/// A loop's aggregate result and whether it shows a line of its own. A loop over an empty list
/// has no item lines to carry it, so the aggregate is the whole display: one `skipping` line for
/// the task.
fn aggregate(
    task: &PlayTask,
    results: &[(Option<Value>, TaskResult)],
    dump: Dump,
    any_failed: bool,
    censored: bool,
) -> (TaskResult, bool) {
    if results.is_empty() {
        return (empty_loop_result(), true);
    }
    let aggregate = match registered_summary(task, results) {
        // The items are not part of the line the `default` callback prints; `minimal` and
        // `oneline` show them, and read them back from here.
        Value::Object(m) => {
            let mut m = Arc::unwrap_or_clone(m);
            if let Some(items) = m.swap_remove("results") {
                m.insert(crate::render::LOOP_RESULTS.into(), items);
            }
            TaskResult(m)
        }
        _ => TaskResult::default(),
    };
    // The reference prints no aggregate line for a loop that had items, except when
    // every one of them was skipped: `v2_runner_on_skipped` fires once for the task
    // itself, after the item lines, whenever the aggregate it hands over comes back
    // skipped - measured, `geerlingguy.git : Build git.` with a false `when` prints its
    // two item lines and then `skipping: [host]`. An ok, changed or failed loop still
    // shows nothing here: the item lines (and `...ignoring`) carry the message alone.
    //
    // A failed `debug` loop is the exception, measured: `_clean_results` strips a `debug`
    // result with a `msg` down to that `msg`, `results` included, so the callback no
    // longer sees a loop and prints `fatal: [h]: FAILED! => {"msg": "One or more items
    // failed"}` after the items. A `no_log` one has no `msg` left to keep, and no line.
    let show = aggregate.skipped() || (dump == Dump::Debug && any_failed && !censored);
    (aggregate, show)
}

/// `r` as it is registered or handed to a rescue: without the error block's message the executor
/// left on it, and without the `_ansible_` keys, which the reference strips on the way too
/// (measured: a registered `debug` holds `msg`, `failed` and `changed` alone). The mark of a
/// replay's `no_log` answer stays, for a later read of it to be unknown.
pub(super) fn without_error(r: &TaskResult) -> TaskResult {
    let mut r = r.clone();
    strip_error(&mut r);
    crate::executor::run::export_order(&mut r.0, None);
    r
}

/// [`without_error`] in place.
pub(super) fn strip_error(r: &mut TaskResult) {
    r.0.swap_remove(ERROR_KEY);
    // A module's result is registered with `ansible_parsed` and shown without it: ansible-core
    // 2.22 exports the key everywhere but to the callbacks.
    if let Some(parsed) = r.0.swap_remove(crate::executor::run::PARSED_KEY) {
        r.0.insert("ansible_parsed".into(), parsed);
    }
    if let Some(warnings) = r.0.swap_remove(crate::executor::run::WARNINGS_KEY) {
        r.0.insert("warnings".into(), warnings);
    }
    // `changed` and `failed` are always exported to what is registered, a skip's included.
    r.0.entry("changed".into()).or_insert(Value::Bool(false));
    r.0.entry("failed".into()).or_insert(Value::Bool(false));
    r.0.retain(|k, _| {
        !k.starts_with("_ansible_")
            && (!k.starts_with("_volant_") || k == crate::template::unknown::CENSORED)
    });
}

/// The keys the reference adds to a loop item's result: the item under the loop's variable name,
/// and that name under `ansible_loop_var`.
pub(super) fn item_keys(
    task: &PlayTask,
    result: &mut crate::value::Map<String, Value>,
    element: &Value,
) {
    // An item a loop kept as bytes shows as its text, as the result of a template does. Measured on
    // ansible-core 2.22.1: an item that is null has no key.
    if !element.is_null() {
        result.insert(task.loop_var.clone(), crate::template::kept_text(element));
    }
    result.insert(
        "ansible_loop_var".into(),
        Value::from(task.loop_var.clone()),
    );
    if let Some(name) = &task.index_var {
        result.insert("ansible_index_var".into(), Value::from(name.clone()));
    }
}

mod generated;
#[cfg(test)]
mod tests;
