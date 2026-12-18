// SPDX-License-Identifier: GPL-3.0-or-later
//! One host's merged variables and the readers of the settings that decide how a task runs.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::value::{Map, Value};

use super::facts::split_facts;
use crate::template::Vars;
/// One host's merged variables, with the inventory-wide view its templates read `hostvars`
/// from. The two travel together because every render a host does needs both, and the view is
/// shared rather than copied into the map: see `crate::template::Vars`.
///
/// There is deliberately no `Deref` to `map`: a gathered fact is in `facts`, so a caller that
/// reads the map as the host's variables misses it. `get` reads all three.
#[derive(Debug, Clone, Default)]
pub struct HostVars {
    pub map: crate::tags::Tagged,
    pub hostvars: Arc<crate::vars::HostvarsMap>,
    /// `groups` and the play's host lists, shared for the same reason and in the same way.
    pub shared: Arc<crate::vars::ReadMap>,
    /// Which of `shared` list a name from a managed host.
    pub data_lists: Arc<BTreeSet<String>>,
    /// The host's gathered facts that answer, shared with the store rather than copied: read
    /// after `shared` and before `map`. See `VarStore::layered_for_host`.
    pub facts: Arc<crate::vars::ReadMap>,
    /// The variables the items of a loop share, read after `map` and never written: see
    /// [`HostVars::shared_by_items`]. Empty for a map that stands alone.
    pub base: crate::tags::Stack,
}

/// What a `hostvars` entry holds in place of the implicit host's interpreter until someone reads
/// the entry: see `settled`.
pub(crate) const PENDING_PYTHON: &str = "\u{0}volant:controller-python";

/// A `hostvars` entry as a reader sees it. The implicit host's `ansible_python_interpreter` is
/// the controller's own Python, and finding it starts one, so the entry carries a stand-in and
/// the interpreter is looked up here, the first time an entry that still has the stand-in is
/// read. It is left out when no interpreter resolves.
pub fn settled(entry: &Map<String, Value>) -> std::borrow::Cow<'_, Map<String, Value>> {
    let pending = host_setting(entry, "ansible_python_interpreter")
        .and_then(Value::as_str)
        .is_some_and(|python| python == PENDING_PYTHON);
    if !pending {
        return std::borrow::Cow::Borrowed(entry);
    }
    let mut entry = entry.clone();
    match crate::runtime::resolve::controller_python() {
        Some(python) => entry.insert("ansible_python_interpreter".into(), Value::from(python)),
        None => entry.shift_remove("ansible_python_interpreter"),
    };
    std::borrow::Cow::Owned(entry)
}

/// `settled` for every entry of a `hostvars` map.
pub fn settled_all(hostvars: &crate::vars::HostvarsMap) -> Map<String, Value> {
    hostvars
        .iter()
        .map(|(host, entry)| (host.clone(), Value::from(settled(entry).into_owned())))
        .collect()
}

impl HostVars {
    /// `insert`, for a name whose value came from a managed host: a `register`, `result`, a loop
    /// item built from one.
    pub fn insert_from_host(&mut self, key: String, value: Value) -> Option<Value> {
        self.insert_tagged(key, value, Some(crate::tags::from_host(None)))
    }

    /// The tags of the value `key` reads in the layers that hold them.
    pub fn tree(&self, key: &str) -> Option<&crate::tags::TagTree> {
        // A name of the map answers from the map, untagged or not: the layer under it lost.
        if self.map.contains_key(key) {
            return self.map.tree(key);
        }
        self.base.tree(key)
    }

    /// Whether the value `key` reads came from a managed host.
    pub fn is_from_host(&self, key: &str) -> bool {
        self.facts.contains_key(key)
            || self
                .tree(key)
                .is_some_and(|tree| crate::tags::is_from_host(tree.own()))
    }

    /// Writes a name into the host's own map once the map is built - a loop variable, a
    /// `register` name, `result`. Such a write is the last one there is and beats everything
    /// the merge produced, the inventory-wide values and the facts included: a name that
    /// collides with one of them leaves this host's copy of that layer, which is how the host's
    /// own value gets to answer.
    /// The map is left alone when there is no collision, so the ordinary write costs nothing.
    pub fn insert(&mut self, key: String, value: Value) -> Option<Value> {
        self.insert_tagged(key, value, None)
    }

