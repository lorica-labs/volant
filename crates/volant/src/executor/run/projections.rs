// SPDX-License-Identifier: GPL-3.0-or-later
//! The mapping form of `register`, and the `_task` an expression reads the running task from.
//!
//! Measured on ansible-core 2.22.1: once the action is over, or was skipped, each expression is
//! evaluated with the variables of the last item that ran. One that fails leaves its name
//! undefined with a sentence of its own and fails the task, after the other names are registered.

use std::path::PathBuf;

use crate::value::{Map, TaskResult, Value, json};

use crate::executor::prepare::Item;
use crate::playbook::{PlayTask, Projection, python_repr};
use crate::render::{ErrorBlock, WHOLE_KEY, block_text, cause, lead};
use crate::tags::{TagSet, TagTree, intern, origin_at};
use crate::template::{TASK_BEFORE, TASK_KEY, TASK_UNAVAILABLE, Templar};
use crate::vars::{HostVars, Scope, VarStore};

use super::judge::{empty_loop_result, loops};
use super::register::{registered_item, registered_value, warn_raw_environment, warning_text};

/// The key the last result of a task holds what each name of its `register` mapping takes under,
/// until it is registered: `{"value": ...}`, or `{"undefined": why}`.
const VALUES_KEY: &str = "_volant_registered";

/// Evaluates the `register` mapping of a task that is over, over its results, and leaves the
/// values and the failure on the last one. The task's own warnings are added first, for an
/// expression to read them.
pub(in crate::executor) fn settle(
    task: &PlayTask,
    items: &[Item],
    results: &mut Vec<(Option<Value>, TaskResult)>,
    templar: &Templar,
) {
    warn_raw_environment(task, results);
    let last = items.get(results.len().saturating_sub(1));
    settle_over(task, last.map(|item| &item.vars), results, templar);
}

/// [`settle`] over the variables of the last item that ran, when the caller has them.
pub(in crate::executor) fn settle_over(
    task: &PlayTask,
    last_vars: Option<&HostVars>,
    results: &mut Vec<(Option<Value>, TaskResult)>,
    templar: &Templar,
) {
    let projections = task.register.projections();
    if projections.is_empty() {
        return;
    }
    if results.is_empty() {
        let mut empty = empty_loop_result();
        let reason = empty.0.get("skipped_reason").cloned().unwrap_or_default();
        empty.0.insert("skip_reason".into(), reason);
        empty.0.insert("results".into(), json!([]));
        results.push((None, empty));
    }
    warn_delimiters(task, results);
    let is_loop = loops(task, results.first().map(|(element, _)| element));
    let mut vars = last_vars.cloned().unwrap_or_default();
    bind(&mut vars, task, over(task, results, is_loop));
    let mut values = Map::new();
    let mut failed = Vec::new();
    for projection in projections {
        let Value::String(text) = &projection.expression else {
            let value = json!({"value": projection.expression.clone()});
            values.insert(projection.name.clone(), value);
            continue;
        };
        let outcome = match templar.expression(text, &vars) {
            Ok(value) => {
                // What a later name reads of this one holds the objects ansible-core keeps in a
                // result, which a template would turn into plain values.
                if let Some(tree) = super::register::with_masks(&value, None, true) {
                    vars.insert_tagged(projection.name.clone(), value.clone(), Some(tree));
                }
                json!({"value": value})
            }
            Err(why) => {
                // Without the host's variables only an expression that reads none can be judged:
                // `record` evaluates the others.
                if last_vars.is_none() && !reads_the_task_alone(text, task, templar) {
                    continue;
                }
                failed.push(sub_event(projection, &why.0));
                json!({"undefined": why.0})
            }
        };
        values.insert(projection.name.clone(), outcome);
    }
    let Some((_, last)) = results.last_mut() else {
        return;
    };
    if !failed.is_empty() {
        let whole = failure(task, last, &failed, projections.len(), is_loop);
        last.0.insert(WHOLE_KEY.into(), whole.into());
        if !is_loop {
            last.0.insert("failed".into(), json!(true));
            last.0
                .insert("exception".into(), json!("(traceback unavailable)"));
        }
    }
    last.0.insert(VALUES_KEY.into(), Value::from(values));
}

