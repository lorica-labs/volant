// SPDX-License-Identifier: GPL-3.0-or-later
//! The keys a loop gives each item's result.

use crate::playbook::PlayTask;
use crate::value::Value;

/// The keys the reference adds to a loop item's result: the item under the loop's variable name,
/// and that name under `ansible_loop_var`.
pub(in crate::executor) fn item_keys(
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
