// SPDX-License-Identifier: GPL-3.0-or-later
//! The boolean keywords a task writes as templates, rendered for one item.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::value::Value;

use crate::playbook::{Flag, PlayTask, python_repr};
use crate::template::{Templar, TemplateError};
use crate::vars::HostVars;

use super::item::undefined_name;

/// `ignore_errors` written as a template, rendered for one item and read the way the reference
/// reads a boolean keyword ([`strict_boolean`]). Measured on ansible-core 2.19.12, the reference
/// renders it when the task runs, and a value that is not a boolean fails the task with the
/// sentence the loader refuses a literal with.
fn ignore_errors_for(raw: &str, vars: &HostVars, templar: &Templar) -> Result<bool, TemplateError> {
    boolean_keyword("ignore_errors", raw, vars, templar)
}

/// The task's templated `ignore_errors` under `vars`, `None` without one. An `omit` leaves the
/// keyword unset, measured.
pub(super) fn ignored_by(
    task: &PlayTask,
    vars: &HostVars,
    templar: &Templar,
) -> Result<Option<bool>, TemplateError> {
    match &task.ignore_errors {
        Some(Flag::Template(raw)) if !omitted(raw, vars, templar) => {
            ignore_errors_for(raw, vars, templar).map(Some)
        }
        _ => Ok(None),
    }
}

/// What the task's templated `ignore_errors` says of `err`, raised before the task ran. Measured
/// on ansible-core 2.22.1: it covers arguments that do not render, which come after it, and
/// neither a `when` nor a loop that does not.
pub(super) fn ignored_after(
    task: &PlayTask,
    err: &TemplateError,
    vars: &HostVars,
    templar: &Templar,
) -> Option<bool> {
    let read = err.0.contains(super::FINALIZING);
    read.then(|| ignored_by(task, vars, templar).ok().flatten())?
}

/// A task's `check_mode` or `diff` for one item: a literal as written, a template rendered
/// against the item's variables, and nothing for an item a `when` left out.
pub(super) fn flag_for(
    key: &str,
    flag: Option<&Flag>,
    vars: &HostVars,
    templar: &Templar,
    skipped: bool,
) -> Result<Option<bool>, TemplateError> {
    match flag {
        Some(Flag::Fixed(b)) => Ok(Some(*b)),
        Some(Flag::Template(raw)) if omitted(raw, vars, templar) => Ok(Some(command_line(key))),
        Some(Flag::Template(raw)) if !skipped => boolean_keyword(key, raw, vars, templar).map(Some),
        _ => Ok(None),
    }
}

/// Whether a keyword's template renders to `omit`, which leaves the keyword to the layers around
/// the task: measured on ansible-core 2.19.12, `become: '{{ omit }}'` under a play's `become:
/// yes` escalates.
pub(super) fn omitted(raw: &str, vars: &HostVars, templar: &Templar) -> bool {
    templar
        .render(raw, vars)
        .is_ok_and(|v| v == crate::vars::omit_token())
}

/// A boolean keyword written as a template, rendered and read as ansible-core reads it.
pub(super) fn boolean_keyword(
    key: &str,
    raw: &str,
    vars: &HostVars,
    templar: &Templar,
) -> Result<bool, TemplateError> {
    let keyword =
        |detail: String| TemplateError(format!("Error processing keyword '{key}': {detail}"));
    let rendered = templar
        .render(raw, vars)
        .map_err(|e| keyword(undefined_name(raw, e.0)))?;
    strict_boolean(&rendered).ok_or_else(|| {
        keyword(format!(
            "The value {} could not be converted to 'bool'.",
            python_repr(&rendered)
        ))
    })
}

/// ansible-core's `boolean(value, strict=True)`, ported from
/// `ansible/module_utils/parsing/convert_bool.py` (2.19.12), which a boolean keyword is read
/// with: a real boolean; `1`, `1.0`, `0`, `0.0`; or one of `y yes on 1 true t` and
/// `n no off 0 false f`, trimmed and in any case. Anything else is not a boolean.
pub(in crate::executor) fn strict_boolean(value: &Value) -> Option<bool> {
    let word = match value {
        Value::Bool(b) => return Some(*b),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.trim().to_lowercase(),
        _ => return None,
    };
    match word.as_str() {
        "y" | "yes" | "on" | "1" | "1.0" | "true" | "t" => Some(true),
        "n" | "no" | "off" | "0" | "0.0" | "-0.0" | "false" | "f" => Some(false),
        _ => None,
    }
}

/// `--check` and `--diff` as the command line gave them, which a `check_mode` or a `diff` that
/// renders to `omit` falls back to: measured on ansible-core 2.19.12, `check_mode: '{{ omit }}'`
/// under `-C` runs in check mode whatever the play says.
static COMMAND_LINE: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];

/// Sets [`COMMAND_LINE`] once, before the first play.
pub(crate) fn command_line_modes(check: bool, diff: bool) {
    COMMAND_LINE[0].store(check, Ordering::Relaxed);
    COMMAND_LINE[1].store(diff, Ordering::Relaxed);
}

fn command_line(key: &str) -> bool {
    COMMAND_LINE[usize::from(key == "diff")].load(Ordering::Relaxed)
}

/// `ansible_python_module_rlimit_nofile` that does not render fails the task, as the reference's
/// module wrapper renders it: measured on ansible-core 2.19.12, `"{{ undefined_variable }}"`
/// fails it, and `"{{ omit }}"` leaves the limit alone.
pub(super) fn check_rlimit(vars: &HostVars, templar: &Templar) -> Result<(), TemplateError> {
    match crate::vars::host_setting(vars, "ansible_python_module_rlimit_nofile") {
        Some(Value::String(raw)) if Templar::is_template(raw) => {
            templar.render(raw, vars).map(drop)
        }
        _ => Ok(()),
    }
}
