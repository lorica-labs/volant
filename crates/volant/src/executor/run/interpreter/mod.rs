// SPDX-License-Identifier: GPL-3.0-or-later

use crate::value::TaskResult;
use crate::value::{Map, Value, json};
use std::sync::Arc;
use volant_protocol::modules::{resolved_name, short_name};
use volant_protocol::{BatchOutcome, StagedFile, Task};

use crate::executor::prepare::Item;
use crate::playbook::PlayTask;
use crate::python::{ModulePayload, Union};
use crate::vars::HostVars;

use super::argspec::refusal;
use super::plugin::{protocol_task, with_modes};

mod fallback;

pub(in crate::executor) use fallback::{Fallback, Found, fallback};

/// One step's items, as the tasks to send and the results of those that cannot be sent at all.
///
/// The results go in here rather than at the call site so that they cannot be dropped there: an
/// item that cannot travel and reports nothing leaves the driver with no result for it, and a
/// step with no results at all is a step the run reports **no line for** - it finishes `ok`,
/// counts nothing, and says nothing about a task that never ran. That is this project's worst
/// failure, and this function is where it is kept shut.
pub(in crate::executor) fn step_tasks(
    task: &PlayTask,
    items: &[Item],
    python: &Result<Option<(&ModulePayload, &str)>, TaskResult>,
    results: &mut [Option<TaskResult>],
) -> Vec<(usize, Task)> {
    let mut out = Vec::new();
    let refused = refusal(task);
    for (ii, item) in items.iter().enumerate() {
        // A skipped item already has its result and never had a task.
        if item.skipped.is_some() {
            continue;
        }
        match (&refused, python) {
            (Some(failure), _) | (None, Err(failure)) => results[ii] = Some(failure.clone()),
            (None, Ok(python)) => out.push((ii, protocol_task(task, item, *python))),
        }
    }
    out
}

/// The task one item sends, when it sends one: see [`step_tasks`].
pub(in crate::executor) fn step_task(
    task: &PlayTask,
    item: &Item,
    python: &Result<Option<(&ModulePayload, &str)>, TaskResult>,
    result: &mut Option<TaskResult>,
) -> Option<Task> {
    let one = std::slice::from_mut(result);
    step_tasks(task, std::slice::from_ref(item), python, one)
        .pop()
        .map(|(_, built)| built)
}

/// The name the reference gives a task's action in its messages: a builtin by its resolved
/// FQCN, a collection's by the name the task wrote.
pub(in crate::executor) fn action_fqcn(module: &str) -> String {
    if crate::python::is_resolved_name(module) {
        module.to_string()
    } else {
        format!("ansible.builtin.{}", resolved_name(module))
    }
}

/// The variables of the host a task's module actually runs on: the delegate's when the task has
/// one, the task's own host's otherwise.
///
/// One expression, used for the connection and for the interpreter both, because they have to be
/// the same host: a link opened to the delegate and an interpreter read off the delegating host
/// runs a module on one machine under the Python of another, which is a failure only a path that
/// does not exist on both would show.
pub(in crate::executor) fn running_host_vars<'a>(
    delegate: Option<&'a (String, HostVars)>,
    items: &'a [Item],
) -> &'a HostVars {
    delegate.map_or(&items[0].vars, |(_, vars)| vars)
}

/// The interpreter a playbook asked for, if it asked one of them: `ansible_python_interpreter`
/// off the variables of the host the module will run on.
///
/// Four values are not interpreters at all. `auto`, `auto_legacy`, `auto_silent` and
/// `auto_legacy_silent` are ansible-core's way of **asking for discovery** - `auto` is its own
/// default and `auto_silent` is the usual way an inventory silences the discovery warning - so
/// they mean nobody named an interpreter and the agent's list governs. Sent as paths they would
/// fail every Python task of the group that set one, at rc 127, naming `auto_silent` as a file.
///
/// A blank value is unset too, the way a blank `ansible_remote_tmp` already is: a playbook
/// writing `"{{ py_override | default('') }}"` asked for nothing, and an empty path would have
/// the host trying to start nothing and naming nothing when it failed. So is one that rendered to
/// `omit`, which the reference reads as the setting's default.
pub(in crate::executor) fn requested_interpreter<V: crate::vars::HostSettings + ?Sized>(
    vars: &V,
) -> Option<String> {
    interpreter_setting(vars)
        .map(|asked| asked.trim().to_string())
        .filter(|asked| {
            !asked.is_empty()
                && asked != crate::vars::omit_token()
                && !matches!(
                    asked.as_str(),
                    "auto" | "auto_legacy" | "auto_silent" | "auto_legacy_silent"
                )
        })
}

