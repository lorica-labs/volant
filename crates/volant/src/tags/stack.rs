// SPDX-License-Identifier: GPL-3.0-or-later
//! Layers of variables read as one: a name reads from the first layer, top first, that holds
//! it. The layers are shared with the store, so a host's task reads its group variables where
//! they are instead of copying them into its own map for each task.

use std::sync::Arc;

use crate::value::{Map, Value};

use super::{TagTree, Tagged};

#[derive(Debug, Clone, Default)]
pub struct Stack {
    /// What was written over the layers, read first.
    own: Tagged,
    /// Top first.
    layers: Arc<Vec<Tagged>>,
}

impl Stack {
    /// `layers`, top first.
    pub fn new(layers: Vec<Tagged>) -> Self {
        Self {
            own: Tagged::default(),
            layers: Arc::new(layers.into_iter().filter(|l| !l.is_empty()).collect()),
        }
    }

    /// The layer `key` reads from.
    pub fn layer_of(&self, key: &str) -> Option<&Tagged> {
        std::iter::once(&self.own)
            .chain(self.layers.iter())
            .find(|layer| layer.contains_key(key))
    }

    /// The layer as the store holds it that `key` reads from: `None` when nothing holds `key`
    /// or a write over the layers answers for it.
    pub fn held_layer_of(&self, key: &str) -> Option<&Tagged> {
        if self.own.contains_key(key) {
            return None;
        }
        self.layers.iter().find(|layer| layer.contains_key(key))
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.layer_of(key)?.get(key)
    }

    pub fn tree(&self, key: &str) -> Option<&TagTree> {
        self.layer_of(key)?.tree(key)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.layer_of(key).is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.own.is_empty() && self.layers.is_empty()
    }

    /// Writes `name` over every layer.
    pub fn insert(&mut self, name: String, value: Value, tree: Option<TagTree>) {
        self.own.insert(name, value, tree);
    }

    /// Every name once, in the order a merge of the layers, bottom first, lists them.
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        let mut seen = std::collections::HashSet::new();
        self.layers
            .iter()
            .rev()
            .chain(std::iter::once(&self.own))
            .flat_map(|layer| layer.keys())
            .filter(move |name| seen.insert(name.as_str()))
    }

    /// The layers laid into one, bottom first.
    pub fn merged(&self) -> Tagged {
        let mut all = Tagged::default();
        for layer in self.layers.iter().rev() {
            all.extend(layer);
        }
        all.extend(&self.own);
        all
    }

    /// [`Stack::merged`], its values only.
    pub fn merged_values(&self) -> Map<String, Value> {
        self.merged().into_values()
    }
}
