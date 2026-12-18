// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::value::TaskResult;
use crate::value::{Value, json};
use volant_protocol::modules::short_name;

use crate::executor::prepare::Item;
use crate::playbook::PlayTask;
use crate::template::Templar;
use crate::vars::VarStore;

use super::judge::task_fails;
use super::local::set_fact_data;
use super::register::registered_value;

/// The hosts a step's registered variable and facts are written for: every live host of the
/// batch when one of them runs the step for all of them, and the step's own host otherwise.
///
/// Measured on ansible-core 2.19.12: a `run_once` task's `register` and its `set_fact` are both
/// readable on every host of the batch, not only on the one that ran it.
/// Writes a task's `register` name for every host the task writes for.
///
/// **The one place a task's result becomes a variable**, and it writes untrusted whatever the
/// module was: native, controller-side, or a Python module whose payload the agent ran. A
/// result is a managed host's own words, so a template inside one is text and never a template
/// again - the rule the trust model rests on since the unconditional "a `set_fact` is data"
/// rule was dropped, which leaves nothing under a site that writes a result the other way.
///
/// A task with no `register` writes nothing, which is why the check lives here rather than at
/// each caller: a caller that forgets it writes nothing instead of writing under an empty name.
///
/// `warnings` are the ones [`super::register::take_warnings`] took off the results. Measured on ansible-core
/// 2.19.12 with a module calling `module.warn`: the registered result keeps them in `warnings`,
/// and a loop's keeps every item's there, in item order, with none left on the items
/// (`TaskExecutor._run_loop` gathers them, `_execute` puts back what its warning context
/// captured). A `pause` with no terminal to ask at registers its warning too.
pub(in crate::executor) fn record_registered(
    vars: &mut VarStore,
    task: &PlayTask,
    targets: &[String],
    results: &[(Option<Value>, TaskResult)],
    warnings: &[String],
) {
    let Some(reg) = &task.register else {
        return;
    };
    let mut value = registered_value(task, results);
    let tree = super::register::registered_tree(task, results);
    // The reference registers a module's result without its `invocation` (`_process_pending_results`
    // deletes the top-level key, and only that one: a loop's items keep theirs), so a playbook
    // reading `r.invocation` fails there. `-vvv` still shows it, from the result itself.
    if let Value::Object(map) = &mut value {
        Arc::make_mut(map).shift_remove("invocation");
        // A deprecation's text is only shown: the result keeps it in `deprecations`. A shown
        // text with a NUL in it registers what follows the NUL.
        let warnings: Vec<&str> = warnings
            .iter()
            .filter_map(|w| match w.strip_prefix(crate::render::RAW_WARNING) {
                Some(raw) => raw.split_once('\0').map(|(_, kept)| kept),
                None => Some(w.as_str()),
            })
            .collect();
        if !warnings.is_empty() {
            Arc::make_mut(map).insert("warnings".into(), json!(warnings));
        }
    }
    let tree = super::register::with_masks(&value, tree);
    for target in targets {
        vars.set_registered(target, reg, value.clone(), tree.clone());
    }
}

/// Registers the result of a task that failed before it ran, its arguments or its `when` not
/// rendered, and hands it back. Measured on ansible-core 2.19.12: the failed result is registered
/// all the same, with `changed` and the summary of the exception the display leaves out, so a
/// later task under `ignore_errors` reads it.
pub(in crate::executor) fn record_unrun(
    store: &std::sync::Mutex<VarStore>,
    task: &PlayTask,
    host: &str,
    result: TaskResult,
) -> TaskResult {
    let mut registered = result.clone();
    registered
        .0
        .entry("changed".into())
        .or_insert(Value::Bool(false));
    registered
        .0
        .insert("exception".into(), Value::from("(traceback unavailable)"));
    record_registered(
        &mut store.lock().expect("vars lock"),
        task,
        &[host.to_string()],
        &[(None, registered)],
        &[],
    );
    result
}

