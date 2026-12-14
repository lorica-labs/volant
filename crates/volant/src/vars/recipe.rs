// SPDX-License-Identifier: GPL-3.0-or-later
//! A host's variables as the steps that lay them. A step holds the layer it lays, shared with
//! the store, so a recipe costs a pointer per layer, and a `hostvars` entry kept as one is built
//! only when something reads it: building every host's entry up front copied every host's
//! group variables for the whole play.

use std::sync::Arc;

use crate::value::{Map, Value};

use crate::tags::{TagTree, Tagged};

#[derive(Debug, Clone, Default)]
pub struct Recipe {
    steps: Vec<Step>,
}

#[derive(Debug, Clone)]
enum Step {
    Extend(Tagged),
    Overlay(Tagged),
    Insert(String, Value, Option<TagTree>),
    MarkFromHost(String),
    FromHost(Arc<crate::vars::ReadMap>),
    Untagged(Arc<Map<String, Value>>),
}

impl Recipe {
    pub fn extend(&mut self, layer: &Tagged) {
        if !layer.is_empty() {
            self.steps.push(Step::Extend(layer.clone()));
        }
    }

    pub fn overlay(&mut self, layer: &Tagged) {
        if !layer.is_empty() {
            self.steps.push(Step::Overlay(layer.clone()));
        }
    }

    pub fn insert(&mut self, name: String, value: Value, tree: Option<TagTree>) {
        self.steps.push(Step::Insert(name, value, tree));
    }

    pub fn mark_from_host(&mut self, name: &str) {
        self.steps.push(Step::MarkFromHost(name.to_string()));
    }

    /// Writes each of `values` as a value a managed host sent.
    pub fn insert_all_from_host(&mut self, values: &Arc<crate::vars::ReadMap>) {
        self.steps.push(Step::FromHost(Arc::clone(values)));
    }

    pub fn extend_untagged(&mut self, values: Arc<Map<String, Value>>) {
        self.steps.push(Step::Untagged(values));
    }

    /// The layers the steps lay, top first, each shared with the store where a step holds one:
    /// what [`Recipe::build`] merges, left apart. None when a step does more than lay a layer
    /// over the others: merging mappings under `hash_behaviour = merge`, or writing what a
    /// managed host sent.
    pub fn layers(&self) -> Option<Vec<Tagged>> {
        if crate::vars::hash_merge() {
            return None;
        }
        let mut layers: Vec<Tagged> = Vec::new();
        for step in &self.steps {
            match step {
                Step::Extend(layer) | Step::Overlay(layer) => layers.push(layer.clone()),
                Step::Insert(name, value, tree) => {
                    let mut one = Tagged::default();
                    one.insert(name.clone(), value.clone(), tree.clone());
                    layers.push(one);
                }
                Step::MarkFromHost(name) => {
                    let Some(below) = layers.iter().rev().find(|l| l.contains_key(name)) else {
                        continue;
                    };
                    let mut one = Tagged::default();
                    let value = below.get(name).cloned().unwrap_or_default();
                    one.insert(name.clone(), value, below.tree(name).cloned());
                    one.mark_from_host(name);
                    layers.push(one);
                }
                Step::FromHost(_) | Step::Untagged(_) => return None,
            }
        }
        layers.reverse();
        Some(layers)
    }

    pub fn build(&self) -> Tagged {
        let mut vars = Tagged::default();
        for step in &self.steps {
            match step {
                Step::Extend(layer) => vars.extend(layer),
                Step::Overlay(layer) => vars.overlay(layer),
                Step::Insert(name, value, tree) => {
                    vars.insert(name.clone(), value.clone(), tree.clone());
                }
                Step::MarkFromHost(name) => vars.mark_from_host(name),
                Step::FromHost(values) => {
                    for (name, value) in values.iter() {
                        vars.insert_from_host(name.clone(), value.clone());
                    }
                }
                Step::Untagged(values) => vars.extend_untagged(values),
            }
        }
        vars
    }
}
