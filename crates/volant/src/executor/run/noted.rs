// SPDX-License-Identifier: GPL-3.0-or-later
//! The deprecations the run printed while it rendered or judged an item, which ansible-core
//! registers in the item's result.

use crate::value::{Map, TaskResult, Value};

/// The key a result keeps them under until it is registered, apart from the `deprecations` a
/// module sent, which are still to be shown.
const NOTED_KEY: &str = "_volant_noted_deprecations";

/// The result `run` gives, with the deprecations printed on the way.
pub(super) fn noting(run: impl FnOnce() -> TaskResult) -> TaskResult {
    let (mut result, said) = crate::playbook::shown_by(run);
    note(&mut result, said);
    result
}

/// Adds `said` to what `result` keeps.
pub(super) fn note(result: &mut TaskResult, mut said: Vec<Value>) {
    if said.is_empty() {
        return;
    }
    if let Some(Value::Array(before)) = result.0.shift_remove(NOTED_KEY) {
        said.splice(0..0, before.iter().cloned());
    }
    result.0.insert(NOTED_KEY.into(), said.into());
}

/// Puts `said`, raised while the item was rendered, ahead of what `result` keeps.
pub(in crate::executor) fn note_ahead(result: &mut TaskResult, said: &[Value]) {
    if said.is_empty() {
        return;
    }
    let after = result.0.shift_remove(NOTED_KEY);
    note(result, said.to_vec());
    if let Some(Value::Array(after)) = after {
        note(result, Vec::clone(&after));
    }
}

/// The deprecations a result registers: the ones kept, then its own.
pub(super) fn deprecations_of(result: &Map<String, Value>) -> impl Iterator<Item = &Value> {
    [NOTED_KEY, "deprecations"]
        .into_iter()
        .filter_map(|key| result.get(key)?.as_array())
        .flat_map(|list| list.iter())
}

/// Moves the deprecations kept into the result's own.
pub(in crate::executor) fn register_noted(result: &mut TaskResult) {
    if result.0.contains_key(NOTED_KEY) {
        let all: Vec<Value> = deprecations_of(&result.0).cloned().collect();
        result.0.shift_remove(NOTED_KEY);
        result.0.insert("deprecations".into(), all.into());
    }
}