/// Writes the `ansible_facts` of a batch's results for every host the batch writes for.
///
/// **The one place a result's facts become variables**, beside [`record_registered`] and for the
/// same reason: a second road in is a road that writes them the trusted way. It is asked of every
/// remote result and not of `setup` alone, because that is where the facts are - `package_facts`,
/// `getent` and a module returning `ansible_facts` of its own all answer in the same field.
///
/// Not asked of a controller-side result. `set_fact` and `include_vars` write their own facts as
/// they run, and they alone know which of them a host wrote and which the playbook did: rewriting
/// them here would give an author's `set_fact` a managed host's trust and lose the one distinction
/// `run_local` exists to keep.
///
/// Returns the restricted names [`VarStore::gather_facts`] took out and has not warned about
/// yet in this run, for the caller to warn about.
///
/// A task that failed writes nothing, as in the reference, which records facts only for a task
/// that did not fail, `ignore_errors` or not. `results` have been through `failed_when`, and a
/// loop is judged whole: one failed item fails the task.
pub(in crate::executor) fn record_facts(
    vars: &mut VarStore,
    targets: &[String],
    results: &[(Option<Value>, TaskResult)],
) -> Vec<String> {
    let mut removed = Vec::new();
    if task_fails(results) {
        return removed;
    }
    for (_, result) in results {
        let Some(facts) = result.0.get("ansible_facts").and_then(Value::as_object) else {
            continue;
        };
        let own = fact_host(result);
        for target in own.as_ref().map_or(targets, std::slice::from_ref) {
            removed.extend(vars.gather_facts(target, facts));
        }
    }
    removed
}

/// The key a result carries the host its facts go to under, when that is the delegate of its own
/// item under `delegate_facts` rather than the task's: see `report::mark_item`.
pub(in crate::executor) const FACT_HOST_KEY: &str = "_volant_fact_host";

fn fact_host(result: &TaskResult) -> Option<String> {
    result
        .0
        .get(FACT_HOST_KEY)
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// The key `set_stats` answers under: not a host setting, so not read through `host_setting`.
const STATS_KEY: &str = "ansible_stats";

/// Marks an `add_host` or `group_by` result `changed` when it would change the inventory, before
/// its conditions are judged. Measured on ansible-core 2.19.12: `changed_when: r.changed` on
/// `add_host` holds for a new host and not for one already there, and `changed_when` keeps the
/// last word.
pub(super) fn foresee_inventory(
    result: &mut TaskResult,
    task: &PlayTask,
    item: &Item,
    store: &std::sync::Mutex<VarStore>,
) {
    let names = |value: Option<&Value>| -> Vec<String> {
        value
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect()
    };
    if let Some(refused) = empty_name(short_name(&task.module), result) {
        *result = TaskResult::failed_with(refused);
        return;
    }
    say_inventory_change(short_name(&task.module), result);
    let store = store.lock().expect("vars lock");
    let changed = match short_name(&task.module) {
        "add_host" => {
            let Some(added) = result.0.get("add_host").and_then(Value::as_object) else {
                return;
            };
            let Some(name) = added.get("host_name").and_then(Value::as_str) else {
                return;
            };
            let vars = added.get("host_vars").and_then(Value::as_object).cloned();
            store.adds_host(name, &names(added.get("groups")), &vars.unwrap_or_default())
        }
        "group_by" => {
            let (Some(group), Some(host)) = (
                result.0.get("add_group").and_then(Value::as_str),
                item.vars.get("inventory_hostname").and_then(Value::as_str),
            ) else {
                return;
            };
            store.adds_to_group(host, group, &names(result.0.get("parent_groups")))
        }
        _ => return,
    };
    result.0.insert("changed".into(), Value::Bool(changed));
}

/// Why `add_host` or `group_by` asked for a host or a group with no name. The reference stops the
/// whole run on it; here the task fails.
fn empty_name(kind: &str, result: &TaskResult) -> Option<&'static str> {
    const GROUP: &str = "Invalid empty/false group name provided: ";
    let holds_empty = |value: Option<&Value>| {
        value
            .and_then(Value::as_array)
            .is_some_and(|names| names.iter().any(|n| n.as_str() == Some("")))
    };
    match kind {
        "add_host" => {
            let added = result.0.get("add_host")?.as_object()?;
            if added.get("host_name")?.as_str() == Some("") {
                return Some("Invalid empty host name provided: ");
            }
            holds_empty(added.get("groups")).then_some(GROUP)
        }
        "group_by" => {
            let empty = result.0.get("add_group")?.as_str() == Some("");
            (empty || holds_empty(result.0.get("parent_groups"))).then_some(GROUP)
        }
        _ => None,
    }
}

