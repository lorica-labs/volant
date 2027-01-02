// SPDX-License-Identifier: GPL-3.0-or-later
//! An item's `loop_control.label`: rendered, and the warning it leaves on a result.

use crate::value::TaskResult;
use crate::value::Value;

use crate::playbook::PlayTask;
use crate::template::{Templar, TemplateError};
use crate::vars::HostVars;

use super::display;
use super::item::Item;
use super::play_context::for_action;

/// The `(item=...)` label of one item, rendered over what its action reads and, when its
/// `loop_control.label` fails to render, the warning its result carries instead. Measured on
/// ansible-core 2.22.1: the label falls back to the item, `[WARNING]: Failed to template
/// loop_control label: ...` points at the label, the item's registered result holds the warning,
/// and the loop goes on.
pub(super) fn label_for(
    task: &PlayTask,
    element: Option<&Value>,
    vars: &HostVars,
    templar: &Templar,
) -> (Option<String>, Option<String>) {
    match (element, &task.loop_label) {
        (None, _) => (None, None),
        (Some(el), None) => (Some(display(el)), None),
        // Rendered once the item ran, by `label_after`.
        (Some(el), Some(template)) if reads_register(task, template, templar) => {
            (Some(display(el)), None)
        }
        (Some(el), Some(template)) => {
            match rendered_label(task, template, &for_action(vars), templar) {
                Ok(label) => (Some(shown(&label, el)), None),
                Err(e) => (Some(display(el)), Some(not_templated(&e))),
            }
        }
    }
}

fn rendered_label(
    task: &PlayTask,
    template: &str,
    vars: &HostVars,
    templar: &Templar,
) -> Result<Value, TemplateError> {
    crate::template::placed(task.value_origins.get("loop_control.label"), || {
        templar.render(template, vars)
    })
}

/// A rendered label as the line shows it. Measured on ansible-core 2.22.1: one that renders to
/// null shows the item.
fn shown(label: &Value, element: &Value) -> String {
    display(if label.is_null() { element } else { label })
}

/// The warning of a label that failed to render, without its origin.
fn not_templated(err: &TemplateError) -> String {
    format!("Failed to template loop_control label: {}", err.0)
}

/// Whether `template`, a `loop_control.label`, reads a name the task registers, or `_task`.
fn reads_register(task: &PlayTask, template: &str, templar: &Templar) -> bool {
    templar.env().template_from_str(template).is_ok_and(|t| {
        let reads = t.undeclared_variables(false);
        reads.contains(crate::template::TASK_KEY)
            || task.register.names().any(|name| reads.contains(name))
    })
}

/// The label of an item that ran, as `item.label` holds it unless the label reads the name the
/// task registers. Then it is rendered now, with that name bound to the item's own result, and a
/// label that fails warns on the result. Measured on ansible-core 2.19.12: `label: "{{ r.stdout
/// }}"` with `register: r` shows each item's own output.
pub(in crate::executor) fn label_after(
    task: &PlayTask,
    item: &Item,
    result: &mut TaskResult,
    templar: &Templar,
) -> Option<String> {
    let (Some(element), Some(template)) = (&item.element, &task.loop_label) else {
        return item.label.clone();
    };
    if !reads_register(task, template, templar) {
        return item.label.clone();
    }
    let mut vars = item.action_vars().clone();
    crate::executor::run::lay_registered(&mut vars, task, Some(element), result, None);
    match rendered_label(task, template, &vars, templar) {
        Ok(label) => Some(shown(&label, element)),
        Err(e) => {
            label_warned(task, &not_templated(&e), result);
            Some(display(element))
        }
    }
}

/// `result` with the warning of a label that did not render: shown at the label, registered
/// without the place.
pub(in crate::executor) fn label_warned(task: &PlayTask, message: &str, result: &mut TaskResult) {
    let place = task
        .value_origins
        .get("loop_control.label")
        .map(|at| {
            let place = if crate::render::says_redacted(message) {
                crate::render::redacted_context(at)
            } else {
                crate::render::source_context(at)
            };
            format!("\n{place}\n")
        })
        .unwrap_or_default();
    let raw = crate::render::RAW_WARNING;
    let warning = format!("{raw}[WARNING]: {message}{place}\n\0{message}");
    if let Value::Array(list) = result
        .0
        .entry("warnings".into())
        .or_insert_with(|| Value::Array(std::sync::Arc::default()))
    {
        std::sync::Arc::make_mut(list).push(warning.into());
    }
}

/// An item that runs nothing reports its label's warning over its result now.
pub(super) fn settle_label(task: &PlayTask, item: &mut Item) {
    if let Some(result) = item.skipped.as_mut()
        && let Some(message) = item.label_error.take()
    {
        label_warned(task, &message, result);
    }
}
