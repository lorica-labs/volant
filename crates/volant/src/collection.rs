// SPDX-License-Identifier: GPL-3.0-or-later
//! The `collections` a task searches before `ansible.builtin`, and the `module_defaults` that
//! apply to the module it ends up calling.
//!
//! Measured on ansible-core 2.19.12: the layers of `module_defaults` are merged by key, so the
//! innermost layer naming a module replaces what an outer one said about it as a whole; the
//! names `x`, `ansible.builtin.x` and `ansible.legacy.x` are one key, the last one listed in a
//! layer winning; and a `group/<name>` key applies to every module of the group, under the
//! module's own key.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use crate::value::{Map, Value};

use crate::bridge::{Bridge, BridgeError, PluginKind};
use crate::compile::{Compiled, Handler, Step};
use crate::playbook::PlayTask;
use crate::roles::RoleSearch;

/// `x` for `x`, `ansible.builtin.x` and `ansible.legacy.x`: the three names one key answers to.
/// `yum` answers to `dnf`, the action ansible-core redirects it to, in every spelling.
pub(crate) fn canonical(name: &str) -> &str {
    volant_protocol::modules::resolved_name(name)
}

/// A `namespace.name` or a module name made of the characters Python identifiers have: what is
/// joined into a path below, so a playbook cannot name a directory outside the collections.
fn is_word(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Where `collection` (`namespace.name`) is installed, searching the directories the playbook's
/// roles are searched with first.
fn home(search: &RoleSearch, collection: &str) -> Option<PathBuf> {
    let (namespace, name) = collection.split_once('.')?;
    if !is_word(namespace) || !is_word(name) {
        return None;
    }
    search
        .collections
        .iter()
        .map(|base| base.join("ansible_collections").join(namespace).join(name))
        .find(|dir| dir.is_dir())
}

/// The statements ansible-core's parser takes as written, `BUILTIN_TASKS`, and `import_playbook`:
/// never looked up in a collection while the playbook is read.
fn is_statement(module: &str) -> bool {
    matches!(
        module,
        "meta"
            | "include_tasks"
            | "import_tasks"
            | "include_role"
            | "import_role"
            | "import_playbook"
    )
}

/// The warnings a task the play reaches raises: measured on ansible-core 2.19.12, the strategy
/// looks its action up in its `collections` again (`action_loader.get`), and a `meta`, an
/// `include_tasks` or an `include_role` warns there about a listed collection nobody installed,
/// as a module does when the playbook is read. A text already shown is not shown again.
pub(crate) fn reached(task: &PlayTask, search: &RoleSearch) -> Vec<String> {
    let mut warnings = Vec::new();
    if matches!(
        task.module.as_str(),
        "meta" | "include_tasks" | "include_role"
    ) {
        // None of the three has an action plugin, so every listed collection is tried.
        for collection in task.collections.iter().flatten() {
            warnings.extend(uninstalled(search, collection, &task.module));
        }
    }
    warnings
}

/// The reference's warning for `module` looked up in `collection` when nobody installed it.
fn uninstalled(search: &RoleSearch, collection: &str, module: &str) -> Option<String> {
    if matches!(collection, "ansible.builtin" | "ansible.legacy")
        || home(search, collection).is_some()
    {
        return None;
    }
    let (namespace, _) = collection.split_once('.').unwrap_or((collection, ""));
    let installed_namespace = search
        .collections
        .iter()
        .any(|base| base.join("ansible_collections").join(namespace).is_dir());
    let missing = if installed_namespace {
        collection
    } else {
        namespace
    };
    Some(format!(
        "Error loading plugin '{module}': No module named 'ansible_collections.{missing}'"
    ))
}

/// Whether the collection at `dir` routes `module` in its `meta/runtime.yml`, as a module or an
/// action: measured on ansible-core 2.19.12, a short name a listed collection only redirects
/// resolves through that collection.
fn routes(dir: &std::path::Path, module: &str) -> bool {
    let path = dir.join("meta").join("runtime.yml");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return false;
    };
    let Some(Ok(runtime)) = crate::yaml::load(&text, &path.display().to_string())
        .ok()
        .and_then(|docs| docs.first().map(crate::yaml::to_data_json))
    else {
        return false;
    };
    ["modules", "action"]
        .iter()
        .any(|kind| runtime["plugin_routing"][kind].get(module).is_some())
}