    /// [`HostVars::insert`], with the tags of the value.
    pub fn insert_tagged(
        &mut self,
        key: String,
        value: Value,
        tree: Option<crate::tags::TagTree>,
    ) -> Option<Value> {
        if self.shared.contains_key(&key) {
            let mut shared = Map::clone(&self.shared);
            shared.swap_remove(&key);
            self.shared = Arc::new(shared.into());
        }
        if self.facts.contains_key(&key) {
            let mut facts = Map::clone(&self.facts);
            facts.shift_remove(&key);
            self.facts = Arc::new(facts.into());
        }
        self.map.insert(key, value, tree)
    }

    /// Lays the `ansible_facts` a module just returned over these variables, as ansible-core's
    /// `TaskExecutor._execute` does to the copy `changed_when`, `failed_when` and `until` read:
    /// the flat names through `clean_facts()`, and the namespaced copy one level down, under
    /// `ansible_facts.ansible_facts`. That nesting is the reference's own: it hands
    /// `namespace_facts()`, which returns `{'ansible_facts': ...}`, straight to `combine_vars`.
    /// Measured on ansible-core 2.19.12: a module returning `ansible_y` is `ansible_y` and
    /// `ansible_facts.ansible_facts.y` to its own `failed_when`, and `ansible_facts.y` is
    /// undefined there. Every name is a managed host's.
    pub fn returned_facts(&mut self, facts: &Map<String, Value>) {
        let (flat, namespaced, _) = split_facts(facts);
        let mut namespace = self
            .get("ansible_facts")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        namespace.insert("ansible_facts".into(), Value::from(namespaced));
        // Every name written below leaves the shared layers at once: one copy of each for the
        // whole write, where a write per name copied them once per name.
        let names: std::collections::HashSet<&str> = flat
            .keys()
            .map(String::as_str)
            .chain(["ansible_facts"])
            .collect();
        self.leave_shared(&names);
        self.insert_from_host("ansible_facts".into(), Value::from(namespace));
        for (key, value) in flat {
            self.insert_from_host(key, value);
        }
    }

    /// Lays the `ansible_facts` an item of a loop returned over the variables of the items after
    /// it, as `TaskExecutor._run_loop` of ansible-core 2.22.1 does: the flat names, and each one
    /// under `ansible_facts` beside the facts already there.
    pub fn carried_facts(&mut self, facts: &Map<String, Value>) {
        let (flat, namespaced, _) = split_facts(facts);
        let mut namespace = self
            .get("ansible_facts")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        namespace.extend(namespaced);
        let names: std::collections::HashSet<&str> = flat
            .keys()
            .map(String::as_str)
            .chain(["ansible_facts"])
            .collect();
        self.leave_shared(&names);
        self.insert_from_host("ansible_facts".into(), Value::from(namespace));
        for (key, value) in flat {
            self.insert_from_host(key, value);
        }
    }

    /// Takes `names` out of the inventory-wide values and the facts, for a write that beats them.
    fn leave_shared(&mut self, names: &std::collections::HashSet<&str>) {
        if names.iter().any(|name| self.shared.contains_key(*name)) {
            let mut shared = Map::clone(&self.shared);
            shared.retain(|name, _| !names.contains(name.as_str()));
            self.shared = Arc::new(shared.into());
        }
        if names.iter().any(|name| self.facts.contains_key(*name)) {
            let mut facts = Map::clone(&self.facts);
            facts.retain(|name, _| !names.contains(name.as_str()));
            self.facts = Arc::new(facts.into());
        }
    }

