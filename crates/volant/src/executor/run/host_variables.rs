// SPDX-License-Identifier: GPL-3.0-or-later
//! The variables an action plugin gave `ActionBase.register_host_variables`, ansible-core 2.21.

use super::task_fails;
use crate::playbook::PlayTask;
use crate::value::{Map, TaskResult, Value};
use crate::vars::{HostVars, VarStore};

/// The key the helper puts them under on the plugin's result: `{layer: {name: value}}`.
pub(crate) const HOST_VARIABLES_KEY: &str = "_volant_host_variables";

/// One layer of one result.
fn layer<'a>(result: &'a TaskResult, name: &str) -> Option<&'a Map<String, Value>> {
    result
        .0
        .get(HOST_VARIABLES_KEY)?
        .as_object()?
        .get(name)?
        .as_object()
}

/// The facts a result gives its host: the plugin's `CACHEABLE_FACT` layer when it has one, which
/// takes the place of the result's `ansible_facts`.
pub(super) fn facts_of(result: &TaskResult) -> Option<&Map<String, Value>> {
    layer(result, "CACHEABLE_FACT").or_else(|| result.0.get("ansible_facts")?.as_object())
}

/// Lays what a result gives its host over `vars`, in the order of ansible-core 2.22.1's
/// `TaskExecutor._execute`: the facts, through `lay_facts`, then the variables an action plugin
/// registered for the host its facts go to, all of them out of sight when `delegate_facts` sends
/// them to the delegate, then the ones it registered for the task's own host. The conditions of
/// the result and the later items of its loop read them.
pub(in crate::executor) fn lay_given(
    vars: &mut HostVars,
    task: &PlayTask,
    result: &TaskResult,
    lay_facts: impl FnOnce(&mut HostVars, &Map<String, Value>),
) {
    let delegated =
        task.delegate_to.as_deref().is_some_and(|to| !to.is_empty()) && task.delegates_facts();
    if !delegated && let Some(facts) = facts_of(result) {
        lay_facts(vars, facts);
    }
    for name in ["INCLUDE_VARS", "EPHEMERAL_FACT", "REGISTER_VARS"] {
        if delegated && name != "REGISTER_VARS" {
            continue;
        }
        for (key, value) in layer(result, name).into_iter().flatten() {
            vars.insert_from_host(key.clone(), value.clone());
        }
    }
}

/// Gives the layers other than the facts to the hosts they are for, in the reference's order, as
/// values a host may have written. `hosts` are the task's and `fact_hosts` those its facts go to.
/// A task that failed gives nothing.
pub(in crate::executor) fn record_host_variables(
    vars: &mut VarStore,
    hosts: &[String],
    fact_hosts: &[String],
    results: &[(Option<Value>, TaskResult)],
) {
    if task_fails(results) {
        return;
    }
    for (_, result) in results {
        for (name, targets) in [
            ("INCLUDE_VARS", fact_hosts),
            ("EPHEMERAL_FACT", fact_hosts),
            ("REGISTER_VARS", hosts),
        ] {
            for (key, value) in layer(result, name).into_iter().flatten() {
                for host in targets {
                    if name == "INCLUDE_VARS" {
                        vars.set_included(host, key, value.clone(), None, true);
                    } else {
                        vars.set_registered(host, key, value.clone(), None);
                    }
                }
            }
        }
    }
}