/// Gives a task written with a short module name the name of the first listed collection that
/// has it. A name no listed collection has stays as written, for `ansible.builtin` to answer.
///
/// A listed collection nobody installed warns once per name looked for, in the reference's
/// words, and the search goes on; `warnings` takes each sentence once, the way the reference
/// prints it.
fn resolve(task: &mut PlayTask, search: &RoleSearch, warnings: &mut Vec<String>) {
    let Some(listed) = &task.collections else {
        return;
    };
    let module = task.module.as_str();
    if module.contains('.') || !is_word(module) || is_statement(module) {
        return;
    }
    let mut found = None;
    for collection in listed {
        // Measured on ansible-core 2.19.12: listing `ansible.builtin` warns about nothing. Its
        // modules are this engine's own, so a name it has stays as written and the search ends.
        if matches!(collection.as_str(), "ansible.builtin" | "ansible.legacy") {
            if volant_protocol::modules::is_builtin(module) {
                break;
            }
            continue;
        }
        let Some(dir) = home(search, collection) else {
            if let Some(warning) = uninstalled(search, collection, module)
                && !warnings.contains(&warning)
            {
                warnings.push(warning);
            }
            continue;
        };
        if ["modules", "action"].iter().any(|kind| {
            dir.join("plugins")
                .join(kind)
                .join(format!("{module}.py"))
                .is_file()
        }) || routes(&dir, module)
        {
            found = Some(format!("{collection}.{module}"));
            break;
        }
    }
    if let Some(full) = found {
        task.module = full;
    }
}

/// [`resolve`] for a task read from a file the run may include later, under the `collections`
/// of the statement or role that brings it in unless it lists its own. Nothing is said about a
/// collection nobody installed: the compilation of the play has said it already.
pub(crate) fn scope(tasks: &mut [PlayTask], inherited: Option<&[String]>, search: &RoleSearch) {
    for task in tasks {
        if task.collections.is_none() {
            task.collections = inherited.map(<[String]>::to_vec);
        }
        resolve(task, search, &mut Vec::new());
    }
}

/// [`resolve`] over every step and handler of a compiled play, with the warnings it raised.
pub(crate) fn resolve_all(
    steps: &mut [Step],
    handlers: &mut [Handler],
    search: &RoleSearch,
) -> Vec<String> {
    let mut warnings = Vec::new();
    for task in steps
        .iter_mut()
        .map(|step| &mut step.task)
        .chain(handlers.iter_mut().map(|handler| &mut handler.task))
    {
        resolve(task, search, &mut warnings);
    }
    warnings
}

/// A group's full name: a bare one belongs to `ansible.builtin`, as the reference reads it, and a
/// name of three parts or more is already one.
pub(crate) fn group_fqcn(name: &str) -> String {
    if name.split('.').count() >= 3 {
        name.to_string()
    } else {
        format!("ansible.builtin.{name}")
    }
}

/// The groups every task and handler of `steps` names in its `module_defaults`, by full name.
pub(crate) fn groups_named<'a>(tasks: impl IntoIterator<Item = &'a PlayTask>) -> BTreeSet<String> {
    tasks
        .into_iter()
        .flat_map(|task| &task.module_defaults)
        .filter_map(Value::as_object)
        .flat_map(Map::keys)
        .filter_map(|key| key.strip_prefix("group/"))
        .map(group_fqcn)
        .collect()
}

/// Every task and handler of a compiled play.
pub(crate) fn tasks_of(play: &Compiled) -> impl Iterator<Item = &PlayTask> {
    play.steps
        .iter()
        .map(|step| &step.task)
        .chain(play.handlers.iter().map(|handler| &handler.task))
}

/// The names the reference resolves for the plain keys of `module_defaults`, a short key under
/// `ansible.legacy.`. A builtin module needs no asking.
pub(crate) fn actions_named<'a>(tasks: impl IntoIterator<Item = &'a PlayTask>) -> BTreeSet<String> {
    tasks
        .into_iter()
        .flat_map(|task| &task.module_defaults)
        .filter_map(Value::as_object)
        .flat_map(Map::keys)
        .filter(|key| !key.starts_with("group/") && !volant_protocol::modules::is_builtin(key))
        .map(|key| {
            if key.split('.').count() < 3 {
                format!("ansible.legacy.{key}")
            } else {
                key.clone()
            }
        })
        .collect()
}

/// The modules of the tasks of `tasks` that have `module_defaults`, when only ansible-core can
/// resolve them: measured on ansible-core 2.19.12, a task gets the defaults of the action plugin
/// its name resolves to, a `runtime.yml` redirect of actions included, and not those of the
/// module that plugin runs.
fn modules_named<'a>(
    tasks: impl IntoIterator<Item = &'a PlayTask>,
) -> impl Iterator<Item = String> {
    tasks
        .into_iter()
        .filter(|task| {
            !task.module_defaults.is_empty() && !volant_protocol::modules::is_builtin(&task.module)
        })
        .map(|task| task.module.clone())
}

