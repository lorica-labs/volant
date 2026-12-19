// SPDX-License-Identifier: GPL-3.0-or-later
//! What an item of a loop reads of the items before it: the name the task registers, `_task`, and
//! what they gave their host, facts and the variables of `register_host_variables`.
//!
//! Measured on ansible-core 2.19.12 and 2.22.1: each item's result is under the registered name
//! when the next item renders, its `when` included, and a variable built from that name renders
//! again. A task that reads neither keeps its items rendered at once.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::playbook::{Flag, PlayTask};
use crate::template::{TASK_KEY, Templar, holds_trusted_template};
use crate::value::{TaskResult, Value};
use crate::vars::HostVars;

use super::carry::{Carry, spells};
use super::fields::Fields;
use super::item::Item;

/// How the items of a task that reads the items before are prepared.
pub(in crate::executor) struct Previous {
    /// The variables built from a registered name, as the playbook wrote them.
    rebuilt: crate::tags::Tagged,
    /// Whether `_task` is read, which holds the result of every item before.
    whole: bool,
    /// Whether the task reads what an item before may have given: `ansible_facts`, or any
    /// variable for an action plugin that can register one, whose items run one at a time
    /// anyway. A `set_fact` or `include_vars` carries its facts its own way.
    given: bool,
}

impl Previous {
    /// `None` for a task whose items read nothing of one another. `merged` is the host's
    /// variables before they resolve each other.
    pub(super) fn of(task: &PlayTask, merged: &HostVars, templar: &Templar) -> Option<Arc<Self>> {
        task.loop_items.as_ref()?;
        let whole = conditions(task).any(|text| text.contains(TASK_KEY))
            || written(task).any(|value| strings(value).iter().any(|t| t.contains(TASK_KEY)));
        let names: Vec<&str> = task.register.names().collect();
        let mut scan = Scan {
            names: &names,
            merged,
            templar,
            seen: BTreeSet::new(),
        };
        let reads = !names.is_empty()
            && (conditions(task).any(|text| scan.reads(&braced(text)))
                || written(task).any(|value| scan.value(value))
                || flags(task).any(|text| scan.reads(text))
                || task.splats.iter().any(|(text, _, _)| scan.reads(text)));
        let own = [
            task.loop_var.as_str(),
            task.index_var.as_deref().unwrap_or_default(),
            "ansible_loop",
        ];
        let foreign = crate::action_plugins::foreign(&task.module);
        let reads_given = |text: &str| {
            text.contains("ansible_facts")
                || foreign && templar.may_read_via(text, &[], |name| !own.contains(&name))
        };
        let given = !super::carry::is_local(&task.module)
            && (conditions(task).any(|text| reads_given(&braced(text)))
                || written(task).any(|value| strings(value).into_iter().any(reads_given))
                || task.splats.iter().any(|(text, _, _)| reads_given(text)));
        (whole || reads || given).then(|| {
            // A name registered from `_task` renders over the items before too.
            let mut projected = task.register.projections().iter();
            let whole = whole
                || projected.any(|one| {
                    let text = one.expression.as_str();
                    text.is_some_and(|text| text.contains("loop_result"))
                });
            let rebuilt = Carry::built_from(&names, merged);
            Arc::new(Self {
                rebuilt,
                whole,
                given,
            })
        })
    }

    /// Lays over `vars` what the item reads of `before`, the results of the items in front of it.
    pub(in crate::executor) fn lay(
        &self,
        task: &PlayTask,
        vars: &mut HostVars,
        before: &[(Option<Value>, TaskResult)],
        templar: &Templar,
    ) {
        if !before.is_empty() {
            for (name, template) in &self.rebuilt {
                let tree = self.rebuilt.tree(name).cloned();
                vars.insert_tagged(name.clone(), template.clone(), tree);
            }
        }
        if self.given {
            for (_, result) in before {
                crate::executor::run::lay_given(vars, task, result, HostVars::returned_facts);
            }
        }
        crate::executor::run::lay_previous(vars, task, before, self.whole);
        vars.map = templar.resolve_vars(&*vars);
    }
}

