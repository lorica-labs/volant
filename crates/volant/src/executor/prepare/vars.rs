// SPDX-License-Identifier: GPL-3.0-or-later
//! The variables one host runs a task with.

use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::value::Value;

use crate::compile::{IncludeParams, Origin};
use crate::template::Templar;
use crate::vars::{HostVars, Scope, VarStore};

use super::connect::insert_search_path;
use super::plan::PlayPlan;
use crate::executor::coordinator::Progress;

/// The merged, self-resolved variables of a host for one task. `live` is the progress the
/// coordinator last published: its batch list feeds `ansible_play_batch` and its play-wide list
/// `ansible_play_hosts`, the two being the same list until `serial` parts them.
///
/// `role` decides which of the two role layers the step sits on: its own role's, which carry the
/// whole play's exported values with that role's own laid over them, or the play-wide export for
/// a step that belongs to no role. Role parameters are the one layer that does not leave the
/// role - measured, a parameter beats a `set_fact` inside the role and is not defined at all in
/// the play's own tasks afterwards.
#[expect(
    clippy::too_many_arguments,
    reason = "the driver's whole context, read for one host's variables"
)]
pub(in crate::executor) fn host_vars(
    host: &str,
    plan: &PlayPlan,
    task_vars: &crate::tags::Tagged,
    role: Option<usize>,
    include_params: Option<&IncludeParams>,
    live: &Progress,
    templar: &Templar,
    store: &Mutex<VarStore>,
    origin: &Origin,
    playbook_dir: &Path,
) -> HostVars {
    delegate_host_vars(
        host,
        Named::ByTheRun,
        plan,
        task_vars,
        role,
        include_params,
        live,
        templar,
        store,
        origin,
        playbook_dir,
    )
}

/// Where the name of a host view came from.
#[derive(Clone, Copy)]
pub(super) enum Named {
    /// The inventory, or the play's own host list.
    ByTheRun,
    /// A `delegate_to`. `data` says the render read a value that came from a managed host.
    ByDelegate { data: bool },
}

/// `host_vars` for the host a `delegate_to` named. A delegate name is data, and the names derived
/// from it (`inventory_hostname`, `inventory_hostname_short`) and the `hostvars` entry that
/// carries it are never rendered, in three cases. The render read a managed host's value. The name
/// holds a template, wherever it came from: no inventory names a host that way, and the reference
/// reads it as a host name, prints it and fails to connect to it. Or the host is not in the
/// inventory the run started from, where `groups` or a variable can hand out text a managed host
/// returned with nothing in the render to say so.
#[expect(
    clippy::too_many_arguments,
    reason = "the driver's whole context, read for one host's variables"
)]
pub(in crate::executor) fn delegate_host_vars(
    host: &str,
    named: Named,
    plan: &PlayPlan,
    task_vars: &crate::tags::Tagged,
    role: Option<usize>,
    include_params: Option<&IncludeParams>,
    live: &Progress,
    templar: &Templar,
    store: &Mutex<VarStore>,
    origin: &Origin,
    playbook_dir: &Path,
) -> HostVars {
    let merged = merged_vars(
        host,
        named,
        plan,
        task_vars,
        role,
        include_params,
        live,
        store,
        origin,
        playbook_dir,
    );
    resolved(merged, templar)
}