/// The lookup names the `with_<lookup>` loops of `tasks` hold that only the controller's
/// ansible-core can place: every name but the lookups `ansible.builtin` ships, which have a row
/// in the keyword table. A collection's lookup, one a `lookup_plugins/` directory holds and a
/// name that is none of them look alike until it is asked.
pub(crate) fn lookups_named<'a>(tasks: impl IntoIterator<Item = &'a PlayTask>) -> BTreeSet<String> {
    tasks
        .into_iter()
        .filter_map(|task| task.loop_with.as_deref())
        .filter(|name| {
            crate::keywords::task_keyword(&format!("with_{}", canonical(name))).is_none()
        })
        .map(str::to_string)
        .collect()
}

/// The reference's sentence for a `with_<name>` that names no lookup plugin: the key is read as an
/// attribute of the task, and the task has none of that name.
pub(crate) fn unresolved_lookup(name: &str) -> String {
    format!(
        "'with_{name}' is not a valid attribute for a Task\nThis error can be suppressed as a warning using the \"invalid_task_attribute_failed\" configuration"
    )
}

/// The sentence for a key that names nothing.
pub(crate) fn unresolved_action(name: &str) -> String {
    format!("Could not resolve action {name} in module_defaults")
}

/// What ansible-core said about the groups and the keys of `module_defaults`, shared by every
/// play of a run. A name an include brings in while the play runs is asked about then.
#[derive(Debug, Default)]
pub(crate) struct Resolved {
    groups: Mutex<BTreeMap<String, Vec<String>>>,
    actions: Mutex<BTreeMap<String, String>>,
    lookups: Mutex<BTreeSet<String>>,
}