/// The fields of an item that waits for the results it reads, its `when` included: the loop
/// renders them when it reaches the item.
pub(super) fn waiting() -> Fields {
    Fields {
        deferred: true,
        skipped: None,
        ..Fields::failed(TaskResult::default())
    }
}

/// Lays over item `ii` what it reads of `before`, the results of the items in front of it.
pub(in crate::executor) fn lay_before(
    task: &PlayTask,
    items: &mut [Item],
    ii: usize,
    before: &[(Option<Value>, TaskResult)],
    templar: &Templar,
) {
    if let Some(previous) = items[ii].previous.clone() {
        previous.lay(task, &mut items[ii].vars, before, templar);
    }
}

/// [`lay_before`] when the items in front of it left their results in `received`, or a
/// skip.
pub(in crate::executor) fn lay_received(
    task: &PlayTask,
    items: &mut [Item],
    ii: usize,
    received: &[Option<TaskResult>],
    templar: &Templar,
) {
    let Some(previous) = items[ii].previous.clone() else {
        return;
    };
    let from = if previous.whole || previous.given {
        0
    } else {
        ii.saturating_sub(1)
    };
    let before = results_of(&items[from..ii], &received[from..ii]);
    previous.lay(task, &mut items[ii].vars, &before, templar);
}

/// The result of each of `items` that has one, a skip included.
pub(in crate::executor) fn results_of(
    items: &[Item],
    received: &[Option<TaskResult>],
) -> Vec<(Option<Value>, TaskResult)> {
    items
        .iter()
        .zip(received)
        .filter_map(|(item, r)| {
            let result = item.skipped.as_ref().or(r.as_ref())?;
            Some((item.element.clone(), result.clone()))
        })
        .collect()
}

/// The conditions of the task, which may read `_task`.
fn conditions(task: &PlayTask) -> impl Iterator<Item = &String> {
    let judged = [&task.changed_when, &task.failed_when, &task.until];
    task.when.iter().chain(judged.into_iter().flatten())
}

/// The arguments and the environment of the task, as written.
fn written(task: &PlayTask) -> impl Iterator<Item = &Value> {
    task.args.values().chain(&task.environment)
}

/// The keywords rendered for each item.
fn flags(task: &PlayTask) -> impl Iterator<Item = &String> {
    let flags = [&task.ignore_errors, &task.check_mode, &task.diff];
    flags.into_iter().flatten().filter_map(|flag| match flag {
        Flag::Template(text) => Some(text),
        Flag::Fixed(_) => None,
    })
}

fn braced(condition: &str) -> String {
    if Templar::is_template(condition) {
        condition.to_string()
    } else {
        format!("{{{{ {condition} }}}}")
    }
}

/// The templates inside `value`.
fn strings(value: &Value) -> Vec<&str> {
    match value {
        Value::String(text) if Templar::is_template(text) => vec![text],
        Value::Array(items) => items.iter().flat_map(strings).collect(),
        Value::Object(map) => map.values().flat_map(strings).collect(),
        _ => Vec::new(),
    }
}

/// Follows the variables a template reads to one of `names`.
struct Scan<'a> {
    names: &'a [&'a str],
    merged: &'a HostVars,
    templar: &'a Templar,
    seen: BTreeSet<String>,
}

impl Scan<'_> {
    fn value(&mut self, value: &Value) -> bool {
        strings(value).into_iter().any(|text| self.reads(text))
    }

    fn reads(&mut self, text: &str) -> bool {
        if self.names.iter().any(|name| spells(text, name))
            && self.templar.may_read(text, self.names)
        {
            return true;
        }
        let map = &self.merged.map;
        text.split(|c: char| c != '_' && !c.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty())
            .any(|word| {
                let Some(value) = map.get(word) else {
                    return false;
                };
                self.seen.insert(word.to_string())
                    && holds_trusted_template(value, map.tree(word))
                    && self.value(value)
            })
    }
}