/// Writes the names of a `register` mapping for each of `targets`. Results [`settle`] did not
/// see, those of a task that never ran or of a loop over nothing, are settled here over the
/// host's variables.
pub(super) fn record(
    vars: &mut VarStore,
    task: &PlayTask,
    targets: &[String],
    results: &[(Option<Value>, TaskResult)],
) {
    // Most tasks register nothing, and the host's variables are dear to lay out.
    if task.register.projections().is_empty() {
        return;
    }
    let settled = |results: &[(Option<Value>, TaskResult)]| {
        let (_, last) = results.last()?;
        last.0.get(VALUES_KEY)?.as_object().cloned()
    };
    let all = |values: &Map<String, Value>| values.len() == task.register.projections().len();
    let values = settled(results).filter(all).or_else(|| {
        let mut own = results.to_vec();
        let layers = vars.layered_for_host(targets.first()?, &Scope::default());
        let host = HostVars {
            map: layers.map,
            shared: layers.shared,
            facts: layers.facts,
            data_lists: layers.data_lists,
            base: layers.below,
            ..HostVars::default()
        };
        settle_over(
            task,
            Some(&host),
            &mut own,
            &Templar::new(PathBuf::from(".")),
        );
        settled(&own)
    });
    for projection in task.register.projections() {
        let name = projection.name.as_str();
        let Some(taken) = values.as_ref().and_then(|values| values.get(name)) else {
            continue;
        };
        let undefined = taken.get("undefined").and_then(Value::as_str).map(|why| {
            json!(format!(
                "The variable '{name}' is undefined because its register expression failed: {why}"
            ))
        });
        for target in targets {
            if let Some(why) = &undefined {
                let read = written(projection, format!("{{{{ undef({why}) }}}}"));
                vars.set_fact(target, name, read, Some(authored(projection)));
            } else {
                let value = taken.get("value").cloned().unwrap_or_default();
                vars.set_registered(target, name, value, None);
            }
        }
    }
}

/// Lays `held`, what `_task` answers, over `vars`, and each name of a `register` mapping as the
/// template its expression is.
fn bind(vars: &mut HostVars, task: &PlayTask, held: Value) {
    vars.insert_from_host(TASK_KEY.into(), held);
    for projection in task.register.projections() {
        match &projection.expression {
            Value::String(text) => {
                let read = written(projection, format!("{{{{ {text} }}}}"));
                vars.insert_tagged(projection.name.clone(), read, Some(authored(projection)))
            }
            other => vars.insert(projection.name.clone(), other.clone()),
        };
    }
}

/// Lays over `vars` what a condition or a label judging `result` reads of the task: `_task` and
/// the names it registers. `before` is the results of the items in front of it when the caller
/// has them.
pub(in crate::executor) fn lay_registered(
    vars: &mut HostVars,
    task: &PlayTask,
    element: Option<&Value>,
    result: &TaskResult,
    before: Option<&[(Option<Value>, TaskResult)]>,
) {
    let kept = before.is_none().then(|| kept_results(vars)).flatten();
    let held = judging(task, element, result, before.or(kept.as_deref()));
    bind(vars, task, held);
    if let Some(name) = task.register.name() {
        // What the host returned: data, never templated again.
        let held = registered_item(task, element, result.clone());
        vars.insert_from_host(name.to_string(), held);
    }
}

/// What `_task` answers while `result` is judged.
fn judging(
    task: &PlayTask,
    element: Option<&Value>,
    result: &TaskResult,
    before: Option<&[(Option<Value>, TaskResult)]>,
) -> Value {
    let mut one = registered_item(task, element, result.clone());
    // Measured on ansible-core 2.22.1: the result a condition reads has both lists, empty when
    // nothing was said, though the registered result leaves them out. A warning is its text.
    if let Value::Object(map) = &mut one {
        let map = std::sync::Arc::make_mut(map);
        let said = map.get("warnings").and_then(Value::as_array).map(|list| {
            let text = |w: &Value| registered_warning(&warning_text(w)).to_string();
            list.iter().map(text).collect::<Vec<_>>()
        });
        map.insert("warnings".into(), json!(said.unwrap_or_default()));
        map.entry("deprecations".into())
            .or_insert_with(|| json!([]));
    }
    let mut held = Map::new();
    held.insert("result".into(), one.clone());
    held.insert("polymorphic_result".into(), one);
    if let (Some(element), Some(before)) = (element, before) {
        let mut all = before.to_vec();
        all.push((Some(element.clone()), result.clone()));
        held.insert("loop_result".into(), registered_value(task, &all));
    } else if element.is_some() {
        let why = "Volant has it in `register` and the conditions of the task only.";
        held.insert(TASK_UNAVAILABLE.into(), why.into());
    }
    Value::from(held)
}