/// [`delegate_host_vars`] before the variables resolve each other: every layer merged, the names
/// that came from a managed host marked, and the engine's own search path in place. A looped
/// `set_fact` keeps this form, because a variable built from a fact it sets has to render again.
#[expect(
    clippy::too_many_arguments,
    reason = "the driver's whole context, read for one host's variables"
)]
pub(in crate::executor) fn merged_vars(
    host: &str,
    named: Named,
    plan: &PlayPlan,
    task_vars: &crate::tags::Tagged,
    role: Option<usize>,
    include_params: Option<&IncludeParams>,
    live: &Progress,
    store: &Mutex<VarStore>,
    origin: &Origin,
    playbook_dir: &Path,
) -> HostVars {
    let by_the_run = matches!(named, Named::ByTheRun);
    let compiled = plan.steps();
    let own_role = role.and_then(|i| compiled.roles.get(i));
    let role = own_role.unwrap_or(&compiled.exported);
    // What an include handed down joins the role parameters rather than the task variables:
    // measured, it beats a `set_fact` of the same name, which a task's own `vars:` does not.
    let mut role_params = role.params.clone();
    if let Some(params) = include_params {
        for (key, value) in &params.values {
            role_params.combine_one(key, value, params.values.tree(key));
        }
    }
    let scope = Scope {
        play_vars: plan.play_vars.clone(),
        vars_files: plan.vars_files.get(host).cloned().unwrap_or_default(),
        task_vars: task_vars.clone(),
        role_defaults: role.defaults.clone(),
        role_vars: role.vars.clone(),
        role_params,
        // Shared with the published progress, not copied: a copy per host and per task was a
        // list of the whole play for every one of them.
        play_hosts: Arc::clone(&live.play_hosts_left),
        batch_hosts: Arc::clone(&live.live_hosts),
        all_play_hosts: Arc::clone(&plan.all_play_hosts),
    };
    let (sources, hostvars, named_by_host) = {
        let mut store = store.lock().expect("vars lock");
        // The shared views first: a variable of this host's own can name `hostvars` or `groups`,
        // and `resolve_vars` below has to be able to answer it.
        let hostvars = store.hostvars_shared(host);
        let named_by_host = Templar::is_template(host)
            || match named {
                Named::ByTheRun => false,
                Named::ByDelegate { data } => data || store.is_runtime_host(host),
            };
        (store.host_sources(host, &scope), hostvars, named_by_host)
    };
    // Laid without the lock: see `HostSources`.
    let layers = sources.layer(&scope);
    let mut vars = HostVars {
        map: layers.map,
        base: layers.below,
        hostvars,
        shared: layers.shared,
        data_lists: layers.data_lists,
        facts: layers.facts,
    };
    if named_by_host {
        vars.map.mark_from_host("inventory_hostname");
        vars.map.mark_from_host("inventory_hostname_short");
    }
    // Before anything of the task's own `vars:` resolves, never after: a lookup one of them
    // calls (`first_found`, `template`) reads these two names to find its file, and a pass that
    // resolves the task's variables without them first is a pass that lookup cannot complete on.
    insert_search_path(&mut vars, origin, playbook_dir);
    apart_from_vars(&mut vars, "ansible_search_path");
    // `PlayContext.update_vars`: a task's variables name the address it connects to even when
    // nothing set one. Measured on ansible-core 2.19.12, `lookup('vars', 'ansible_host')` is the
    // inventory name then, and `hostvars[x]` still has no `ansible_host`.
    if by_the_run && crate::vars::host_setting(&vars, "ansible_host").is_none() {
        let ssh_host = crate::vars::host_setting(&vars, "ansible_ssh_host").cloned();
        let from = if ssh_host.is_some() {
            "ansible_ssh_host"
        } else {
            "inventory_hostname"
        };
        let address = ssh_host.unwrap_or_else(|| Value::from(host.to_string()));
        let tree = vars.tree(from).cloned();
        vars.insert_tagged("ansible_host".into(), address, tree);
        apart_from_vars(&mut vars, "ansible_host");
    }
    if let Some(role) = own_role {
        insert_role_names(&mut vars, role);
    }
    insert_play_role_names(&mut vars, &play_role_lists(plan, &compiled.roles));
    vars.insert(
        "ansible_play_name".into(),
        Value::from(plan.play_name.clone()),
    );
    vars
}

/// Lists `name` under [`crate::template::NOT_IN_VARS`]: a variable the engine set that the
/// reference's `vars` does not hold.
pub(super) fn apart_from_vars(vars: &mut HostVars, name: &str) {
    listed_under(vars, crate::template::NOT_IN_VARS, name);
}