/// `INTERPRETER_PYTHON` for a host, read the way the reference reads the setting with the host's
/// variables: its `ansible_python_interpreter` when it has one, else `interpreter_python` from
/// the configuration. A value that is not text names nothing.
fn interpreter_setting<V: crate::vars::HostSettings + ?Sized>(vars: &V) -> Option<String> {
    match crate::vars::host_setting(vars, "ansible_python_interpreter") {
        Some(value) => value.as_str().map(str::to_string),
        None => crate::config::interpreter_python(),
    }
}

/// The fact the reference adds to the first result that discovered a host's interpreter.
pub(in crate::executor) const DISCOVERED_INTERPRETER: &str = "discovered_interpreter_python";

/// What the warning on screen ends with; the copy a task registers stops before it.
pub(in crate::executor) const DISCOVERY_HELP: &str = "See https://docs.ansible.com/ansible-core/2.19/reference_appendices/interpreter_discovery.html for more information.";

/// Whether the reference discovers the interpreter this task's module runs under, once nobody
/// named one. Measured on ansible-core 2.19.12: every module sent to a host does, but not `raw`
/// and `script` (they hand a line or a file to the shell) and not `fetch`, `reboot` and
/// `wait_for_connection`, whose result is not a module's. `add_host`, `group_by` and
/// `set_stats` send no module at all. A connection the helper `owned` leaves discovery to
/// ansible-core there, which finds no interpreter to look for on a Windows host and prints nothing.
pub(in crate::executor) fn discovers_interpreter<V: crate::vars::HostSettings + ?Sized>(
    task: &PlayTask,
    vars: &V,
    owned: bool,
) -> bool {
    !owned
        && !matches!(
            short_name(&task.module),
            "raw"
                | "script"
                | "fetch"
                | "reboot"
                | "wait_for_connection"
                | "add_host"
                | "group_by"
                | "set_stats"
        )
        && requested_interpreter(vars).is_none()
}

/// Whether the host asked for discovery without the warning, `auto_silent` or
/// `auto_legacy_silent`.
pub(in crate::executor) fn silent_discovery<V: crate::vars::HostSettings + ?Sized>(
    vars: &V,
) -> bool {
    interpreter_setting(vars)
        .is_some_and(|asked| matches!(asked.trim(), "auto_silent" | "auto_legacy_silent"))
}

/// Whether a task on `host` discovers its interpreter now: the fact is not in the store yet. The
/// reference gives the implicit `localhost` the controller's own Python as its interpreter, so
/// nothing is discovered there.
pub(in crate::executor) fn discovery_due(
    store: &std::sync::Mutex<crate::vars::VarStore>,
    host: &str,
) -> bool {
    let vars = store.lock().expect("vars lock");
    !vars.is_implicit_localhost(host)
        && !vars.all_gathered(&[host.to_string()], DISCOVERED_INTERPRETER)
}

/// Puts the discovered interpreter in the result's `ansible_facts`, where the reference returns
/// it and where [`super::record::record_facts`] makes it the host's own fact.
///
/// A result the executor raised itself (an `until` it could not evaluate) carries none: the
/// reference's holds the message and `changed: false` alone.
pub(in crate::executor) fn stamp_discovery(result: &mut TaskResult, interpreter: &str) {
    if unsent(result) || result.0.contains_key(super::retry::RAISED_KEY) {
        return;
    }
    let end = result.0.shift_remove_full(volant_protocol::MODULE_END);
    if !result.0.contains_key("ansible_facts") {
        let at = end.map_or(result.0.len(), |(i, ..)| i);
        result
            .0
            .shift_insert(at, "ansible_facts".into(), Value::from(Map::new()));
    }
    if let Some(Value::Object(facts)) = result.0.get_mut("ansible_facts") {
        Arc::make_mut(facts).insert(DISCOVERED_INTERPRETER.into(), json!(interpreter));
    }
}

