// SPDX-License-Identifier: GPL-3.0-or-later
//! `ansible_failed_task` and `ansible_failed_result`: what a `rescue` reads of the failure it took.

use crate::value::TaskResult;
use crate::value::{Map, Value, json};
use std::sync::Arc;
use volant_protocol::modules::short_name;

use crate::playbook::{Flag, PlayTask};

use super::interpreter::action_fqcn;

/// A condition, or one that is no expression as it was written.
fn written(condition: &str) -> Value {
    crate::playbook::broken_condition(condition)
        .map_or_else(|| json!(condition), |(value, _)| value)
}

/// `until`, `changed_when` or `failed_when`, each condition as [`written`] gives it.
fn conditions(list: &[String]) -> Value {
    Value::Array(list.iter().map(|c| written(c)).collect::<Vec<_>>().into())
}

/// `ansible_failed_task`: the task that failed, as a rescue reads it.
///
/// Measured on ansible-core 2.19.12: the dictionary holds one key per task keyword, `action`
/// holding the module's short name, plus six keys of the engine's own: `_resolved_action` (the
/// action's full name), `async_val`, `finalized` and `squashed` (both `true` by then),
/// `loop_with` (the `with_` lookup, or `null`) and `uuid`, which here names the task by where it
/// was written, the same for the whole run. The `_ansible_*` keys the reference adds to `args` on
/// its way to the module are not reproduced.
///
/// The keys come from the keyword table itself rather than from a list written here, so a
/// keyword added to the grammar appears in this dictionary too. Two families are left out
/// because the reference has already resolved them by the time it builds it: `local_action`,
/// which is folded into `action`, and the `with_*` lookups, which are folded into `loop`.
///
/// A keyword nobody wrote reads the reference's default: `become` is `false`, `become_method`
/// `sudo`, `connection` `ssh`, `poll` 15, `throttle` and `timeout` 0, the lists empty. An
/// unnamed task's `name` is empty. The reference validates the task it runs, and that copy is the
/// one a task with no loop hands over: its `delay` is a float and its `environment` holds each
/// layer rendered, `[{}]` when there is none. A loop hands over the task as written, so `delay`
/// and `environment` read as written there. `environment` is what the caller rendered for a task
/// with no loop; a `delay` written as a template is kept as written. A boolean keyword written as
/// a template reads as what the caller rendered it to, and as written when it did not render.
pub(in crate::executor) fn failed_task_value(task: &PlayTask, view: FailedView) -> Value {
    let loops = task.loop_items.is_some();
    let mut out = Map::new();
    let strings =
        |list: &[String]| Value::Array(list.iter().map(|s| json!(s)).collect::<Vec<_>>().into());
    let flag = |flag: &Option<Flag>| match flag {
        Some(Flag::Fixed(b)) => json!(b),
        Some(Flag::Template(t)) => json!(t),
        None => json!(false),
    };
    for kw in crate::keywords::TASK_KEYWORDS {
        if kw.name == "local_action" || kw.name.starts_with("with_") {
            continue;
        }
        // A boolean keyword that waits reads as rendered, or as written, `maybe` or a template.
        let waiting = task.deferred.text(kw.name).map(|raw| json!(raw));
        if let Some(value) = view.keywords.get(kw.name).cloned().or(waiting) {
            out.insert(kw.name.to_string(), value);
            continue;
        }
        let value = match kw.name {
            "action" => json!(short_name(&task.module)),
            "any_errors_fatal" => json!(task.any_errors_fatal.unwrap_or(false)),
            "args" => Value::from(task.args.clone()),
            "async" => json!(task.async_val),
            "become" => json!(task.r#become.unwrap_or(false)),
            "become_user" => json!(task.become_user),
            "become_method" => json!(task.connect.become_method.as_deref().unwrap_or("sudo")),
            "become_exe" => json!(task.connect.become_exe),
            "become_flags" => json!(task.connect.become_flags),
            "changed_when" => conditions(&task.changed_when),
            "check_mode" => flag(&task.check_mode),
            "collections" => json!(task.collections.clone().unwrap_or_default()),
            "connection" => json!(task.connect.connection.as_deref().unwrap_or("ssh")),
            "delay" => match (&task.delay, loops) {
                (None, true) => json!(5),
                (None, false) => json!(5.0),
                (Some(delay), true) => delay.clone(),
                (Some(delay), false) => as_float(delay),
            },
            "diff" => flag(&task.diff),
            "environment" if loops => Value::from(task.environment.clone()),
            "environment" if view.environment.is_empty() => json!([{}]),
            "environment" => Value::from(view.environment.clone()),
            "failed_when" => conditions(&task.failed_when),
            "ignore_errors" => match &task.ignore_errors {
                Some(Flag::Fixed(b)) => json!(b),
                Some(Flag::Template(t)) => json!(t),
                None => Value::Null,
            },
            "loop" => task.loop_items.clone().unwrap_or(Value::Null),
            "loop_control" => loop_control(task),
            "module_defaults" => Value::from(task.module_defaults.clone()),
            "name" if task.named => json!(task.name),
            "name" => json!(""),
            "no_log" => json!(task.censors()),
            "notify" if task.notify.is_empty() => Value::Null,
            "notify" => strings(&task.notify),
            "poll" => json!(task.poll.unwrap_or(15)),
            "port" => match &task.connect.port {
                Some(port) => port
                    .parse::<u16>()
                    .map_or_else(|_| json!(port), |n| json!(n)),
                None => Value::Null,
            },
            "register" => task.register.to_value(),
            "remote_user" => json!(task.connect.remote_user),
            "retries" => task.retries.clone().unwrap_or(Value::Null),
            "run_once" => json!(task.run_once),
            "tags" => strings(&task.tags),
            "throttle" => task.throttle.as_ref().map_or(json!(0), |t| t.value.clone()),
            "timeout" => json!(task.timeout.unwrap_or(0)),
            "until" => conditions(&task.until),
            "vars" => Value::from(task.vars.as_map().clone()),
            // A condition written as a YAML boolean stays one, as the reference keeps it.
            "when" => Value::Array(
                task.when
                    .iter()
                    .map(|w| match w.as_str() {
                        "True" => json!(true),
                        "False" => json!(false),
                        w => written(w),
                    })
                    .collect::<Vec<_>>()
                    .into(),
            ),
            _ => Value::Null,
        };
        out.insert(kw.name.to_string(), value);
    }
    let loop_with = match (&task.loop_with, task.with_items) {
        (Some(lookup), _) => json!(lookup),
        (None, true) => json!("items"),
        (None, false) => Value::Null,
    };
    out.insert("_resolved_action".into(), json!(action_fqcn(&task.module)));
    out.insert("async_val".into(), json!(task.async_val));
    out.insert("finalized".into(), json!(true));
    out.insert("loop_with".into(), loop_with);
    out.insert("squashed".into(), json!(true));
    out.insert("uuid".into(), json!(task_uuid(task, "task")));
    Value::from(out)
}

/// `loop_control` with every field the reference's object has, set or not.
fn loop_control(task: &PlayTask) -> Value {
    json!({
        "break_when": task.break_when,
        "extended": task.loop_extended.clone().unwrap_or(Value::Null),
        "extended_allitems": task.loop_allitems.clone().unwrap_or(json!(true)),
        "finalized": true,
        "index_var": task.index_var,
        "label": task.loop_label,
        "loop_var": task.loop_var,
        "pause": task.loop_pause.as_ref().map_or(json!(0.0), as_float),
        "squashed": false,
        "uuid": task_uuid(task, "loop_control"),
    })
}

/// A number as the float the reference's validation makes of it; anything else as it is.
fn as_float(value: &Value) -> Value {
    let number = match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    };
    number.map_or_else(|| value.clone(), |n| json!(n))
}

