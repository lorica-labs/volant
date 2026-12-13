// SPDX-License-Identifier: GPL-3.0-or-later
//! A host's variables as the steps that lay them. A step holds the layer it lays, shared with
//! the store, so a recipe costs a pointer per layer, and a `hostvars` entry kept as one is built
//! only when something reads it: building every host's entry up front copied every host's
//! group variables for the whole play.

use std::sync::Arc;

use serde_json::{Map, Value};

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
    Remove(&'static str),
    MarkFromHost(String),
    FromHost(Arc<Map<String, Value>>),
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

    pub fn remove(&mut self, name: &'static str) {
        self.steps.push(Step::Remove(name));
    }

    pub fn mark_from_host(&mut self, name: &str) {
        self.steps.push(Step::MarkFromHost(name.to_string()));
    }

    /// Writes each of `values` as a value a managed host sent.
    pub fn insert_all_from_host(&mut self, values: &Arc<Map<String, Value>>) {
        self.steps.push(Step::FromHost(Arc::clone(values)));
    }

    pub fn extend_untagged(&mut self, values: Arc<Map<String, Value>>) {
        self.steps.push(Step::Untagged(values));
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
                Step::Remove(name) => {
                    vars.remove(name);
                }
                Step::MarkFromHost(name) => vars.mark_from_host(name),
                Step::FromHost(values) => {
                    for (name, value) in &**values {
                        vars.insert_from_host(name.clone(), value.clone());
                    }
                }
                Step::Untagged(values) => vars.extend_untagged(values),
            }
        }
        vars
    }
}