/// Marks the result of a task that failed before any module was sent to the host, such as a
/// source missing on the controller: the reference's holds `changed: false` and the message, and
/// the host's interpreter was never looked for. Dropped with the other `_volant_` keys.
const UNSENT_KEY: &str = "_volant_unsent";

pub(in crate::executor) fn mark_unsent(result: &mut TaskResult) {
    result
        .0
        .entry("changed".into())
        .or_insert(Value::Bool(false));
    result.0.insert(UNSENT_KEY.into(), Value::Bool(true));
}

/// Whether [`mark_unsent`] marked the result.
pub(in crate::executor) fn unsent(result: &TaskResult) -> bool {
    result.0.contains_key(UNSENT_KEY)
}

/// The deprecation ansible-core's discovery raises for `auto_legacy` and `auto_legacy_silent`,
/// after its warning: measured on ansible-core 2.19.12, worded with the mode asked for, kept in
/// `result` as a registered result holds it, and returned as the lines that show it.
pub(in crate::executor) fn legacy_discovery<V: crate::vars::HostSettings + ?Sized>(
    result: &mut TaskResult,
    vars: &V,
) -> Vec<String> {
    let Some(mode) = interpreter_setting(vars)
        .map(|mode| mode.trim().to_string())
        .filter(|mode| mode.starts_with("auto_legacy"))
    else {
        return Vec::new();
    };
    let deprecation = json!({
        "collection_name": "ansible.builtin",
        "deprecator": {"resolved_name": "ansible.builtin", "type": null},
        "msg": format!("The '{mode}' option for 'INTERPRETER_PYTHON' now has the same effect as 'auto'."),
        "version": "2.21",
    });
    let shown = TaskResult(Map::from_iter([(
        "deprecations".to_string(),
        Value::from(vec![deprecation.clone()]),
    )]));
    match result.0.get_mut("deprecations") {
        Some(Value::Array(list)) => Arc::make_mut(list).push(deprecation),
        _ => {
            result
                .0
                .insert("deprecations".into(), Value::from(vec![deprecation]));
        }
    }
    super::deprecation::deprecation_warnings(&shown)
}

/// The warning for an interpreter found rather than named, as a task registers it.
pub(in crate::executor) fn discovery_warning(host: &str, interpreter: &str) -> String {
    format!(
        "Host '{host}' is using the discovered Python interpreter at '{interpreter}', but future installation of another Python interpreter could cause a different interpreter to be discovered."
    )
}

/// What `ansible_python_interpreter` holds for a step: the interpreter it names, or the failure
/// of a template that did not render.
pub(in crate::executor) type Asked = Result<String, TaskResult>;

/// [`requested_interpreter`], with a template still in the value read as what it is: the setting
/// has no value, and the template's failure is the task's, placed where the template was written.
/// Run as written it would be the name of a file, not an interpreter.
pub(in crate::executor) fn asked_interpreter(
    vars: &HostVars,
    templar: &crate::template::Templar,
) -> Option<Asked> {
    let named = requested_interpreter(vars)?;
    if !crate::template::Templar::is_stored_template(&named) {
        return Some(Ok(named));
    }
    let detail = templar.render(&named, vars).err().map_or_else(
        || crate::template::UNDEFINED.to_string(),
        |failure| failure.0,
    );
    let message = crate::executor::prepare::undefined_name(&named, detail);
    let at = crate::template::inner_origin(&message)
        .flatten()
        .or_else(|| crate::template::written_at("ansible_python_interpreter", &named));
    let mut failed = TaskResult::failed_with(format!("Task failed: {message}"));
    failed.0.insert("changed".into(), json!(false));
    failed.0.insert(
        crate::render::CHAIN_KEY.into(),
        json!([crate::render::cause(&message, at.as_ref(), None)]),
    );
    Some(Err(failed))
}