    /// Reads a name the way a template reads it: the inventory-wide values first, because they
    /// were merged last, then the facts no layer of the map outranks, then the host's own map.
    /// Everything that asks for a name by hand rather than through a render goes through here,
    /// so the two answer alike.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.shared
            .get(key)
            .or_else(|| self.facts.get(key))
            .or_else(|| self.map.get(key))
            .or_else(|| self.base.get(key))
    }

    /// One name as a whole: `ansible_loop` with the list of all the items of an extended loop in
    /// it, which [`HostVars::get`] leaves out because the loop shares it.
    pub fn get_whole(&self, key: &str) -> Option<Value> {
        let value = self.get(key)?;
        match (key, value, self.base.get(crate::template::ALLITEMS_KEY)) {
            ("ansible_loop", Value::Object(fields), Some(list)) => {
                Some(Value::from(crate::template::with_allitems(fields, list)))
            }
            (_, value, _) => Some(value.clone()),
        }
    }

    /// One host's variables as a plugin reads them: the layers in the order a read goes through
    /// them, the host's own map last. Each other host's variables are asked for when a plugin
    /// reads them, so `hostvars` is left out.
    pub fn flat(&self) -> Map<String, Value> {
        let mut flat: Map<String, Value> = Map::clone(&self.shared);
        flat.extend(self.facts.iter().map(|(k, v)| (k.clone(), v.clone())));
        flat.extend(
            self.own_variables()
                .iter()
                .map(|(k, v)| (k.clone(), v.clone())),
        );
        flat.swap_remove("hostvars");
        flat
    }

    /// Every variable of the host's own map, the shared base first and the map over it.
    pub fn own_variables(&self) -> std::borrow::Cow<'_, Map<String, Value>> {
        if self.base.is_empty() {
            return std::borrow::Cow::Borrowed(&self.map);
        }
        let mut all = self.base.merged_values();
        all.extend(self.map.iter().map(|(k, v)| (k.clone(), v.clone())));
        crate::template::complete_loop(&mut all);
        std::borrow::Cow::Owned(all)
    }

    /// Moves the values no render will change into [`HostVars::base`], so that a copy of these
    /// variables for each item of a loop costs the values left in `map`, not all of them.
    ///
    /// The invariant the readers rely on: **`base` never holds a trusted value that contains a
    /// template.** What a render could still change stays in `map`, which is read first and is
    /// the layer that is resolved again for each item. What goes to `base` is a value with no
    /// trusted template in it: no render touches it, whatever text it holds. A reader that treats
    /// a name missing from `map` as holding nothing to render (the reads of the template context,
    /// and the design of the open change that renders a variable when another template reads it)
    /// is right only while this holds. Keep it when `base` gains an entry.
    pub fn shared_by_items(mut self) -> Self {
        let mut base = self.base.clone();
        let mut kept = crate::tags::Tagged::default();
        let (map, mut tags) = std::mem::take(&mut self.map).into_parts();
        for (name, value) in map {
            let tree = tags.swap_remove(&name);
            if !crate::template::holds_trusted_template(&value, tree.as_ref()) {
                base.insert(name, value, tree);
            } else {
                kept.insert(name, value, tree);
            }
        }
        self.map = kept;
        self.base = base;
        self
    }
}

impl<'a> From<&'a HostVars> for Vars<'a> {
    fn from(vars: &'a HostVars) -> Self {
        Vars {
            map: &vars.map,
            arc: Some(vars.map.shared_values()),
            tags: Some(vars.map.tags()),
            hostvars: Some(&vars.hostvars),
            shared: Some(&vars.shared),
            data_lists: Some(&vars.data_lists),
            facts: Some(&vars.facts),
            base: Some(&vars.base),
            converted: Some(vars.map.conversions()),
        }
    }
}

/// The value Ansible substitutes for `omit`: a parameter equal to it is dropped from the task.
/// Ansible generates a fresh random suffix per run; a stable one changes nothing for playbooks
/// and keeps output reproducible.
pub fn omit_token() -> &'static str {
    "__omit_place_holder__6d24c2dd6a8f2e0e2a6e5cce6b1f9c4a"
}

/// Reads one host variable that decides where, as whom or under what a task runs: the
/// transport, the escalation and the interpreter choice read theirs through here and nowhere
/// else. A managed host must never be able to set such a name for itself, so every name read
/// here has to be one `restricted_fact` strips from gathered facts. The test
/// `every_host_setting_is_stripped_from_gathered_facts` reads the names off the source, so a
/// new reader is covered the day it is written.
pub fn host_setting<'a, V: HostSettings + ?Sized>(vars: &'a V, name: &str) -> Option<&'a Value> {
    vars.setting(name)
}

/// The three shapes a host's variables are read from: the merged map, a task's view of it, and
/// the inventory object the pre-flight reads.
pub trait HostSettings {
    fn setting(&self, name: &str) -> Option<&Value>;
}

impl HostSettings for Map<String, Value> {
    fn setting(&self, name: &str) -> Option<&Value> {
        self.get(name)
    }
}

impl HostSettings for crate::tags::Tagged {
    fn setting(&self, name: &str) -> Option<&Value> {
        self.get(name)
    }
}

impl HostSettings for BTreeMap<String, Value> {
    fn setting(&self, name: &str) -> Option<&Value> {
        self.get(name)
    }
}

impl HostSettings for HostVars {
    /// A connection variable the engine set for the task's templates alone is not a setting: see
    /// [`crate::template::TEMPLATES_ONLY`].
    fn setting(&self, name: &str) -> Option<&Value> {
        let templates_only = || match self.get(crate::template::TEMPLATES_ONLY) {
            Some(Value::Array(names)) => names.iter().any(|n| n.as_str() == Some(name)),
            _ => false,
        };
        if name.starts_with("ansible_") && templates_only() {
            return None;
        }
        self.get(name)
    }
}
