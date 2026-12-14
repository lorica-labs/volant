// SPDX-License-Identifier: GPL-3.0-or-later
//! One host's layers in two steps: what the store holds for the host, read under the store's
//! lock, then laid over the play's and the task's own layers once the lock is released. Every
//! host of a batch reads the store under that one lock, so the merge, which copies every name
//! of every layer with its tags, is kept out of it.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::value::{Map, Value};

use super::layers::Layers;
use super::recipe::Recipe;
use super::{Scope, Tagged, VarsFiles};
use crate::tags::Stack;

/// The gathered facts that beat the layers below `play_vars`: every gathered name no layer above
/// the facts holds.
#[derive(Debug)]
pub struct Answering {
    pub(super) gathered: Arc<crate::vars::ReadMap>,
    pub(super) shadowed: BTreeSet<String>,
}

impl Answering {
    pub(super) fn contains(&self, name: &str) -> bool {
        self.gathered.contains_key(name) && !self.shadowed.contains(name)
    }

    /// The names, for a merge that leaves them out.
    fn names(&self) -> BTreeSet<String> {
        let names = self
            .gathered
            .keys()
            .filter(|name| !self.shadowed.contains(*name));
        names.cloned().collect()
    }
}

/// What the store holds for one host, as [`VarStore::host_sources`](super::VarStore) reads it.
#[derive(Debug)]
pub struct HostSources {
    pub(super) base: Recipe,
    pub(super) included: Option<Arc<VarsFiles>>,
    pub(super) facts: Option<Arc<Tagged>>,
    pub(super) extra: Tagged,
    pub(super) magic: Map<String, Value>,
    /// The names of `magic` that carry a name a managed host sent.
    pub(super) data_magic: Vec<&'static str>,
    /// The gathered facts that beat the layers below `play_vars`.
    pub(super) answering: Answering,
    pub(super) shared: Arc<crate::vars::ReadMap>,
    pub(super) data_lists: Arc<BTreeSet<String>>,
    pub(super) gathered: Arc<crate::vars::ReadMap>,
    /// The gathered facts that answer with tags, left out of `gathered`.
    pub(super) tagged_facts: Tagged,
}

impl HostSources {
    /// The host's layers, in precedence order, lowest first.
    pub fn layer(self, scope: &Scope) -> Layers {
        let mut map = Tagged::default();
        // The inventory's layers and the role's defaults stay where the store holds them, read
        // under the map, so a task does not copy every group variable of its host. Only a value
        // that holds a template the task resolves comes into the map. Merging mappings under
        // `hash_behaviour = merge` needs them merged.
        let lower = self.base.layers().map(|mut lower| {
            lower.push(scope.role_defaults.clone());
            lower
        });
        if let Some(lower) = &lower {
            self.templated_into(&mut map, lower);
        } else {
            let answering = self.answering.names();
            map.extend_except(&scope.role_defaults, &answering);
            map.extend_except(&self.base.build(), &answering);
        }
        map.extend(&self.tagged_facts);
        map.extend(&scope.play_vars);
        // The plain half of the `vars_files` is read after this map, so a name it holds leaves
        // the layers below it here, and every layer above it lands in the map.
        let files = Arc::clone(&scope.vars_files.plain);
        if !files.is_empty() {
            map.retain(|name, _| !files.contains_key(name));
        }
        map.extend(&scope.vars_files.templated);
        map.extend(&scope.role_vars);
        map.extend(&scope.task_vars);
        // `include_vars` the same way: the half no render changes is read after this map, with
        // the `vars_files` under it, so a name it holds leaves the layers below it here.
        if let Some(included) = &self.included {
            if !included.plain.is_empty() {
                map.retain(|name, _| !included.plain.contains_key(name));
            }
            map.extend(&included.templated);
        }
        // The host's `set_fact`s and registered results the same way, read after this map, so
        // a task does not copy every result its host registered. Only a value that holds a
        // template the task resolves comes into the map, as for the layers below. Under
        // `hash_behaviour = merge` they merge with the mappings below them, which needs them in
        // the map.
        let facts = self.facts.filter(|facts| !facts.is_empty());
        let facts = match facts {
            Some(facts) if lower.is_some() => {
                map.retain(|name, _| !facts.contains_key(name));
                for (name, value) in facts.iter() {
                    let tree = facts.tree(name);
                    if crate::template::holds_trusted_template(value, tree) {
                        map.insert(name.clone(), value.clone(), tree.cloned());
                    }
                }
                Some(facts)
            }
            Some(facts) => {
                map.extend(&facts);
                None
            }
            None => None,
        };
        map.extend(&scope.role_params);
        map.extend(&self.extra);
        for (name, value) in self.magic {
            map.insert(name, value, None);
        }
        for name in self.data_magic {
            map.mark_from_host(name);
        }
        crate::profile::count(crate::profile::Counter::LayersBuilt, 1);
        crate::profile::count(
            crate::profile::Counter::LayersEntries,
            u64::try_from(map.len()).unwrap_or(u64::MAX),
        );
        let files = match self.included.as_ref().map(|i| &i.plain) {
            None => files,
            Some(plain) if plain.is_empty() => files,
            Some(plain) if files.is_empty() => Arc::clone(plain),
            Some(plain) => {
                let mut both = Tagged::clone(&files);
                both.extend(plain);
                Arc::new(both)
            }
        };
        let mut below: Vec<Tagged> = facts.iter().map(|facts| Tagged::clone(facts)).collect();
        below.push(Tagged::clone(&files));
        below.extend(lower.into_iter().flatten());
        Layers {
            map,
            shared: self.shared,
            data_lists: self.data_lists,
            facts: self.gathered,
            below: Stack::new(below),
        }
    }

    /// Writes into `map` each name of `lower`, top first, whose value there holds a template a
    /// render resolves: the layer under the map is read as it is, with nothing to resolve.
    fn templated_into(&self, map: &mut Tagged, lower: &[Tagged]) {
        let mut seen = std::collections::HashSet::new();
        for layer in lower {
            for (name, value) in layer.iter() {
                if !seen.insert(name.as_str()) || self.answering.contains(name) {
                    continue;
                }
                let tree = layer.tree(name);
                if crate::template::holds_trusted_template(value, tree) {
                    map.insert(name.clone(), value.clone(), tree.cloned());
                }
            }
        }
    }
}
