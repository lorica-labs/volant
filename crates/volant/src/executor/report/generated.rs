// SPDX-License-Identifier: GPL-3.0-or-later
//! The source the reference quotes for a task it generated itself.

use crate::playbook::PlayTask;

/// What the reference quotes under `Origin: <unknown>` for the argument check it puts in front of
/// a role: the task it built (`Role._create_validation_task`), as Python prints a dict, shortened
/// to 120 characters. Measured on ansible-core 2.19.12. `None` for any other task.
pub(super) fn generated_source(task: &PlayTask) -> Option<String> {
    if volant_protocol::modules::short_name(&task.module) != "validate_argument_spec" {
        return None;
    }
    let context = task.args.get("validate_args_context")?;
    let ds = crate::value::json!({
        "action": "ansible.builtin.validate_argument_spec",
        "args": {
            "argument_spec": task.args.get("argument_spec")?,
            "provided_arguments": task.args.get("provided_arguments")?,
            "validate_args_context": {
                "type": context.get("type")?,
                "name": context.get("name")?,
                "argument_spec_name": context.get("argument_spec_name")?,
                "path": context.get("path")?,
            },
        },
        "name": task.name,
        "tags": ["always"],
    });
    Some(crate::render::shorten(
        &crate::playbook::python_repr(&ds),
        120,
    ))
}