/// Whether a `break_when` of the task may read the results of the items before.
pub(super) fn reads_loop(task: &PlayTask) -> bool {
    !task.register.projections().is_empty() || task.break_when.iter().any(|c| c.contains(TASK_KEY))
}

/// The results of `items`, for a `break_when` that may read them.
pub(super) fn results_before(
    task: &PlayTask,
    items: &[Item],
    received: &[Option<TaskResult>],
) -> Vec<(Option<Value>, TaskResult)> {
    if task.break_when.is_empty() || !reads_loop(task) {
        return Vec::new();
    }
    crate::executor::prepare::results_of(items, received)
}

/// Lays over `vars` what an item of a loop reads of the items before it: each registered name,
/// and `_task`, with the results of them all when `whole`.
pub(in crate::executor) fn lay_previous(
    vars: &mut HostVars,
    task: &PlayTask,
    before: &[(Option<Value>, TaskResult)],
    whole: bool,
) {
    let mut held = Map::new();
    let last = before
        .last()
        .map(|(element, last)| registered_item(task, element.as_ref(), last.clone()));
    if let Some(last) = &last {
        held.insert("result".into(), last.clone());
        held.insert("polymorphic_result".into(), last.clone());
    }
    if whole {
        held.insert("loop_result".into(), registered_value(task, before));
        let kept = before
            .iter()
            .map(|(element, r)| json!([element.clone(), Value::from(r.0.clone())]));
        held.insert(TASK_BEFORE.into(), kept.collect::<Vec<_>>().into());
    }
    if let Some(last) = last {
        bind(vars, task, held.into());
        if let Some(name) = task.register.name() {
            vars.insert_from_host(name.to_string(), last);
        }
    } else if whole {
        vars.insert_from_host(TASK_KEY.into(), held.into());
    }
}

/// The results [`lay_previous`] kept for the conditions of the item.
fn kept_results(vars: &HostVars) -> Option<Vec<(Option<Value>, TaskResult)>> {
    let kept = vars.get(TASK_KEY)?.get(TASK_BEFORE)?.as_array()?;
    kept.iter()
        .map(|one| {
            let result = one.get(1)?.as_object()?.clone();
            Some((one.get(0).cloned(), TaskResult(result)))
        })
        .collect()
}

/// What `_task` answers once the task is over.
fn over(task: &PlayTask, results: &[(Option<Value>, TaskResult)], is_loop: bool) -> Value {
    let mut held = Map::new();
    let whole = gathered(registered_value(task, results), results);
    if let (true, Some((element, last))) = (is_loop, results.last()) {
        let last = registered_item(task, element.as_ref(), last.clone());
        held.insert("result".into(), last);
        held.insert("loop_result".into(), whole.clone());
    } else {
        held.insert("result".into(), whole.clone());
    }
    held.insert("polymorphic_result".into(), whole);
    Value::from(held)
}

/// `whole` as it is registered, with the warnings of every result.
fn gathered(whole: Value, results: &[(Option<Value>, TaskResult)]) -> Value {
    let Value::Object(map) = whole else {
        return whole;
    };
    let mut map = std::sync::Arc::unwrap_or_clone(map);
    let warnings: Vec<String> = results
        .iter()
        .filter_map(|(_, r)| r.0.get("warnings")?.as_array())
        .flat_map(|list| list.iter())
        .map(|warning| registered_warning(&warning_text(warning)).to_string())
        .collect();
    if !warnings.is_empty() {
        map.insert("warnings".into(), json!(warnings));
    }
    Value::from(map)
}

/// A warning's text as a result registers it: what follows the NUL of one shown as it is.
fn registered_warning(text: &str) -> &str {
    match text.strip_prefix(crate::render::RAW_WARNING) {
        Some(raw) => raw.split_once('\0').map_or(raw, |(_, kept)| kept),
        None => text,
    }
}

