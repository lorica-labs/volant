// SPDX-License-Identifier: GPL-3.0-or-later
//! The dates a controller-side result holds. ansible-core keeps them typed in the result, which a
//! `register` and the facts read, and a callback writes each as its ISO text. Here the result
//! holds the text, and what it stands for under a key of its own.

use volant_protocol::modules::short_name;

use crate::playbook::PlayTask;
use crate::value::{Map, TaskResult, Value};

/// The values of a result that hold a date, typed, by the key they stand under: a `_volant_` key,
/// taken off before anything shows the result and never read from a host's.
const TYPED_KEY: &str = "_volant_typed";

/// What `run`, a controller-side module, answers, with its dates as text and the values that held
/// one kept aside. The expression of a `debug: var` is evaluated there, so its dates are kept.
pub(super) fn answered(task: &PlayTask, run: impl FnOnce() -> TaskResult) -> TaskResult {
    let mut result = if short_name(&task.module) == "debug" {
        crate::template::keeping_dates(run)
    } else {
        run()
    };
    let mut typed = Map::new();
    for (key, value) in &mut result.0 {
        if holds_date(value) {
            let text = crate::template::dates_as_text(value);
            typed.insert(key.clone(), std::mem::replace(value, text));
        }
    }
    if !typed.is_empty() {
        result.0.insert(TYPED_KEY.into(), Value::from(typed));
    }
    result
}

/// The facts `result` sets, their dates typed.
pub(super) fn facts(result: &TaskResult) -> Option<&Map<String, Value>> {
    let typed = result.0.get(TYPED_KEY).and_then(|t| t.get("ansible_facts"));
    typed.or(result.0.get("ansible_facts"))?.as_object()
}

/// Puts the typed values back in a result about to be registered.
pub(in crate::executor) fn restore(result: &mut TaskResult) {
    let Some(Value::Object(typed)) = result.0.shift_remove(TYPED_KEY) else {
        return;
    };
    for (key, value) in typed.iter() {
        if let Some(shown) = result.0.get_mut(key) {
            *shown = value.clone();
        }
    }
}

/// Whether `value` is or holds a date, as the wrapper it loads as.
pub(super) fn holds_date(value: &Value) -> bool {
    match value {
        Value::String(text) => crate::yaml::date_text(text).is_some(),
        Value::Array(items) => items.iter().any(holds_date),
        Value::Object(map) => map.values().any(holds_date),
        _ => false,
    }
}
