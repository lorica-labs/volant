// SPDX-License-Identifier: GPL-3.0-or-later

use std::sync::Arc;
use std::time::Duration;

use crate::value::TaskResult;
use crate::value::{Map, Value, json};
use tokio::sync::watch;
use volant_protocol::modules::{ASSERT, PAUSE};

use crate::executor::prepare::Item;
use crate::playbook::PlayTask;
use crate::preflight::PROMPT_REFUSED;
use crate::tags::TagTree;
use crate::template::{Templar, TemplateError};

use super::argspec::{mistyped, unchanged_failure, unsupported};
use super::output::python_falsy;
use super::retry::{PYTIME_OUT_OF_RANGE, conditional_error};

/// The list of conditions a `that` of one bare name reads, as the task's `vars` write it.
/// Measured on ansible-core 2.19.12, `that: '{{ thats }}'` with `thats: ['{{ 1 == 1 }}']`
/// evaluates the item as written, with the deprecation for its braces. A name from any other
/// layer is read rendered.
fn written_conditions(task: &PlayTask, that: &str) -> Option<Vec<Value>> {
    let name = that.trim().strip_prefix("{{")?.strip_suffix("}}")?.trim();
    if name.is_empty() || !name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric()) {
        return None;
    }
    let list = task.vars.get(name)?;
    let trusted = list.is_array() && strings_trusted(list, task.vars.tree(name));
    trusted.then(|| list.as_array().cloned()).flatten()
}

/// The deprecation of a `that` condition written as one template that renders to anything but
/// an expression, as for `when`: measured on ansible-core 2.19.12, the task registers it.
fn deprecate_one_template(task: &PlayTask, item: &Item, templar: &Templar, condition: &Value) {
    if let Value::String(text) = condition
        && crate::playbook::possibly_all_template(text.trim())
        && templar
            .render(text.trim(), &item.vars)
            .is_ok_and(|rendered| !rendered.is_string())
    {
        crate::playbook::deprecate_conditional_template(task.value_origins.get("that"));
    }
}

