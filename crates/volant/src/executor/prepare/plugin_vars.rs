// SPDX-License-Identifier: GPL-3.0-or-later
//! What a Python callback plugin reads through its play's variable manager: the variables the
//! engine holds, read when the plugin asks for them.

use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::value::{Map, Value};
use tokio::sync::watch;

use super::{Named, PlayPlan, merged_vars};
use crate::compile::Origin;
use crate::executor::coordinator::Progress;
use crate::render::{PluginVars, Renderer};
use crate::tags::Tagged;
use crate::vars::{Scope, VarStore};

/// `VariableManager.get_vars`'s mapping, without the names the engine sets for itself, and the
/// names the plugin may not render as templates: what a managed host sent. Every other value was
/// written in the playbook or the inventory, which the reference trusts.
fn mapping(mut vars: Map<String, Value>, trusted: impl Fn(&str) -> bool) -> Value {
    if let Some(Value::Array(apart)) = vars.swap_remove(crate::template::NOT_IN_VARS) {
        for name in apart.iter().filter_map(Value::as_str) {
            vars.swap_remove(name);
        }
    }
    vars.swap_remove("hostvars");
    let untrusted: Vec<&String> = vars.keys().filter(|name| !trusted(name)).collect();
    crate::value::json!({ "untrusted": untrusted, "vars": vars })
}

/// What a read naming no host gets: the play's variables and the inventory-wide ones.
fn without_host(store: &Mutex<VarStore>, scope: &Scope) -> Value {
    let view = store.lock().expect("vars lock").play_view(scope, false);
    let mut vars = Map::clone(&view.shared);
    vars.extend(
        view.vars
            .as_map()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone())),
    );
    mapping(vars, |name| {
        !view.vars.is_from_host(name) && !view.data_lists.contains(name)
    })
}

fn extra(store: &Mutex<VarStore>) -> Value {
    let store = store.lock().expect("vars lock");
    let extra = store.extra();
    mapping(extra.as_map().clone(), |name| !extra.is_from_host(name))
}

/// Answers the reads made before the play's batch starts, which is when its banner is shown.
pub(in crate::executor) fn before_batch(store: Arc<Mutex<VarStore>>, scope: Scope) -> PluginVars {
    Box::new(move |query| {
        if query.extra {
            return extra(&store);
        }
        without_host(&store, &scope)
    })
}

/// Hands the renderer what answers the reads of one batch: a host's variables as its tasks read
/// them, with the task's own and its role's when the read names a task.
pub(in crate::executor) fn hear_vars(
    plan: &Arc<PlayPlan>,
    live: &watch::Receiver<Progress>,
    store: &Arc<Mutex<VarStore>>,
    playbook_dir: &Path,
    out: &mut Renderer,
) {
    if !out.hears_python() {
        return;
    }
    let (plan, live, store) = (Arc::clone(plan), live.clone(), Arc::clone(store));
    let playbook_dir = playbook_dir.to_path_buf();
    out.set_plugin_vars(Box::new(move |query| {
        if query.extra {
            return extra(&store);
        }
        let compiled = plan.steps();
        let step = query.step.and_then(|i| compiled.steps.get(i));
        let progress = live.borrow().clone();
        let Some(host) = query.host else {
            let role = step
                .and_then(|step| step.role)
                .and_then(|i| compiled.roles.get(i));
            let role = role.unwrap_or(&compiled.exported);
            let scope = Scope {
                play_vars: plan.play_vars.clone(),
                role_defaults: role.defaults.clone(),
                role_vars: role.vars.clone(),
                play_hosts: progress.play_hosts_left,
                batch_hosts: progress.live_hosts,
                all_play_hosts: Arc::clone(&plan.all_play_hosts),
                ..Scope::default()
            };
            return without_host(&store, &scope);
        };
        let (no_vars, no_origin) = (Tagged::default(), Origin::default());
        let vars = merged_vars(
            host,
            Named::ByTheRun,
            &plan,
            step.map_or(&no_vars, |step| &step.task.vars),
            step.and_then(|step| step.role),
            step.and_then(|step| step.include_params.as_deref()),
            &progress,
            &store,
            step.map_or(&no_origin, |step| &step.origin),
            &playbook_dir,
        );
        mapping(vars.flat(), |name| !vars.is_from_host(name))
    }));
}