/// The lines the reference's inventory writes for the change: at `-vv` the host `add_host`
/// creates, and a warning for a group name with a character no variable name can hold.
fn say_inventory_change(kind: &str, result: &mut TaskResult) {
    let (host, groups): (Option<&str>, Vec<&Value>) = match kind {
        "add_host" => {
            let added = result.0.get("add_host").and_then(Value::as_object);
            let groups = added.and_then(|a| a.get("groups")?.as_array());
            (
                added.and_then(|a| a.get("host_name")?.as_str()),
                groups.into_iter().flatten().collect(),
            )
        }
        "group_by" => {
            let parents = result.0.get("parent_groups").and_then(Value::as_array);
            let group = result.0.get("add_group");
            (
                None,
                group
                    .into_iter()
                    .chain(parents.into_iter().flatten())
                    .collect(),
            )
        }
        _ => return,
    };
    let invalid = |name: &Value| {
        name.as_str()
            .is_some_and(|n| n.chars().any(|c| !(c.is_ascii_alphanumeric() || c == '_')))
    };
    let warned = groups.into_iter().any(invalid)
        && std::env::var("ANSIBLE_TRANSFORM_INVALID_GROUP_CHARS").map_or(true, |m| m == "never");
    let line = host.map(|h| {
        crate::value::json!({"text": format!("creating host via 'add_host': hostname={h}"), "level": 2})
    });
    if warned {
        append(
            result,
            "warnings",
            Value::from(
                "Invalid characters were found in group names but not replaced, use -vvvv to see details",
            ),
        );
    }
    if let Some(line) = line {
        append(result, "_volant_display", line);
    }
}

/// `value` at the end of the list `result` holds under `key`.
fn append(result: &mut TaskResult, key: &str, value: Value) {
    if let Value::Array(list) = result
        .0
        .entry(key.to_string())
        .or_insert_with(|| Value::Array(Arc::default()))
    {
        Arc::make_mut(list).push(value);
    }
}

/// Applies what `add_host`, `group_by` and `set_stats` answered for `host`, once the task is
/// judged: the inventory gains the host or the group, the custom stats gain the data.
///
/// Keyed on the action's name and never on the keys alone: a managed host's module result can
/// carry any key, and `add_host` among them is a restricted one that is taken out of its facts.
/// A failed task, or one of its loop items, applies nothing, as in the reference. An `add_host`
/// result is marked `changed` when the host, a variable or a group membership is new, as
/// `add_dynamic_host` decides it.
///
/// A name whose argument read a value that came from a managed host is data, whatever it holds:
/// `items` carry which arguments did. A name that holds a template is data too, which the
/// store sees for itself.
pub(in crate::executor) fn record_inventory_results(
    vars: &mut VarStore,
    task: &PlayTask,
    items: &[Item],
    host: &str,
    results: &mut [(Option<Value>, TaskResult)],
) {
    let kind = short_name(&task.module);
    if !["add_host", "group_by", "set_stats"].contains(&kind) || task_fails(results) {
        return;
    }
    let names = |value: Option<&Value>| -> Vec<String> {
        value
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect()
    };
    for (i, (_, result)) in results
        .iter_mut()
        .enumerate()
        .filter(|(_, (_, r))| !r.skipped())
    {
        let from_data = |keys: &[&str]| {
            items
                .get(i)
                .is_some_and(|item| keys.iter().any(|k| item.args_untrusted.contains(*k)))
        };
        match kind {
            "add_host" => {
                let Some(added) = result.0.get("add_host").and_then(Value::as_object) else {
                    continue;
                };
                let Some(name) = added.get("host_name").and_then(Value::as_str) else {
                    continue;
                };
                let host_vars = added
                    .get("host_vars")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                let groups = names(added.get("groups"));
                let changed = vars.add_host(name, &groups, &host_vars);
                let hosts = if from_data(&["name", "hostname", "host"]) {
                    vec![name]
                } else {
                    Vec::new()
                };
                let groups = if from_data(&["groups", "group", "groupname"]) {
                    groups.iter().map(String::as_str).collect()
                } else {
                    Vec::new()
                };
                vars.mark_data_names(&hosts, &groups);
                // `changed_when` was judged already and has the last word, as in the reference.
                if task.changed_when.is_empty() {
                    result.0.insert("changed".into(), Value::Bool(changed));
                }
            }
            "group_by" => {
                if let Some(group) = result
                    .0
                    .get("add_group")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                {
                    let parents = names(result.0.get("parent_groups"));
                    let changed = vars.add_to_group(host, &group, &parents);
                    // Measured on ansible-core 2.19.12: `changed` when the group or the
                    // membership is new, as for `add_host`.
                    if task.changed_when.is_empty() {
                        result.0.insert("changed".into(), Value::Bool(changed));
                    }
                    let mut marked = Vec::new();
                    if from_data(&["key"]) {
                        marked.push(group.as_str());
                    }
                    if from_data(&["parents"]) {
                        marked.extend(parents.iter().map(String::as_str));
                    }
                    vars.mark_data_names(&[], &marked);
                }
            }
            _ => {
                if let Some(stats) = result.0.get(STATS_KEY) {
                    vars.record_custom_stats(host, stats);
                }
            }
        }
    }
}