/// `assert`, measured on ansible-core 2.19.12: the conditions are evaluated in order, the first
/// false one is reported as the playbook wrote it, a string or a boolean, and an undefined name
/// fails the task the way any other conditional does.
///
/// `that` is read from the task as the playbook wrote it, never as `prepare` rendered it, and
/// each element goes through `Templar::condition`, the code `when` goes through: rendering it
/// first and evaluating the result would evaluate a value rather than the author's expression.
/// The one render is the reference's own: a `that` that is one template naming a list is that
/// list. A list a managed host wrote is data, so its strings are refused rather than compiled.
pub(super) fn assert_module(task: &PlayTask, item: &Item, templar: &Templar) -> TaskResult {
    // A `that` an argument splat gave is already rendered: its strings are conditions, as far as
    // its tags trust them.
    let splatted = task.args.get("that").is_none_or(Value::is_null);
    let Some(that) = (if splatted {
        item.args.get("that")
    } else {
        task.args.get("that")
    }) else {
        return unchanged_failure("missing required arguments: that");
    };
    let refused =
        message_refusal(item).or_else(|| unsupported(&task.module, &ASSERT, &["msg"], &item.args));
    if let Some(refused) = refused {
        return unchanged_failure(refused);
    }
    // Measured on ansible-core 2.19.12: a `that` written as nothing is an empty conditional.
    if that.is_null() {
        return super::retry::raised(
            "Task failed: Empty conditional expressions are not allowed.",
            Vec::new(),
        );
    }
    let conditions = match that {
        Value::String(_) | Value::Array(_) if splatted => {
            if !strings_trusted(that, item.args_tags.get("that")) {
                return untrusted_that();
            }
            match that {
                Value::Array(list) => Vec::clone(list),
                one => vec![one.clone()],
            }
        }
        Value::Array(list) => Vec::clone(list),
        Value::String(s) if Templar::is_template(s) => match written_conditions(task, s) {
            Some(list) => list,
            None => match templar.render_value_tagged(that, &item.vars) {
                Ok((rendered @ Value::Array(_), _, tree)) => {
                    if !strings_trusted(&rendered, tree.as_ref()) {
                        return untrusted_that();
                    }
                    let Value::Array(list) = rendered else {
                        unreachable!("matched as a list")
                    };
                    Arc::unwrap_or_clone(list)
                }
                _ => vec![that.clone()],
            },
        },
        one => vec![one.clone()],
    };
    let mut r = Map::new();
    r.insert("changed".into(), json!(false));
    // `quiet` is the one thing that argument does: measured on ansible-core 2.19.12.
    if item
        .args
        .get("quiet")
        .and_then(|v| volant_protocol::modules::arg_bool(&serde_json::Value::from(v)))
        != Some(true)
    {
        r.insert(crate::render::VERBOSE_ALWAYS.into(), json!(true));
    }
    let listed = task.args.get("that").is_some_and(Value::is_array);
    for (i, condition) in conditions.iter().enumerate() {
        // A YAML boolean reaches `condition` spelled the way `when` spells one.
        let text = match condition {
            Value::String(s) => s.to_string(),
            Value::Bool(b) => if *b { "True" } else { "False" }.to_string(),
            other => other.to_string(),
        };
        deprecate_one_template(task, item, templar, condition);
        crate::profile::count(crate::profile::Counter::RenderWhen, 1);
        match templar.condition(&text, &item.vars) {
            Err(e) => return condition_raised(task, &e, listed.then_some(i)),
            Ok(true) => {}
            Ok(false) => {
                let msg = item.args.get("msg").or_else(|| item.args.get("fail_msg"));
                r.insert("assertion".into(), condition.clone());
                r.insert("evaluated_to".into(), json!(false));
                r.insert("failed".into(), json!(true));
                r.insert(
                    "msg".into(),
                    msg.cloned().unwrap_or_else(|| json!("Assertion failed")),
                );
                return TaskResult(r);
            }
        }
    }
    r.insert(
        "msg".into(),
        item.args
            .get("success_msg")
            .cloned()
            .unwrap_or_else(|| json!("All assertions passed")),
    );
    TaskResult(r)
}

/// The refusal of a `fail_msg`, `msg` or `success_msg` that is neither text nor a list of texts,
/// measured on ansible-core 2.22.1. `msg` is another name of `fail_msg` and replaces it.
fn message_refusal(item: &Item) -> Option<String> {
    let text = |v: &Value| match v {
        Value::Array(list) => list.iter().all(Value::is_string),
        v => v.is_string(),
    };
    let fail = item.args.get("msg").or_else(|| item.args.get("fail_msg"));
    let success = item.args.get("success_msg");
    [("fail_msg", fail), ("success_msg", success)]
        .into_iter()
        .find_map(|(name, v)| {
            let why = "a string or list of strings is required";
            v.filter(|v| !text(v))
                .map(|v| mistyped(name, v, "str_or_list_of_str", why))
        })
}

/// Measured on ansible-core 2.19.12: a condition of `that` that cannot be evaluated is raised,
/// with a cause at the `that` value, the item of it when it is written as a list.
fn condition_raised(task: &PlayTask, err: &TemplateError, item: Option<usize>) -> TaskResult {
    let at = item.map_or_else(|| "args.that".to_string(), |i| format!("args.that.{i}"));
    super::retry::raised(
        &conditional_error(err),
        vec![super::retry::conditional_cause(
            err,
            task.value_origins.get(&at),
        )],
    )
}

/// What `int()` makes of a value, or the message Python raises.
fn python_int(value: &Value) -> Result<i64, String> {
    match value {
        Value::Bool(one) => Ok((*one).into()),
        Value::Number(n) => Ok(n.as_f64().map_or(i64::MAX, |f| f.trunc() as i64)),
        Value::String(s) => s.trim().parse().map_err(|_| {
            format!(
                "invalid literal for int() with base 10: {}",
                crate::playbook::python_repr(value)
            )
        }),
        _ => Err(format!(
            "int() argument must be a string, a bytes-like object or a real number, not '_AnsibleTagged{}'",
            if value.is_array() { "List" } else { "Dict" }
        )),
    }
}

