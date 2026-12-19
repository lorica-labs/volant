// SPDX-License-Identifier: GPL-3.0-or-later
//! The error markers and warnings of a `debug: var` whose value did not render.

use crate::value::TaskResult;
use crate::value::Value;
use std::sync::Arc;

use super::argspec::{action_name, int_argument, mistyped};
use crate::executor::prepare::Item;
use crate::playbook::PlayTask;
use crate::tags::TagTree;

/// Each string in a `debug: var` value that is a trusted template, left as written because it did
/// not render, written as the reference's `<< error N - ... >>` after the warning that places it at
/// the entry `key` it was written under. The warnings go into `warned`, which the result shows
/// and registers; a loop shows the same one once.
pub(super) fn mark_failed(
    value: &mut Value,
    tree: Option<&TagTree>,
    key: Option<&str>,
    render: &dyn Fn(&str) -> Result<Value, crate::template::TemplateError>,
    count: &mut usize,
    warned: &mut Vec<Value>,
) {
    let trusted = crate::template::holds_trusted_template(value, tree);
    match value {
        Value::String(text) if trusted => {
            if let Err(e) = render(text) {
                *count += 1;
                let at = key.and_then(|key| crate::template::written_at(key, text));
                let text = format!(
                    "Encountered 1 template error.
error {count} - {}",
                    e.0
                );
                warned.push(placed_warning(&text, at.as_ref()));
                *value = Value::from(format!("<< error {count} - {} >>", e.0));
            }
        }
        Value::Array(items) => Arc::make_mut(items)
            .iter_mut()
            .enumerate()
            .for_each(|(i, item)| {
                let tree = tree.and_then(|t| t.index(i));
                mark_failed(item, tree, None, render, count, warned);
            }),
        Value::Object(map) => Arc::make_mut(map).iter_mut().for_each(|(k, item)| {
            let tree = tree.and_then(|t| t.at(k));
            mark_failed(item, tree, Some(k), render, count, warned);
        }),
        _ => {}
    }
}

/// The failure of a vaulted value no secret opens, met rendering a template a `debug: var` value
/// holds. Measured on ansible-core 2.19.12: it fails the task, where any other failure there is
/// only marked ([`mark_failed`]).
pub(super) fn undecryptable_in(
    value: &Value,
    tree: Option<&TagTree>,
    render: &dyn Fn(&str) -> Result<Value, crate::template::TemplateError>,
) -> Option<crate::template::TemplateError> {
    match value {
        Value::String(text) if crate::template::holds_trusted_template(value, tree) => render(text)
            .err()
            .filter(|e| e.0.starts_with(crate::vault::UNDECRYPTABLE)),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .find_map(|(i, item)| undecryptable_in(item, tree.and_then(|t| t.index(i)), render)),
        Value::Object(map) => map
            .iter()
            .find_map(|(k, item)| undecryptable_in(item, tree.and_then(|t| t.at(k)), render)),
        _ => None,
    }
}

/// The reference's warning for the template errors a `debug: var` value holds, each sentence
/// numbered in order.
pub(super) fn encountered(said: &[String]) -> String {
    let lines: Vec<String> = (1..)
        .zip(said)
        .map(|(n, why)| format!("error {n} - {why}"))
        .collect();
    let errors = if said.len() == 1 { "error" } else { "errors" };
    format!(
        "Encountered {} template {errors}.\n{}",
        said.len(),
        lines.join("\n")
    )
}

/// What ansible-core 2.19.12 says of a `debug: var` whose value is the `omit` placeholder.
pub(super) const OMITTED: &str =
    "The result of the `var` expression could not be omitted; a placeholder was used instead.";

/// A warning shown at `origin` and registered as `text` alone, as the reference's `debug` does.
pub(super) fn placed_warning(text: &str, origin: Option<&crate::playbook::Origin>) -> Value {
    Value::from(crate::render::placed_warning(text, origin))
}

/// The failure of a `debug` whose arguments its argument spec refuses.
pub(super) fn debug_refusal(task: &PlayTask, item: &Item) -> Option<TaskResult> {
    // The argument spec says the first thing it finds wrong: a conflict, then a value of the
    // wrong type, then an argument the action does not have.
    let mut unknown: Vec<&str> = item
        .args
        .keys()
        .map(String::as_str)
        .filter(|key| !["msg", "var", "verbosity"].contains(key))
        .filter(|key| !key.starts_with("_ansible_") && !key.starts_with("_volant_"))
        .collect();
    unknown.sort_unstable();
    // The action refuses both before it looks at either, which is how a `module_defaults`
    // `msg` turns a task's own `var` into a failure.
    let mutually_exclusive = item.args.contains_key("msg") && item.args.contains_key("var");
    // Measured: `var` takes text alone, a number is refused.
    let not_text = item
        .args
        .get("var")
        .filter(|v| !v.is_null() && !v.is_string())
        .map(|v| {
            let why = format!(
                "'{}' is not a string and conversion is not allowed",
                crate::playbook::python_repr(v)
            );
            mistyped("var", v, "_check_type_str_no_conversion", &why)
        });
    let verbosity = item.args.get("verbosity");
    let wrong_type =
        not_text.or_else(|| verbosity.and_then(|v| int_argument("verbosity", v).err()));
    if !unknown.is_empty() || mutually_exclusive || wrong_type.is_some() {
        let msg = if mutually_exclusive {
            "parameters are mutually exclusive: msg|var".to_string()
        } else if let Some(wrong_type) = wrong_type {
            wrong_type
        } else {
            format!(
                "Unsupported parameters for ({}) module: {}. Supported parameters include: msg, var, verbosity.",
                action_name(
                    &task.module,
                    "ansible_collections.ansible.builtin.plugins.action.debug"
                ),
                unknown.join(", ")
            )
        };
        let msg = msg.as_str();
        let mut failed = TaskResult::failed_with(msg);
        failed.0.insert(
            crate::render::ERROR_KEY.into(),
            Value::from(crate::render::task_failed(msg)),
        );
        return Some(failed);
    }
    None
}

/// Whether `text` is a template holding one string literal and nothing else: measured on
/// ansible-core 2.19.12, what it renders to is not trusted, so a `debug: var` refuses it.
pub(super) fn literal_only(text: &str) -> bool {
    let inner = text
        .trim()
        .strip_prefix("{{")
        .and_then(|t| t.strip_suffix("}}"));
    let inner = inner.map(str::trim).unwrap_or_default();
    ['"', '\''].into_iter().any(|q| {
        inner.len() >= 2
            && inner.starts_with(q)
            && inner.ends_with(q)
            && !inner[1..inner.len() - 1].contains(q)
    })
}
