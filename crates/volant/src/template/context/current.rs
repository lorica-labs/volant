// SPDX-License-Identifier: GPL-3.0-or-later
//! `_task`: what ansible-core 2.21 and later give an expression to read of the task that runs.

use std::sync::Arc;

use minijinja::value::{Enumerator, Object};

use crate::template::{TASK_KEY, TASK_UNAVAILABLE};
use crate::value::Value;

/// `CurrentTask` of ansible-core 2.22.1. It holds the `_task` a conditional or a `register`
/// expression was given, and nothing anywhere else, where its properties are unavailable.
#[derive(Debug)]
pub(in crate::template) struct CurrentTask(Option<Value>);

impl CurrentTask {
    pub(super) fn value(held: Option<&Value>) -> minijinja::Value {
        minijinja::Value::from_object(CurrentTask(held.cloned()))
    }

    /// What reading the attribute `key` that is not there says, measured on ansible-core 2.22.1.
    pub(in crate::template) fn no_attribute(&self, key: &str) -> String {
        let why = match key {
            "result" | "loop_result" | "polymorphic_result" if self.0.is_none() => {
                "No task result has been recorded."
            }
            "loop_result" => self
                .0
                .as_ref()
                .and_then(|held| held.get(TASK_UNAVAILABLE)?.as_str())
                .unwrap_or("The current task is not a loop."),
            _ => return format!("object of type 'CurrentTask' has no attribute '{key}'"),
        };
        format!("The {TASK_KEY}.{key} property is unavailable: {why}")
    }
}

impl Object for CurrentTask {
    fn get_value(self: &Arc<Self>, key: &minijinja::Value) -> Option<minijinja::Value> {
        let key = key.as_str().filter(|key| !key.starts_with("__volant_"))?;
        let held = self.0.as_ref()?.get(key)?;
        Some(super::super::bigint::to_template(held))
    }

    fn enumerate(self: &Arc<Self>) -> Enumerator {
        Enumerator::NonEnumerable
    }
}