/// How long a `pause` waits and in which unit it was asked, `None` for a prompt with no
/// duration, or the failure its arguments get.
fn pause_duration(module: &str, item: &Item) -> Result<Option<(i64, &'static str)>, TaskResult> {
    let (name, value, unit) = match (item.args.get("minutes"), item.args.get("seconds")) {
        (Some(_), Some(_)) => {
            return Err(unchanged_failure(
                "parameters are mutually exclusive: minutes|seconds",
            ));
        }
        (Some(v), None) => ("minutes", v, 60),
        (None, seconds) => ("seconds", seconds.unwrap_or(&Value::Null), 1),
    };
    let asked = match value {
        Value::Null => None,
        v => match python_int(v) {
            Ok(whole) => Some((whole.saturating_mul(unit), name)),
            Err(why) => return Err(unchanged_failure(mistyped(name, v, "int", &why))),
        },
    };
    if let Some(refusal) = unsupported(module, &PAUSE, &[], &item.args) {
        return Err(unchanged_failure(refusal));
    }
    // Python's clock counts nanoseconds in a signed 64-bit integer, and the reference fails a
    // pause it cannot hold rather than wait it out. Measured on ansible-core 2.19.12.
    if asked.is_some_and(|(seconds, _)| seconds > i64::MAX / 1_000_000_000) {
        return Err(TaskResult::failed_with(PYTIME_OUT_OF_RANGE));
    }
    Ok(asked)
}

/// What a `pause` with a duration prints on stdout before it waits, measured on ansible-core
/// 2.19.12: `Pausing for N seconds`, at least one, `(output is hidden)` behind it under `echo:
/// false`, and the interrupt keys, ending in `\r`, when it also has a `prompt`.
pub(in crate::executor) fn pause_lines(module: &str, item: &Item) -> Vec<String> {
    let Ok(Some((seconds, _))) = pause_duration(module, item) else {
        return Vec::new();
    };
    let echo = item
        .args
        .get("echo")
        .and_then(|v| volant_protocol::modules::arg_bool(&serde_json::Value::from(v)))
        .unwrap_or(true);
    let hidden = if echo { "" } else { " (output is hidden)" };
    let mut lines = vec![format!("Pausing for {} seconds{hidden}", seconds.max(1))];
    if item.args.get("prompt").is_some_and(|p| !python_falsy(p)) {
        lines.push("(ctrl+C then 'C' = continue early, ctrl+C then 'A' = abort)\r".to_string());
    }
    lines
}

