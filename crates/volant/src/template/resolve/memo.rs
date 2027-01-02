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
//! read with its tags and the layer it came from, in one keyed 128-bit hash.
//!
//! The table is bounded in bytes, oldest out first, and emptied at each play: what a play
//! rendered over its own variables seldom serves the next one.

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, Hash, Hasher, RandomState};
use std::sync::{Arc, Mutex, PoisonError};

use crate::value::Value;

use super::super::connection::{Reach, reach_in};
use super::super::context::Vars;
use super::super::vm::{TemplateReads, holds_trusted_template};
use crate::tags::{Children, TagTree, Tagged};

/// What the kept values may hold, as [`size`] counts it.
const BUDGET: usize = 64 << 20;

/// A value larger than this is rendered again rather than kept: it would push out many others.
const MAX_VALUE: usize = BUDGET / 16;

/// What an entry costs besides its value.
const ENTRY: usize = 128;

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
/// The key of a render, and the layers it names by their address, held so that no other values
/// take that address while the key is in use.
pub(super) struct Key {
    hash: u128,
    layers: Vec<Tagged>,
}

pub(super) struct Rendered {
    pub(super) value: Value,
    pub(super) tree: Option<TagTree>,
    pub(super) from_host: bool,
    /// The template value of `value`, made at the first read of a map it was written into.
    pub(super) converted: Slot,
}

/// Where a kept render's template value is made once.
pub(super) type Slot = Arc<std::sync::OnceLock<minijinja::Value>>;

pub(in crate::template) struct Memo {
    /// The run's key for the hash, so a text cannot be written to collide with another.
    key: [u8; 32],
    table: Mutex<Table>,
}

#[derive(Default)]
struct Table {
    /// Each render with its cost and the layers its key names by address.
    kept: HashMap<u128, (Arc<Rendered>, usize, Vec<Tagged>)>,
    /// The keys in the order they were kept.
    order: VecDeque<u128>,
    bytes: usize,
}

impl Default for Memo {
    fn default() -> Self {
        let mut key = [0; 32];
        for (i, part) in key.chunks_mut(8).enumerate() {
            part.copy_from_slice(&RandomState::new().hash_one(i).to_le_bytes());
        }
        Self {
            key,
            table: Mutex::default(),
        }
    }
}

impl Memo {
    pub(super) fn get(&self, key: &Key) -> Option<Arc<Rendered>> {
        let table = self.table.lock().unwrap_or_else(PoisonError::into_inner);
        table.kept.get(&key.hash).map(|(kept, ..)| Arc::clone(kept))
    }

    pub(super) fn keep(&self, key: Key, rendered: Rendered) {
        let cost = ENTRY + size(&rendered.value);
        if cost > MAX_VALUE {
            return;
        }
        let rendered = Arc::new(rendered);
        let mut table = self.table.lock().unwrap_or_else(PoisonError::into_inner);
        while table.bytes + cost > BUDGET
            && let Some(oldest) = table.order.pop_front()
        {
            if let Some((_, freed, _)) = table.kept.remove(&oldest) {
                table.bytes -= freed;
            }
        }
        let Key { hash, layers } = key;
        if let Some((_, replaced, _)) = table.kept.insert(hash, (rendered, cost, layers)) {
            table.bytes -= replaced;
        } else {
            table.order.push_back(hash);
        }
        table.bytes += cost;
    }

    /// Forgets every render: a new play renders over other variables.
    pub(in crate::template) fn clear(&self) {
        *self.table.lock().unwrap_or_else(PoisonError::into_inner) = Table::default();
    }

