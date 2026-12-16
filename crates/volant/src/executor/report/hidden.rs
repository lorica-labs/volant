// SPDX-License-Identifier: GPL-3.0-or-later
//! What `no_log` hides of a task no item of which has a say in.

use crate::playbook::PlayTask;
use crate::value::Value;

/// Whether the result of a whole loop is hidden. Measured on ansible-core 2.22.1: each item renders
/// its own `no_log` and the loop never does, so a template hides the loop's result whatever its
/// items rendered it to.
pub(in crate::executor) fn hides_whole(task: &PlayTask) -> bool {
    task.censors() || task.deferred.no_log.is_some()
}

/// `no_log` as the callbacks read it on a task that starts: the template as written, or the value.
/// Measured on ansible-core 2.22.1: a template is true for them, so the task's arguments stay out
/// of its banner whatever the template renders to.
pub(in crate::executor) fn no_log_as_read(task: &PlayTask) -> Value {
    match &task.deferred.no_log {
        Some(template) => Value::from(template.as_str()),
        None => task.censors().into(),
    }
}

/// The arguments as the task wrote them, `k=v` joined by `, `: `junit` names a task with them, and
/// `display_args_to_stdout` puts them in the banner. `None` when [`no_log_as_read`] is true.
pub(in crate::executor) fn written_args(task: &PlayTask) -> Option<String> {
    let written = |(key, value): (&String, &Value)| match value {
        Value::String(text) => format!("{key}={text}"),
        other => format!("{key}={}", crate::playbook::python_repr(other)),
    };
    let args = || task.args.iter().map(written).collect::<Vec<_>>();
    (!hides_whole(task)).then(|| args().join(", "))
}