/// `pause`, measured on ansible-core 2.19.12: a duration under one second waits one, `delta` is
/// the whole seconds waited, and `stdout` gives the time waited to two decimals, in minutes
/// unless `seconds` was the argument. A pause that asks for an answer, through `prompt` or by
/// having no duration at all, warns and goes on at once when standard input is not a terminal.
///
/// On a terminal a pause with no duration asks, as the reference does (`[name]`, the prompt,
/// the answer in `user_input`). One that has a duration and a `prompt` is refused: nothing here
/// waits for the answer and the time at once. `interactive` is passed in so that both sides of
/// that can be tested. `None` is the run's interruption, which ends the wait early.
pub(super) async fn pause(
    module: &str,
    name: &str,
    item: &Item,
    interactive: bool,
    stop: &mut watch::Receiver<bool>,
) -> Option<TaskResult> {
    let asked = match pause_duration(module, item) {
        Ok(asked) => asked,
        Err(refused) => return Some(refused),
    };
    if interactive && asked.is_some() && item.args.contains_key("prompt") {
        return Some(TaskResult::failed_with(PROMPT_REFUSED));
    }
    let echo = item
        .args
        .get("echo")
        .and_then(|v| volant_protocol::modules::arg_bool(&serde_json::Value::from(v)))
        .unwrap_or(true);
    let mut r = Map::new();
    let start = json!(utc_timestamp(' '));
    let began = std::time::Instant::now();
    let mut user_input = String::new();
    match asked {
        Some((seconds, _)) => {
            let wait = Duration::from_secs(seconds.max(1).unsigned_abs());
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = interrupted(stop) => return None,
            }
        }
        None if interactive => {
            let prompt = match item.args.get("prompt") {
                Some(p) if !python_falsy(p) => {
                    p.as_str().map_or_else(|| p.to_string(), str::to_string)
                }
                _ => "Press enter to continue, Ctrl+C to interrupt".to_string(),
            };
            let hidden = if echo { "" } else { " (output is hidden)" };
            let message = format!(
                "[{}]
{prompt}{hidden}:",
                name.trim()
            );
            let read =
                tokio::task::spawn_blocking(move || crate::prompt::at_terminal(&message, !echo));
            let answer = tokio::select! {
                answer = read => answer,
                () = interrupted(stop) => return None,
            };
            match answer {
                Ok(Ok(line)) => user_input = line,
                Ok(Err(e)) => return Some(TaskResult::failed_with(format!("{e:#}"))),
                Err(e) => return Some(TaskResult::failed_with(format!("reading the answer: {e}"))),
            }
        }
        None => {
            r.insert(
                "warnings".into(),
                json!(["Not waiting for response to prompt as stdin is not interactive"]),
            );
        }
    }
    let waited = began.elapsed();
    let unit = asked.map_or("minutes", |(_, unit)| unit);
    let shown = waited.as_secs_f64() / if unit == "minutes" { 60.0 } else { 1.0 };
    let shown = (shown * 100.0).round() / 100.0;
    // Python prints a whole float with one decimal, `1.0`, and any other the shortest way.
    let shown = if shown.fract() == 0.0 {
        format!("{shown:.1}")
    } else {
        shown.to_string()
    };
    r.insert("changed".into(), json!(false));
    r.insert("rc".into(), json!(0));
    r.insert("stderr".into(), json!(""));
    r.insert("stdout".into(), json!(format!("Paused for {shown} {unit}")));
    r.insert("start".into(), start);
    r.insert("stop".into(), json!(utc_timestamp(' ')));
    r.insert("delta".into(), json!(waited.as_secs()));
    r.insert("echo".into(), json!(echo));
    // An answer typed unseen is masked from here on, as the `pause` action registers it.
    if !echo {
        crate::secrets::register(&user_input);
    }
    r.insert("user_input".into(), json!(user_input));
    let mut result = TaskResult(r);
    super::output::add_output_lines(&mut result);
    Some(result)
}

/// Resolves when the run is interrupted, and never once nothing is left that could interrupt it.
pub(in crate::executor) async fn interrupted(stop: &mut watch::Receiver<bool>) {
    let gone = stop.wait_for(|stopped| *stopped).await.is_err();
    if gone {
        std::future::pending::<()>().await;
    }
}

/// Now, in the shape the reference's `pause` gives `start` and `stop`, the date and the time
/// joined by `sep`. UTC where the reference uses local time, as the agent's own timestamps are.
pub(crate) fn utc_timestamp(sep: char) -> String {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = since.as_secs() as i64;
    // Days since 1970-01-01 to a Gregorian date, Howard Hinnant's algorithm.
    let z = secs.div_euclid(86_400) + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let day = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}{sep}{:02}:{:02}:{:02}.{:06}",
        day / 3600,
        (day % 3600) / 60,
        day % 60,
        since.subsec_micros()
    )
}

/// Whether a `that`, one string or a list of them, is made of strings its tags trust.
fn strings_trusted(that: &Value, tree: Option<&TagTree>) -> bool {
    let trusted = |value: &Value, tree: Option<&TagTree>| {
        !value.is_string() || tree.is_some_and(|tree| crate::tags::is_trusted(tree.own()))
    };
    match that {
        Value::Array(list) => list
            .iter()
            .enumerate()
            .all(|(i, value)| trusted(value, tree.and_then(|tree| tree.index(i)))),
        one => trusted(one, tree),
    }
}

/// The failure of a `that` whose strings its tags do not trust.
fn untrusted_that() -> TaskResult {
    TaskResult::failed_with(conditional_error(&TemplateError(
        crate::template::UNTRUSTED.into(),
    )))
}