/// `template` as the value of the projection's name, placed where its expression was written.
fn written(projection: &Projection, template: String) -> Value {
    if let Some(origin) = &projection.origin {
        crate::template::note_written(&projection.name, &template, origin.clone());
    }
    Value::from(template)
}

/// The tags of a template written in a `register` mapping.
fn authored(projection: &Projection) -> TagTree {
    let at = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    TagTree::Leaf(intern(TagSet {
        trusted: true,
        origin: projection
            .origin
            .as_ref()
            .map(|o| origin_at(&o.path, at(o.line), at(o.col))),
        ..TagSet::default()
    }))
}

/// Whether `text` reads nothing but `_task` and the names registered beside it.
fn reads_the_task_alone(text: &str, task: &PlayTask, templar: &Templar) -> bool {
    templar.env().compile_expression(text).is_ok_and(|e| {
        e.undeclared_variables(false)
            .iter()
            .all(|read| read == TASK_KEY || task.register.names().any(|name| name == read))
    })
}

/// The warning of a mapping with template delimiters in it, which are kept as they are.
fn warn_delimiters(task: &PlayTask, results: &mut [(Option<Value>, TaskResult)]) {
    let holds = |p: &Projection| p.expression.as_str().is_some_and(Templar::is_template);
    if !task.register.projections().iter().any(holds) {
        return;
    }
    if let Some((_, last)) = results.last_mut()
        && let Value::Array(list) = last.0.entry("warnings".into()).or_insert_with(|| json!([]))
    {
        std::sync::Arc::make_mut(list).push(
            format!(
                "\"register\" is not templatable, but we found: {}, it will not be templated and will be used \"as is\".",
                python_repr(&task.register.to_value())
            )
            .into(),
        );
    }
}

/// The failure of one expression, as the block of the whole frames it.
fn sub_event(projection: &Projection, why: &str) -> String {
    let link = format!("Register projection '{}' failed.", projection.name);
    let mut result = TaskResult::default();
    let chain = json!([lead(&link), cause(why, projection.origin.as_ref(), None)]);
    result.0.insert(crate::render::CHAIN_KEY.into(), chain);
    let message = crate::render::concat_message(&link, why);
    result
        .0
        .insert(crate::render::ERROR_KEY.into(), message.into());
    text_of(&ErrorBlock::of(&result, None, false))
}

fn text_of(block: &ErrorBlock) -> String {
    let text = block_text(block);
    text.strip_prefix("[ERROR]: ").unwrap_or(&text).to_string()
}

/// The block a task prints when expressions of its `register` failed. The error the task had
/// itself follows; a loop has none of its own.
fn failure(
    task: &PlayTask,
    last: &TaskResult,
    failed: &[String],
    of: usize,
    is_loop: bool,
) -> String {
    let plural = if failed.len() == 1 { "" } else { "s" };
    let message = format!(
        "Task failed due to errors in {n} out of {of} register projections. ({n} sub-exception{plural})",
        n = failed.len()
    );
    let frames = frames(failed.iter().map(String::as_str));
    if is_loop || !last.failed() {
        return format!("{message}\n\n{frames}");
    }
    let own = ErrorBlock::of(last, task.origin.as_ref(), false);
    let text = text_of(&own);
    let chained = text
        .strip_prefix(&own.message)
        .and_then(|rest| rest.strip_prefix("\n\n"))
        .unwrap_or(&text);
    format!(
        "{message}: {}\n\n{message}\n\n{frames}\n\nThe original task error before register failed was:\n\n{chained}",
        own.message
    )
}

/// Each text in a `Sub-Event` frame, as `format_event_verbose_message` frames the errors an event
/// gathers.
pub(super) fn frames<'a>(texts: impl ExactSizeIterator<Item = &'a str>) -> String {
    use std::fmt::Write as _;
    let count = texts.len();
    let mut out = String::new();
    for (index, text) in texts.enumerate() {
        let _ = write!(out, "+--[ Sub-Event {} of {count} ]---\n| \n", index + 1);
        for line in text.lines() {
            let _ = writeln!(out, "| {line}");
        }
        out.push_str("| \n");
    }
    out.push_str("+--[ End Sub-Event ]---");
    out
}