    /// The key of rendering `text`, tagged `tree`, over the layers of `vars`, or `None` when the
    /// render must run. A variable the text reads that holds a template of its own is keyed by
    /// its text and what that reads in turn, as `reads_of` finds it: a chain of variables is
    /// kept whole, where keying stopped at the first template and the chain was rendered again
    /// for every task. `nested` keeps the hash of each such variable for the pass over `vars`.
    pub(super) fn key(
        &self,
        text: &str,
        tree: Option<&TagTree>,
        reads: &TemplateReads,
        vars: &Vars<'_>,
        nested: &Nested<'_>,
    ) -> Option<Key> {
        if crate::tags::any_deprecated() {
            return None;
        }
        let h = &mut Keyed(blake3::Hasher::new_keyed(&self.key));
        let mut layers = Vec::new();
        self.hash_render(text, tree, reads, vars, nested, (h, &mut layers), 0)?;
        let mut out = [0; 16];
        out.copy_from_slice(&h.0.finalize().as_bytes()[..16]);
        Some(Key {
            hash: u128::from_le_bytes(out),
            layers,
        })
    }

    /// Hashes `text`, `tree` and every value `reads` names. `None` when a render of it must run.
    #[allow(clippy::too_many_arguments)]
    fn hash_render(
        &self,
        text: &str,
        tree: Option<&TagTree>,
        reads: &TemplateReads,
        vars: &Vars<'_>,
        nested: &Nested<'_>,
        (h, layers): (&mut Keyed, &mut Vec<Tagged>),
        depth: usize,
    ) -> Option<()> {
        if reads.dynamic || !reads.pure {
            return None;
        }
        text.hash(h);
        hash_tree(tree, h);
        for name in &reads.names {
            if NOT_KEPT.contains(&name.as_str())
                || name.starts_with("__volant_")
                || name.contains("::")
            {
                return None;
            }
            // The value is not the same for every template that reads it: see `connection`.
            let reach = reach_in(vars, name);
            if reach != Reach::None {
                nested.reach.set(nested.reach.get().max(reach));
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
                    let (sub, held) = self.nested_hash(name, value, tree, vars, nested, depth)?;
                    name.hash(h);
                    h.write_u8(7);
                    h.write(&sub);
                    layers.extend(held);
                    continue;
                }
                (4, Some(value), tree)
            } else if let Some(layer) = vars.base.and_then(|b| b.held_layer_of(name))
                && layer
                    .get(name)
                    .is_some_and(|v| v.is_array() || v.is_object())
            {
                // A list or mapping of a layer the store holds is keyed by the layer's identity,
                // not hashed whole for every task of every host. The key holds the layer, so its
                // address names these values for as long as the key lives: a write to a held
                // layer copies it first.
                name.hash(h);
                h.write_u8(8);
                h.write_usize(Arc::as_ptr(layer.shared_values()) as usize);
                h.write_usize(Arc::as_ptr(layer.tags()) as usize);
                layers.push(layer.clone());
                continue;
            } else if let Some(value) = vars.base.and_then(|b| b.get(name)) {
                (5, Some(value), vars.base.and_then(|b| b.tree(name)))
            } else {
                (6, None, None)
            };
            name.hash(h);
            h.write_u8(layer);
            if let Some(value) = value {
                hash_value(value, h);
            }
            hash_tree(tree, h);
        }
        Some(())
    }

    /// The hash of the variable `name`, which holds the template `value`: found once per pass.
    fn nested_hash(
        &self,
        name: &str,
        value: &Value,
        tree: Option<&TagTree>,
        vars: &Vars<'_>,
        nested: &Nested<'_>,
        depth: usize,
    ) -> Option<Nest> {
        if let Some((known, reach)) = nested.hashes.borrow().get(name) {
            nested.reach.set(nested.reach.get().max(*reach));
            return known.clone();
        }
        // Marked first: a variable that reads itself, through others or not, is rendered.
        nested
            .hashes
            .borrow_mut()
            .insert(name.to_string(), (None, Reach::None));
        let before = nested.reach.replace(Reach::None);
        let found = match value {
            Value::String(text) if depth < MAX_DEPTH => (nested.reads_of)(text).and_then(|reads| {
                let h = &mut Keyed(blake3::Hasher::new_keyed(&self.key));
                let mut layers = Vec::new();
                self.hash_render(
                    text,
                    tree,
                    &reads,
                    vars,
                    nested,
                    (h, &mut layers),
                    depth + 1,
                )?;
                Some((*h.0.finalize().as_bytes(), layers))
            }),
            _ => None,
        };
        nested
            .hashes
            .borrow_mut()
            .insert(name.to_string(), (found.clone(), nested.reach.get()));
        nested.reach.set(nested.reach.get().max(before));
        found
    }
}