/// Adds `name` to the list of names the task variable `list` holds.
pub(super) fn listed_under(vars: &mut HostVars, list: &str, name: &str) {
    let mut names = match vars.get(list) {
        Some(Value::Array(names)) => names.clone(),
        _ => Arc::new(Vec::new()),
    };
    Arc::make_mut(&mut names).push(Value::from(name.to_string()));
    vars.insert(list.into(), Value::Array(names));
}

/// The play's role lists, which every task of the play reads, measured on 2.19.12:
/// `ansible_play_role_names` and `role_names` name the play's roles in [`crate::roles::RoleKind`] order, an
/// `include_role` once it ran; `ansible_dependent_role_names` names their dependencies and
/// `ansible_role_names` both. The reference builds the last two from Python sets, in no order a
/// playbook can rely on; they are sorted here.
fn insert_play_role_names(vars: &mut HostVars, lists: &[Value; 4]) {
    let names = [
        "ansible_play_role_names",
        "role_names",
        "ansible_dependent_role_names",
        "ansible_role_names",
    ];
    for (name, list) in names.into_iter().zip(lists) {
        vars.insert(name.into(), list.clone());
    }
}

/// The play's role lists, built once for each set of roles the play has had rather than for
/// every task of every host.
pub(super) fn play_role_lists(
    plan: &PlayPlan,
    roles: &[crate::roles::RoleVars],
) -> Arc<[Value; 4]> {
    let mut kept = plan.kept.role_lists.lock().expect("role lists lock");
    if let Some((count, lists)) = kept.as_ref()
        && *count == roles.len()
    {
        return Arc::clone(lists);
    }
    let lists = Arc::new(role_lists(roles));
    *kept = Some((roles.len(), Arc::clone(&lists)));
    lists
}

/// `ansible_play_role_names`, `role_names`, `ansible_dependent_role_names` and
/// `ansible_role_names`, in that order.
fn role_lists(roles: &[crate::roles::RoleVars]) -> [Value; 4] {
    use crate::roles::RoleKind;
    let mut listed: Vec<&crate::roles::RoleVars> = roles
        .iter()
        .filter(|r| r.kind != RoleKind::Dependency)
        .collect();
    listed.sort_by_key(|r| r.kind);
    let play: Vec<String> = listed.iter().map(|r| r.full_name()).collect();
    let mut dependent: Vec<String> = roles
        .iter()
        .filter(|r| r.kind == RoleKind::Dependency)
        .map(crate::roles::RoleVars::full_name)
        .collect();
    dependent.sort();
    dependent.dedup();
    let mut all: Vec<String> = play.iter().chain(&dependent).cloned().collect();
    all.sort();
    all.dedup();
    let list = |names: &[String]| {
        Value::Array(
            names
                .iter()
                .cloned()
                .map(Value::from)
                .collect::<Vec<_>>()
                .into(),
        )
    };
    [list(&play), list(&play), list(&dependent), list(&all)]
}

/// The names ansible-core gives a role's own tasks and handlers, measured on 2.19.12
/// (`VariableManager._get_magic_variables`): `role_name` without the collection,
/// `ansible_role_name` with it, and `ansible_collection_name`, null outside a collection.
fn insert_role_names(vars: &mut HostVars, role: &crate::roles::RoleVars) {
    vars.insert("role_name".into(), Value::from(role.role_name.clone()));
    vars.insert("ansible_role_name".into(), Value::from(role.full_name()));
    vars.insert(
        "ansible_collection_name".into(),
        role.collection.clone().map_or(Value::Null, Value::from),
    );
}

/// The variables of [`merged_vars`] resolved against each other.
pub(in crate::executor) fn resolved(mut vars: HostVars, templar: &Templar) -> HostVars {
    crate::profile::count(crate::profile::Counter::RenderVars, 1);
    vars.map = templar.resolve_vars(&vars);
    vars
}
