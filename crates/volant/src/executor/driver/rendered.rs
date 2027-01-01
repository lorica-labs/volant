// SPDX-License-Identifier: GPL-3.0-or-later
//! The steps of a batch as one host runs them, with the keywords written as templates rendered.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Mutex;

use crate::value::TaskResult;
use crate::value::Value;
use tokio::sync::mpsc;

use crate::compile::{Compiled, Step, StepKind};
use crate::playbook::Flag;
use crate::template::{Templar, TemplateError};
use crate::vars::VarStore;

use super::super::coordinator::{Event, Progress};
use super::super::prepare::{
    Item, PlayPlan, Prepared, hide_after_failure, resolve, warn_of_skipped,
};

/// The steps of the batch in hand whose keywords were rendered for this host, by position. A
/// step with nothing to render is not in it.
pub(super) type Rendered = HashMap<usize, Step>;

/// The `meta` actions whose `when` the reference does not read: it warns that the task does not
/// support one and runs the action all the same.
pub(super) const NO_WHEN: [&str; 3] = ["noop", "refresh_inventory", "reset_connection"];

/// `step` as it is prepared: a `NO_WHEN` action loses its `when`, since the reference never
/// reads it, so a condition that cannot be evaluated must not fail the host either.
pub(super) fn read_as(step: &Step) -> Cow<'_, Step> {
    if step.kind != StepKind::Meta || !NO_WHEN.contains(&crate::compile::meta_action(&step.task)) {
        return Cow::Borrowed(step);
    }
    let mut copy = step.clone();
    copy.task.when.clear();
    Cow::Owned(copy)
}

/// The step at `index` as this host runs it: the copy its templated keywords were rendered into
/// when there is one, the compiled step otherwise.
pub(super) fn step_at<'a>(c: &'a Compiled, rendered: &'a Rendered, index: usize) -> &'a Step {
    rendered.get(&index).unwrap_or(&c.steps[index])
}

/// Renders the templated keywords of `step` for this host, once the task's own `when` has held
/// for it, and keeps the copy that holds what they rendered to in `rendered`. What the reference
/// prints before the task goes to `tx`. A value that is not what its keyword needs turns the
/// preparation into the failure of the task for this host, the way an argument that does not
/// render does.
pub(super) async fn render_keywords(
    step: &Step,
    index: usize,
    host: &str,
    prepared: Result<Prepared, TemplateError>,
    rendered: &mut Rendered,
    (plan, live, store): (&PlayPlan, &Progress, &Mutex<VarStore>),
    (templar, tx): (&Templar, &mpsc::Sender<Event>),
) -> Result<Prepared, TemplateError> {
    let ignores = matches!(step.task.ignore_errors, Some(Flag::Template(_)));
    if !step.task.deferred.any() && !(ignores && prepared.is_err()) {
        return prepared;
    }
    rendered.remove(&index);
    let mut warnings = Vec::new();
    let ready = match &prepared {
        Ok(ready) => ready,
        Err(err) => {
            // The task failed before its keywords could be read. Its `no_log` still applies.
            if let Some(copy) = hide_after_failure(
                (step, Some(err)),
                host,
                plan,
                live,
                templar,
                store,
                &mut warnings,
            ) {
                rendered.insert(index, *copy);
            }
            say(warnings, host, index, tx).await;
            return prepared;
        }
    };
    warn_of_skipped(&step.task, ready.items(), templar, &mut warnings);
    if matches!(ready, Prepared::Skipped(_)) {
        say(warnings, host, index, tx).await;
        return prepared;
    }
    let items: Vec<_> = ready
        .items()
        .iter()
        .filter(|i| i.skipped.is_none())
        .map(|i| &i.vars)
        .collect();
    let resolution = resolve(step, &items, templar);
    warnings.extend(resolution.warnings);
    if let Some(copy) = resolution.step {
        rendered.insert(index, *copy);
    } else if items.is_empty()
        // Every item failed before its keywords could be read: their `no_log` still applies,
        // measured on ansible-core 2.19.12 for a loop whose arguments do not render.
        && let Some(copy) =
            hide_after_failure((step, None), host, plan, live, templar, store, &mut warnings)
    {
        rendered.insert(index, *copy);
    }
    say(warnings, host, index, tx).await;
    match resolution.error {
        Some(err) => Err(err),
        None => prepared,
    }
}

/// Puts each of `warnings` on the coordinator's queue.
async fn say(warnings: Vec<String>, host: &str, index: usize, tx: &mpsc::Sender<Event>) {
    for message in warnings {
        let _ = tx
            .send(Event::Warning {
                host: host.to_string(),
                index,
                message,
                censored: false,
            })
            .await;
    }
}

/// `step` with the module its `action:` template renders to for this host, as the reference
/// resolves the action when the task runs: `action: "{{ module_to_run }} msg=hi"`. `None` when
/// the statement named its module outright, or when the template does not render to a name, which
/// leaves the task to fail on the word it wrote.
pub(super) fn with_module(
    step: &Step,
    host: &str,
    plan: &PlayPlan,
    live: &Progress,
    templar: &Templar,
    store: &Mutex<VarStore>,
) -> Option<Step> {
    let (template, _) = step.task.deferred.module.as_ref()?;
    let playbook_dir = store
        .lock()
        .expect("vars lock")
        .playbook_dir()
        .to_path_buf();
    let vars = super::super::prepare::host_vars(
        host,
        plan,
        &step.task.vars,
        step.role,
        step.include_params.as_deref(),
        live,
        templar,
        store,
        &step.origin,
        &playbook_dir,
    );
    let name = templar.render(template, &vars).ok()?;
    let name = name.as_str().map(str::trim).filter(|n| !n.is_empty())?;
    let task = crate::playbook::with_module(&step.task, name).ok()?;
    Some(Step {
        task,
        ..step.clone()
    })
}