/// The Python interpreter a host runs a module under, or the failure its tasks report instead.
///
/// `ansible_python_interpreter` is the playbook's own choice and is used exactly as written,
/// whether or not the agent found it. The list the agent reports is the **auto-discovery** list -
/// the eight names the reference looks for on `PATH` - so it governs the choice nobody made and
/// nothing else. Reading it as an allow-list would refuse `/opt/python3.12/bin/python`, a real
/// interpreter the agent never probes for and the reference runs without comment.
///
/// An explicit interpreter that turns out not to be there is the host's to discover, by trying to
/// start it: measured on ansible-core 2.19.12, `ansible_python_interpreter=/nonexistent` is a task
/// failure at rc 127 carrying `The module interpreter '/nonexistent' was not found.` - a failure
/// of the task, notably not an `UNREACHABLE`, and one that needs the host to produce it.
pub(in crate::executor) fn chosen_interpreter(
    asked: Option<&Asked>,
    reported: &[String],
) -> Result<String, TaskResult> {
    match asked {
        Some(asked) => asked.clone(),
        // Worded as what it is. The controller uploads the agent it shipped with, so an agent
        // that predates the interpreter list reports none exactly as a host with no Python does,
        // and a sentence claiming the host has no Python would send the operator looking in the
        // wrong place.
        None => reported.first().cloned().ok_or_else(|| {
            TaskResult::failed_with(
                "the agent on this host reported no python interpreter, so this controller has nothing to run a module under",
            )
        }),
    }
}

/// What one step's tasks travel with: its payload under the interpreter chosen for this host, or
/// the failure they report instead of being sent.
///
/// A step with no payload travels as it always did. A step with one, on a host whose interpreter
/// could not be chosen, fails on that - per task, so a `rescue:` or an `ignore_errors` still
/// does its work. A payload with no interpreter chosen at all is a controller bug and says so
/// rather than sending a payload the agent cannot run.
pub(in crate::executor) fn python_for<'a>(
    module: &str,
    payload: Option<&'a ModulePayload>,
    interpreter: Option<&'a Result<String, TaskResult>>,
) -> Result<Option<(&'a ModulePayload, &'a str)>, TaskResult> {
    let Some(payload) = payload else {
        // A module that runs through the payload path, on a task that carries none, is a module
        // nothing could have named when the run built its blob: a dynamic include reads the file
        // it names while the play runs. Refused by name rather than sent as if it were native,
        // which the agent would answer with an unknown module and the operator would read as a
        // typo.
        if crate::python::is_python_module(module) {
            return Err(no_payload(module));
        }
        return Ok(None);
    };
    match interpreter {
        Some(Ok(path)) => Ok(Some((payload, path.as_str()))),
        Some(Err(failure)) => Err(failure.clone()),
        None => Err(TaskResult::failed_with(format!(
            "the module payload {} was built for this task with no interpreter chosen for the host",
            payload.blob
        ))),
    }
}

/// What a task reports for a Python module the run's union does not hold.
fn no_payload(module: &str) -> TaskResult {
    TaskResult::failed_with(format!(
        "module '{module}' needs a python payload, and this run built none for it: only the modules the compiled plays named are in the blob"
    ))
}