impl Resolved {
    /// Asks `bridge` about every group and key the layers of `tasks` name, and every lookup their
    /// `with_<lookup>` loops name, that has not been asked about yet.
    ///
    /// # Errors
    /// The reference's sentence for the first group, key or lookup nothing answers to.
    pub(crate) fn ensure<'a>(
        &self,
        tasks: impl IntoIterator<Item = &'a PlayTask> + Clone,
        bridge: Option<&Bridge>,
    ) -> Result<(), String> {
        let missing_lookups: Vec<String> = {
            let known = self.lookups.lock().unwrap_or_else(PoisonError::into_inner);
            lookups_named(tasks.clone())
                .into_iter()
                .filter(|name| !known.contains(name))
                .collect()
        };
        for name in &missing_lookups {
            let bridge = bridge.ok_or_else(|| unresolved_lookup(name))?;
            match bridge.resolve(PluginKind::Lookup, name) {
                Ok(()) => {}
                Err(BridgeError::NotFound(_)) => return Err(unresolved_lookup(name)),
                Err(e) => return Err(e.to_string()),
            }
        }
        self.lookups
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(missing_lookups);
        let keys = actions_named(tasks.clone());
        let missing_actions: Vec<String> = {
            let known = self.actions.lock().unwrap_or_else(PoisonError::into_inner);
            let asked: BTreeSet<String> = keys
                .iter()
                .cloned()
                .chain(modules_named(tasks.clone()))
                .collect();
            asked
                .into_iter()
                .filter(|name| !known.contains_key(name))
                .collect()
        };
        // A task's own module is asked about only to follow its redirect: without a helper, it
        // keeps its name, and only a key nothing resolves is refused.
        match bridge {
            _ if missing_actions.is_empty() => {}
            None => {
                if let Some(key) = missing_actions.iter().find(|name| keys.contains(*name)) {
                    return Err(unresolved_action(key));
                }
            }
            Some(bridge) => {
                let found = bridge
                    .actions_resolve(&missing_actions)
                    .map_err(|e| e.to_string())?;
                let mut known = self.actions.lock().unwrap_or_else(PoisonError::into_inner);
                for (name, resolved) in found {
                    match resolved {
                        Some(full) => {
                            known.insert(name, full);
                        }
                        None if keys.contains(&name) => return Err(unresolved_action(&name)),
                        None => {}
                    }
                }
            }
        }
        let missing_groups: Vec<String> = {
            let known = self.groups.lock().unwrap_or_else(PoisonError::into_inner);
            groups_named(tasks)
                .into_iter()
                .filter(|name| !known.contains_key(name))
                .collect()
        };
        if let Some(first) = missing_groups.first() {
            let bridge = bridge.ok_or_else(|| unresolved_group(first))?;
            let held = bridge
                .action_groups(&missing_groups)
                .map_err(|e| e.to_string())?;
            let mut known = self.groups.lock().unwrap_or_else(PoisonError::into_inner);
            for (group, members) in held {
                known.insert(
                    group.clone(),
                    members.ok_or_else(|| unresolved_group(&group))?,
                );
            }
        }
        Ok(())
    }

    /// The full name of the action or module ansible-core resolved `name` to: a key of
    /// `module_defaults`, a short one under `ansible.legacy.`, or the module of a task that has
    /// some.
    pub(crate) fn action(&self, name: &str) -> Option<String> {
        let known = self.actions.lock().unwrap_or_else(PoisonError::into_inner);
        known
            .get(name)
            .or_else(|| known.get(&format!("ansible.legacy.{name}")))
            .cloned()
    }

    /// The groups resolved so far, by full name.
    pub(crate) fn groups(&self) -> BTreeMap<String, Vec<String>> {
        self.groups
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The sentence for a group nothing defines.
pub(crate) fn unresolved_group(group: &str) -> String {
    format!("Error loading module_defaults: could not resolve the module_defaults group {group}")
}

/// One `module_defaults` value as the mapping it stands for, or why it is none.
pub(crate) type Rendered = Result<Map<String, Value>, String>;

/// What `module_defaults` gives the call to `module`, before the task's own arguments are laid
/// over it. `resolve` gives the name ansible-core resolves a module or a key to, its action
/// plugin first, when a redirect leads elsewhere: the task's module and each key are compared by
/// that name. `groups` maps a group's full name to
/// the modules it holds; `render` turns the value a key holds into the mapping it stands for.
///
/// # Errors
/// The reference's sentence for a group `groups` does not hold, or whatever `render` refuses.
pub(crate) fn defaults_for(
    module: &str,
    resolve: &dyn Fn(&str) -> Option<String>,
    layers: &[Value],
    groups: &BTreeMap<String, Vec<String>>,
    render: &mut dyn FnMut(&str, &Value) -> Rendered,
) -> Result<Map<String, Value>, String> {
    let mut merged: Vec<(String, &Value)> = Vec::new();
    for layer in layers {
        let Value::Object(layer) = layer else {
            continue;
        };
        for (key, value) in layer.iter() {
            let key = match key.strip_prefix("group/") {
                Some(group) => format!("group/{}", group_fqcn(group)),
                // A builtin a plugin of the run's own overrides keeps its defaults for the builtin:
                // measured on ansible-core 2.19.12, `ansible.builtin.debug` defaults do not reach
                // an `ansible.legacy.debug` that an `action_plugins/debug.py` answers.
                None if key.starts_with("ansible.builtin.")
                    && crate::action_plugins::overridden(module) =>
                {
                    key.clone()
                }
                None => canonical(key).to_string(),
            };
            match merged.iter_mut().find(|(seen, _)| *seen == key) {
                Some(slot) => slot.1 = value,
                None => merged.push((key, value)),
            }
        }
    }
    let me = canonical(module);
    // A group lists modules by the name they resolve to: measured on ansible-core 2.19.12, a task
    // naming a module by a `runtime.yml` redirect gets the defaults of the group of its target.
    let resolved = resolve(module);
    let target = resolved.as_deref().map_or(me, canonical);
    let mut out = Map::new();
    // Each value is rendered by the caller before it is required to be a mapping: a whole value
    // may be a template that renders to one.
    let mut lay = |key: &str, value: &Value| {
        out.extend(render(key, value)?);
        Ok::<(), String>(())
    };
    for (key, value) in &merged {
        if let Some(group) = key.strip_prefix("group/") {
            let members = groups.get(group).ok_or_else(|| unresolved_group(group))?;
            if members
                .iter()
                .any(|member| canonical(member) == me || canonical(member) == target)
            {
                lay(key, value)?;
            }
        }
    }
    // So does a key, which the reference resolves when it validates the task: measured,
    // `testns.testcoll.ios_facts` defaults reach a task naming its redirect `iosfacts`, and the
    // other way round.
    let names = |key: &str| {
        let by = resolve(key);
        key == me || key == target || by.as_deref().is_some_and(|by| canonical(by) == target)
    };
    if let Some((key, value)) = merged.iter().find(|(key, _)| names(key)) {
        lay(key, value)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