/// Writes the facts a controller-side `set_fact` or `include_vars` answered, once `failed_when`
/// has judged the task. A failed task writes none, `ignore_errors` or not, and a loop is judged
/// whole, as [`record_facts`] judges a host's: measured on ansible-core 2.19.12, a `set_fact` or
/// an `include_vars` under `failed_when: true` and `ignore_errors: true` leaves its names
/// undefined at the next task, and so does a `set_fact` loop whose last item failed.
///
/// Only the `set_fact` values whose own render read a managed host are data. Measured on
/// ansible-core 2.19.12: a fact the playbook wrote can still name the variable a `debug: var:`
/// shows, so writing every fact as data would fail a play with no host value anywhere in it.
pub(in crate::executor) fn record_local_facts(
    vars: &mut VarStore,
    task: &PlayTask,
    items: &[Item],
    hosts: &[String],
    results: &[(Option<Value>, TaskResult)],
    templar: &Templar,
) {
    let set_fact = match short_name(&task.module) {
        "set_fact" => true,
        "include_vars" => false,
        _ => return,
    };
    if task_fails(results) {
        return;
    }
    let mut written = BTreeSet::new();
    for (item, (_, result)) in items.iter().zip(results) {
        let Some(facts) = result.0.get("ansible_facts").and_then(Value::as_object) else {
            continue;
        };
        let data = if set_fact {
            set_fact_data(task, item, templar)
        } else {
            included_data(result)
        };
        let tags = super::include_vars::result_tags(result);
        let own = fact_host(result);
        let hosts = own.as_ref().map_or(hosts, std::slice::from_ref);
        let cacheable = set_fact
            && item.args.get("cacheable").is_some_and(|v| match v {
                Value::Bool(on) => *on,
                Value::String(text) => crate::yaml::bool_from_str(text.trim()) == Some(true),
                _ => false,
            });
        for (key, value) in facts {
            for host in hosts {
                if cacheable {
                    // A fact of the host for the rest of the run too, as `set_host_facts` makes
                    // it: measured on ansible-core 2.19.12, `ansible_facts.f1` reads it at once,
                    // and `ansible_f2` lands as `f2`.
                    let fact = crate::value::Map::from_iter([(key.clone(), value.clone())]);
                    vars.gather_facts(host, &fact);
                    vars.cache_fact(host, key, value, tags.get(key));
                    written.insert(host.clone());
                }
                if !set_fact {
                    let tree = tags.get(key).cloned();
                    vars.set_included(host, key, value.clone(), tree, data.contains(key));
                } else if data.contains(key) {
                    vars.set_registered(host, key, value.clone(), tags.get(key).cloned());
                } else {
                    vars.set_fact(host, key, value.clone(), tags.get(key).cloned());
                }
            }
        }
    }
    // One file write per host for the whole task, however many names it set.
    for host in written {
        vars.write_cache(&host);
    }
}

/// The names an `include_vars` result sets that hold what a managed host returned: see
/// [`super::include_vars`].
fn included_data(result: &TaskResult) -> BTreeSet<String> {
    result
        .0
        .get(super::include_vars::DATA_KEY)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|name| name.as_str().map(str::to_string))
        .collect()
}

pub(in crate::executor) fn fact_targets(
    task: &PlayTask,
    host: &str,
    live: &[String],
) -> Vec<String> {
    if task.runs_once() && !live.is_empty() {
        live.to_vec()
    } else {
        vec![host.to_string()]
    }
}
