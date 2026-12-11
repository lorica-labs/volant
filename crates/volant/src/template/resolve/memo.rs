// SPDX-License-Identifier: GPL-3.0-or-later
//! What a variable's template rendered to, kept for the next host or task that renders the same
//! text over the same values.
//!
//! Every task resolves every variable of its host that holds a template, and a play's variables
//! are the same on every host: a thousand hosts rendered the same `{{ app_dir }}/conf` a thousand
//! times for each task, which was most of the run's time. A render is kept only when nothing but
//! its text and what it reads decides it: what it reads is named in its code, holds no template
//! of its own, and no call it makes can answer differently twice (no lookup, no clock, no random,
//! no filter or test outside a list of pure ones). The key is the text, its tags and every value
//! read with its tags and the layer it came from, hashed twice with two independent keys.

use std::collections::HashMap;
use std::hash::{BuildHasher, Hash, Hasher, RandomState};
use std::sync::{Mutex, PoisonError};

use serde_json::Value;

use super::super::context::Vars;
use super::super::vm::{TemplateReads, holds_trusted_template};
use crate::tags::{Children, TagTree};

/// Entries kept before the table starts over.
const MAX_KEPT: usize = 16_384;

/// Names a render must not be kept for: views that read other hosts or the whole map, a name
/// whose read warns, and the loop's own view.
const NOT_KEPT: [&str; 5] = [
    "hostvars",
    "vars",
    "play_hosts",
    "ansible_loop",
    "ansible_playbook_python",
];

/// What a render gave: its value, the tags of its result, and whether it read what a managed
/// host sent.
#[derive(Clone)]
pub(super) struct Rendered {
    pub(super) value: Value,
    pub(super) tree: Option<TagTree>,
    pub(super) from_host: bool,
}

pub(in crate::template) struct Memo {
    keys: (RandomState, RandomState),
    table: Mutex<HashMap<(u64, u64), Rendered>>,
}

impl Default for Memo {
    fn default() -> Self {
        Self {
            keys: (RandomState::new(), RandomState::new()),
            table: Mutex::new(HashMap::new()),
        }
    }
}

impl Memo {
    pub(super) fn get(&self, key: (u64, u64)) -> Option<Rendered> {
        self.table
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .cloned()
    }

    pub(super) fn keep(&self, key: (u64, u64), rendered: Rendered) {
        let mut table = self.table.lock().unwrap_or_else(PoisonError::into_inner);
        if table.len() >= MAX_KEPT {
            table.clear();
        }
        table.insert(key, rendered);
    }

    /// The key of rendering `text`, tagged `tree`, over the layers of `vars`, or `None` when the
    /// render must run.
    pub(super) fn key(
        &self,
        text: &str,
        tree: Option<&TagTree>,
        reads: &TemplateReads,
        vars: &Vars<'_>,
    ) -> Option<(u64, u64)> {
        if reads.dynamic || !reads.pure || crate::tags::any_deprecated() {
            return None;
        }
        let mut first = self.keys.0.build_hasher();
        let mut second = self.keys.1.build_hasher();
        let mut both = |write: &dyn Fn(&mut dyn Hasher)| {
            write(&mut first);
            write(&mut second);
        };
        both(&|h| {
            text.hash(&mut Wrap(h));
            hash_tree(tree, h);
        });
        for name in &reads.names {
            if NOT_KEPT.contains(&name.as_str())
                || name.starts_with("__volant_")
                || name.contains("::")
            {
                return None;
            }
            // The layers in the order a render reads them.
            let (layer, value, tree) = if let Some(value) = vars.shared.and_then(|s| s.get(name)) {
                let listed = vars.data_lists.is_some_and(|d| d.contains(name));
                (if listed { 1u8 } else { 2 }, Some(value), None)
            } else if let Some(value) = vars.facts.and_then(|f| f.get(name)) {
                (3, Some(value), None)
            } else if let Some(value) = vars.map.get(name) {
                let tree = vars.tags.and_then(|tags| tags.get(name));
                if holds_trusted_template(value, tree) {
                    return None;
                }
                (4, Some(value), tree)
            } else if let Some(value) = vars.base.and_then(|b| b.get(name)) {
                (5, Some(value), vars.base.and_then(|b| b.tree(name)))
            } else {
                (6, None, None)
            };
            both(&|h| {
                name.hash(&mut Wrap(h));
                h.write_u8(layer);
                if let Some(value) = value {
                    hash_value(value, h);
                }
                hash_tree(tree, h);
            });
        }
        Some((first.finish(), second.finish()))
    }
}

/// A `&mut dyn Hasher` as a `Hasher`, for `Hash::hash`.
struct Wrap<'a>(&'a mut dyn Hasher);

impl Hasher for Wrap<'_> {
    fn finish(&self) -> u64 {
        self.0.finish()
    }

    fn write(&mut self, bytes: &[u8]) {
        self.0.write(bytes);
    }
}

fn hash_value(value: &Value, h: &mut dyn Hasher) {
    match value {
        Value::Null => h.write_u8(0),
        Value::Bool(b) => {
            h.write_u8(1);
            h.write_u8(u8::from(*b));
        }
        Value::Number(n) => {
            h.write_u8(2);
            n.to_string().hash(&mut Wrap(h));
        }
        Value::String(s) => {
            h.write_u8(3);
            s.hash(&mut Wrap(h));
        }
        Value::Array(items) => {
            h.write_u8(4);
            h.write_usize(items.len());
            items.iter().for_each(|item| hash_value(item, h));
        }
        Value::Object(map) => {
            h.write_u8(5);
            h.write_usize(map.len());
            for (key, item) in map {
                key.hash(&mut Wrap(h));
                hash_value(item, h);
            }
        }
    }
}

fn hash_tree(tree: Option<&TagTree>, h: &mut dyn Hasher) {
    match tree {
        None => h.write_u8(0),
        Some(TagTree::Leaf(id)) => {
            h.write_u8(1);
            id.hash(&mut Wrap(h));
        }
        Some(TagTree::Node(id, children)) => {
            h.write_u8(2);
            id.hash(&mut Wrap(h));
            match children {
                Children::Map(entries) => {
                    h.write_usize(entries.len());
                    for (key, kid) in entries.iter() {
                        key.hash(&mut Wrap(h));
                        hash_tree(Some(kid), h);
                    }
                }
                Children::Seq(entries) => {
                    h.write_usize(entries.len());
                    for (at, kid) in entries {
                        h.write_usize(*at);
                        hash_tree(Some(kid), h);
                    }
                }
            }
        }
    }
}