/// Whether `task` ends the batch it joins. `held` says the batch itself makes it end: it retries,
/// runs an action plugin or keeps to a `throttle`.
///
/// A looping task ends the batch because its items travel with `ignore_errors` set, so the agent
/// runs all of them the way Ansible does. Only `report_task` may decide the task failed, from the
/// aggregate, and nothing behind it in the same batch is allowed to run before it has.
///
/// A task that writes facts ends it as well: every task behind it in the batch is rendered now,
/// before those facts exist, and one that reads them would run with nothing or with the values
/// from before.
pub(super) fn ends_batch(
    task: &crate::playbook::PlayTask,
    held: bool,
    strategy: super::super::prepare::Strategy,
) -> bool {
    held || task.register.is_some()
        || super::boundaries::writes_facts(task)
        || task.loop_items.is_some()
        || !task.changed_when.is_empty()
        || !task.failed_when.is_empty()
        || task.ignores_unreachable()
        || super::super::debugger::may_open(task, super::super::debugger::by_default(strategy))
}

/// What `ansible_failed_task` shows of the task at `step` that the reference renders for `host`
/// first, as its validated copy of a task with no loop holds it: each `environment` layer, and
/// each boolean keyword written as a template, by name (measured, `run_once: "{{ 'may' ~ 'be'
/// }}"` reads `maybe`). What does not render stays as written. A loop hands over the task as
/// written. Both hold the full name of the connection plugin, measured on ansible-core 2.22.1.
pub(super) fn failed_view(
    (step, host, plan, live): (&Step, &str, &PlayPlan, &Progress),
    defaults: &crate::transport::ConnectionDefaults,
    templar: &Templar,
    store: &Mutex<VarStore>,
) -> crate::executor::run::FailedView {
    let task = &step.task;
    let mut view = crate::executor::run::FailedView::default();
    let flags = [
        ("check_mode", &task.check_mode),
        ("diff", &task.diff),
        ("ignore_errors", &task.ignore_errors),
    ];
    let templates: Vec<(&'static str, &str)> = crate::playbook::BOOLEAN_KEYWORDS
        .iter()
        .filter_map(|key| Some((*key, task.deferred.text(key)?)))
        .chain(flags.into_iter().filter_map(|(key, flag)| match flag {
            Some(Flag::Template(raw)) => Some((key, raw.as_str())),
            _ => None,
        }))
        .collect();
    let playbook_dir = store
        .lock()
        .expect("vars lock")
        .playbook_dir()
        .to_path_buf();
    let vars = super::super::prepare::host_vars(
        host,
        plan,
        &task.vars,
        step.role,
        step.include_params.as_deref(),
        live,
        templar,
        store,
        &step.origin,
        &playbook_dir,
    );
    let connection = crate::vars::host_setting(&vars, "ansible_connection")
        .and_then(Value::as_str)
        .or(task.connect.connection.as_deref())
        .or(defaults.connection.as_deref())
        .unwrap_or("ssh");
    view.keywords.insert(
        "connection".into(),
        defaults.names.full_name(connection).into(),
    );
    if task.loop_items.is_some() {
        return view;
    }
    view.environment = task
        .environment
        .iter()
        .map(|layer| {
            templar
                .render_value(layer, &vars)
                .unwrap_or_else(|_| layer.clone())
        })
        .collect();
    for (key, raw) in templates {
        if let Ok(mut value) = templar.render(raw, &vars) {
            // Measured on ansible-core 2.22.1: these two read an invalid value as false.
            if matches!(key, "ignore_errors" | "ignore_unreachable")
                && crate::executor::play_checks::as_bool_value(&value).is_none()
            {
                value = Value::Bool(false);
            }
            view.keywords.insert(key.to_string(), value);
        }
    }
    view
}

/// What a task whose `when` left every item out reports, from [`skipped_results`].
pub(super) struct Skipped {
    pub results: Vec<(Option<Value>, TaskResult)>,
    pub labels: Vec<Option<String>>,
}

/// The results of a task whose `when` left every item out: the result a `break_when` decided for
/// an item, or its skip. Measured on ansible-core 2.19.12: a skipped item's result holds the
/// `index_var` value and, in an `extended` loop, `ansible_loop`, as a run item's does.
pub(super) fn skipped_results(
    task: &crate::playbook::PlayTask,
    items: &[Item],
    decided: Vec<Option<TaskResult>>,
    templar: &Templar,
) -> Skipped {
    let labels = items.iter().map(|i| i.label.clone()).collect();
    let mut results = items
        .iter()
        .zip(decided)
        .map(|(item, r)| {
            let mut r = r.or_else(|| item.skipped.clone()).unwrap_or_default();
            crate::executor::report::loop_keys(task, item, &mut r, templar);
            (item.element.clone(), r)
        })
        .collect();
    crate::executor::run::settle(task, items, &mut results, templar);
    Skipped { results, labels }
}