/// How deep a key follows variables into the variables they read: past it, they are rendered.
const MAX_DEPTH: usize = 64;

/// What a pass over one map knows of the variables in it that hold a template: what a text
/// reads, and the hash of each variable a key followed into.
pub(super) struct Nested<'a> {
    pub(super) reads_of: &'a dyn Fn(&str) -> Option<Arc<TemplateReads>>,
    hashes: std::cell::RefCell<HashMap<String, (Option<Nest>, Reach)>>,
    /// What the key being made reached of the connection names, which leaves it without a hash.
    pub(super) reach: std::cell::Cell<Reach>,
}

impl<'a> Nested<'a> {
    pub(super) fn new(reads_of: &'a dyn Fn(&str) -> Option<Arc<TemplateReads>>) -> Self {
        Self {
            reads_of,
            hashes: std::cell::RefCell::default(),
            reach: std::cell::Cell::default(),
        }
    }
}

/// The hash of a variable a key followed into, and the layers it names by address.
type Nest = ([u8; 32], Vec<Tagged>);

/// A keyed BLAKE3 hash fed through `Hash`: one pass, 128 bits kept.
struct Keyed(blake3::Hasher);

impl Hasher for Keyed {
    fn finish(&self) -> u64 {
        let mut out = [0; 8];
        out.copy_from_slice(&self.0.finalize().as_bytes()[..8]);
        u64::from_le_bytes(out)
    }

    fn write(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }
}

/// About what `value` holds in memory: its text, and a node's worth for every value.
fn size(value: &Value) -> usize {
    32 + match value {
        Value::String(s) => s.len(),
        Value::Array(items) => items.iter().map(size).sum(),
        Value::Object(map) => map.iter().map(|(k, v)| k.len() + size(v)).sum(),
        _ => 0,
    }
}

fn hash_value(value: &Value, h: &mut Keyed) {
    match value {
        Value::Null => h.write_u8(0),
        Value::Bool(b) => {
            h.write_u8(1);
            h.write_u8(u8::from(*b));
        }
        Value::Number(n) => {
            h.write_u8(2);
            n.text().hash(h);
        }
        Value::String(s) => {
            h.write_u8(3);
            s.hash(h);
        }
        Value::Array(items) => {
            h.write_u8(4);
            h.write_usize(items.len());
            items.iter().for_each(|item| hash_value(item, h));
        }
        Value::Object(map) => {
            h.write_u8(5);
            h.write_usize(map.len());
            for (key, item) in map.iter() {
                key.hash(h);
                hash_value(item, h);
            }
        }
    }
}