/// One sub-task of an action plugin, as the agent is asked to run it, or the failure the item
/// reports instead of sending it.
///
/// The module is the plugin's choice and its payload is the union's entry for it, under the
/// interpreter chosen for the host the link goes to, exactly as for a Python task the playbook
/// wrote. `ignore_errors`, `timeout` and `environment` are the item's.
///
/// A module the union does not hold fails by name, and is never sent as if it were native: every
/// module a plugin can pick is in the union by construction (`python::reach::modules_to_build`),
/// so reaching that arm is a controller bug, and `service` is a name the agent would take for a
/// module it runs itself. The agent's own `command`, `raw` and `shell` are the exception, sent
/// with no payload as a playbook's would be: `reboot` runs its commands through `raw`.
pub(super) fn sub_task(
    task: &PlayTask,
    item: &Item,
    sub: &crate::action_plugins::Sub,
    union: Option<&Union>,
    interpreters: &[String],
    asked: Option<&Asked>,
) -> Result<Task, TaskResult> {
    if volant_protocol::modules::native(sub.module).is_some() {
        return Ok(Task {
            module: sub.module.to_string(),
            // A command a plugin runs is the connection's, which check mode never reaches: the
            // reference's `_low_level_execute_command` makes its temporary directory and removes
            // it in check mode too.
            args: {
                // The agent's own modules know neither of these, which are for Python.
                let mut args = sub.args.clone();
                args.swap_remove("_ansible_module_name");
                args.swap_remove("_ansible_tracebacks_for");
                if sub.module == "raw" {
                    crate::value::to_wire(&args)
                } else {
                    crate::value::to_wire(&with_modes(task, item, args))
                }
            },
            job: sub_job(task, item, sub),
            ..protocol_task(task, item, None)
        });
    }
    let Some(payload) = union.and_then(|union| union.payload(sub.module)) else {
        return Err(no_payload(sub.module));
    };
    let interpreter = chosen_interpreter(asked, interpreters)?;
    Ok(Task {
        only_if: None,
        module: sub.module.to_string(),
        args: crate::value::to_wire(&with_modes(task, item, sub.args.clone())),
        ignore_errors: item.ignore_errors.unwrap_or_else(|| task.ignores_errors())
            || task.loop_items.is_some(),
        timeout: task.timeout,
        environment: item.environment.clone(),
        payload: Some(payload.under(&interpreter)),
        // Named only: the bytes go up just before the batch, and [`files_staged`] refuses the
        // task unless they went up for it.
        files: sub
            .files
            .iter()
            .map(|(arg, blob)| StagedFile {
                arg: arg.clone(),
                blob: blob.hash.clone(),
            })
            .collect(),
        force_python: payload.force_python,
        job: sub_job(task, item, sub),
    })
}

/// The job a sub-task runs as under the task's `async`: the module an action plugin that
/// supports `async` picks and runs, never the `setup` it asks for first or a command of its own.
/// A bridged plugin names its job itself, through `wrap_async`, so its commands and temporary
/// directory run as they are.
fn sub_job(
    task: &PlayTask,
    item: &Item,
    sub: &crate::action_plugins::Sub,
) -> Option<volant_protocol::AsyncJob> {
    use crate::action_plugins::Kind;
    let runs_as_job = task.async_val > 0
        && sub.module != "setup"
        && matches!(
            crate::action_plugins::kind(&task.module),
            Some(Kind::Dnf | Kind::Package | Kind::Service)
        );
    runs_as_job.then(|| volant_protocol::AsyncJob {
        limit: task.async_val,
        dir: super::async_job::async_dir(&item.vars),
        check_mode: false,
    })
}

/// A plugin's result that ansible-core shaped as an unreachable host (`unreachable: true` and not
/// failed: a connection failure the plugin did not catch) ends the item with no result, as a link
/// that went away does, so the driver reports the host unreachable. The written plugins' own
/// Moves what the helper's `Display` said into `displays` when `result` ends its host
/// unreachable, which [`unreachable_ending`] turns into no result to carry it: the caller shows it.
pub(in crate::executor::run) fn take_unreachable_display(
    result: &mut TaskResult,
    displays: &mut Vec<Value>,
) {
    if result.0.get("unreachable") == Some(&Value::Bool(true))
        && !result.failed()
        && let Some(Value::Array(events)) = result.0.shift_remove("_volant_display")
    {
        displays.extend(Arc::unwrap_or_clone(events));
    }
}

/// `gone` results are failed ones and stay results.
pub(super) fn unreachable_ending(
    result: TaskResult,
) -> Result<TaskResult, Result<BatchOutcome, String>> {
    if result.0.get("unreachable") != Some(&Value::Bool(true)) || result.failed() {
        return Ok(result);
    }
    let msg = result
        .0
        .get("msg")
        .and_then(Value::as_str)
        .unwrap_or("the plugin reported the host unreachable");
    // The chain an exception the helper caught came with, behind the task's own error.
    let mut chained = msg.to_string();
    if let Some(links) = result
        .0
        .get(crate::executor::run::output::CAUSE_KEY)
        .and_then(crate::executor::run::output::verbose_segments)
        .filter(|links| links.len() > 1)
    {
        chained.push_str(crate::executor::coordinator::reason::CAUSED);
        chained.push_str(&links[1..].join("\0"));
    }
    if result.0.get("_volant_returned") == Some(&Value::Bool(true)) {
        return Err(Err(format!(
            "{}{chained}",
            crate::executor::coordinator::reason::RETURNED
        )));
    }
    Err(Err(chained))
}