/// A uuid for one of the task's objects, the same wherever the run asks for it: the run's prefix,
/// then a number drawn from where the task was written and which object it is.
fn task_uuid(task: &PlayTask, object: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    task.origin
        .as_ref()
        .map(|o| (&o.path, o.line, o.col))
        .hash(&mut hasher);
    task.name.hash(&mut hasher);
    object.hash(&mut hasher);
    let n = hasher.finish() % 1_000_000_000_000;
    format!("{}-{n:012}", crate::render::uuid_prefix())
}

/// What the caller rendered of a failed task for its host: each `environment` layer, and each
/// boolean keyword written as a template, by name.
#[derive(Debug, Default)]
pub(in crate::executor) struct FailedView {
    pub(in crate::executor) environment: Vec<Value>,
    pub(in crate::executor) keywords: Map<String, Value>,
}

/// `ansible_failed_result`: the failed result as the reference's strategy holds it. Measured on
/// ansible-core 2.22.1: the keys a registered result holds, a module's `ansible_parsed` included,
/// and none of the `_ansible_` keys 2.19 kept there, on a loop's items as well.
pub(in crate::executor) fn failed_result_value(result: &TaskResult) -> Value {
    let items = result.0.get(crate::render::LOOP_RESULTS).cloned();
    let mut out = crate::executor::report::without_error(result).0;
    if let Some(Value::Array(items)) = items {
        let items = Arc::unwrap_or_clone(items)
            .into_iter()
            .map(|item| match item {
                Value::Object(map) => {
                    let item = TaskResult(Arc::unwrap_or_clone(map));
                    Value::from(crate::executor::report::without_error(&item).0)
                }
                other => other,
            })
            .collect::<Vec<_>>()
            .into();
        out.insert("results".into(), Value::Array(items));
    }
    Value::from(out)
}