fn hash_tree(tree: Option<&TagTree>, h: &mut Keyed) {
    match tree {
        None => h.write_u8(0),
        Some(TagTree::Leaf(id)) => {
            h.write_u8(1);
            id.hash(h);
        }
        Some(TagTree::Node(id, children)) => {
            h.write_u8(2);
            id.hash(h);
            match children {
                Children::Map(entries) => {
                    h.write_usize(entries.len());
                    for (key, kid) in entries.iter() {
                        key.hash(h);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn rendered(bytes: usize) -> Rendered {
        Rendered {
            value: Value::from("x".repeat(bytes)),
            tree: None,
            from_host: false,
            converted: Slot::default(),
        }
    }

    /// A map the memo answers for shares the conversion a read of an earlier one made.
    #[test]
    fn a_kept_render_is_converted_once_for_every_map() {
        let t = crate::testing::templar();
        let map = crate::testing::written(&crate::value::json!({
            "base": {"a": 1},
            "derived": "{{ base | combine({'b': 2}) }}",
        }));
        let first = t.resolve_vars(&map);
        assert_eq!(
            t.render("{{ derived.b }}", &first).unwrap(),
            crate::value::json!(2)
        );
        let mut second = t.resolve_vars(&map);
        second.insert("environment".into(), crate::value::json!([]), None);
        assert!(second.conversions().contains("derived"));
        second.insert("derived".into(), crate::value::json!(1), None);
        assert!(!second.conversions().contains("derived"));
    }

    /// The table keeps the latest renders within its budget, never one too large to keep, and
    /// nothing once a play starts.
    #[test]
    fn the_memo_stays_within_its_budget() {
        let memo = Memo::default();
        let key = |hash| Key {
            hash,
            layers: Vec::new(),
        };
        memo.keep(key(0), rendered(MAX_VALUE));
        assert!(memo.get(&key(0)).is_none());
        let each = MAX_VALUE / 2;
        for hash in 1..=40 {
            memo.keep(key(hash), rendered(each));
        }
        assert!(memo.table.lock().unwrap().bytes <= BUDGET);
        assert!(memo.get(&key(1)).is_none());
        assert!(memo.get(&key(40)).is_some());
        memo.clear();
        assert!(memo.get(&key(40)).is_none());
    }

    /// A mapping of a layer the store holds is keyed by the layer, which the key holds: the
    /// same layer answers from the memo, a copy of it does not.
    #[test]
    fn a_held_layer_is_keyed_by_itself() {
        let t = crate::testing::templar();
        let layer = crate::testing::written(&crate::value::json!({"cfg": {"a": 1}}));
        let stack = crate::tags::Stack::new(vec![layer.clone()]);
        let map = crate::testing::written(&crate::value::json!({"x": "{{ cfg.a }}"}));
        let vars = |base| Vars {
            base: Some(base),
            ..Vars::from(&map)
        };
        let held = Arc::strong_count(layer.shared_values());
        assert_eq!(
            t.resolve_vars(vars(&stack)).get("x"),
            Some(&crate::value::json!(1))
        );
        assert!(Arc::strong_count(layer.shared_values()) > held);
        assert_eq!(
            t.resolve_vars(vars(&stack)).get("x"),
            Some(&crate::value::json!(1))
        );
        assert_eq!(t.memo().table.lock().unwrap().kept.len(), 1);
        let copy = crate::testing::written(&crate::value::json!({"cfg": {"a": 1}}));
        let other = crate::tags::Stack::new(vec![copy]);
        assert_eq!(
            t.resolve_vars(vars(&other)).get("x"),
            Some(&crate::value::json!(1))
        );
        assert_eq!(t.memo().table.lock().unwrap().kept.len(), 2);
    }

    /// A chain of variables is kept whole: a second resolve of the same map renders nothing.
    #[test]
    fn a_chain_of_variables_is_kept_whole() {
        let t = crate::testing::templar();
        let map = crate::testing::written(&crate::value::json!({
            "base": "b",
            "a0": "{{ base }}",
            "a1": "{{ a0 }}-y",
            "a2": "{{ a1 }}-y",
        }));
        let first = t.resolve_vars(&map);
        assert_eq!(first.get("a2"), Some(&crate::value::json!("b-y-y")));
        assert_eq!(t.memo().table.lock().unwrap().kept.len(), 3);
        let other = crate::testing::written(&crate::value::json!({
            "base": "c", "a0": "{{ base }}", "a1": "{{ a0 }}-y", "a2": "{{ a1 }}-y",
        }));
        assert_eq!(
            t.resolve_vars(&other).get("a2"),
            Some(&crate::value::json!("c-y-y"))
        );
    }
}
