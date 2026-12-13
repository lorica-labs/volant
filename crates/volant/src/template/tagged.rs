// SPDX-License-Identifier: GPL-3.0-or-later
//! The tags of the values one render reads, kept by the address of each value's allocation.
//!
//! A string converted with its tags is an `Arc<str>`, and a list or a mapping an `Arc`'d object:
//! a render that passes one through hands out the same allocation, so its address finds its tags
//! again. A value an operation builds is a new allocation and has none, as in Python.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Arc, Mutex, PoisonError};

use minijinja::Value;
use minijinja::value::ValueKind;

use crate::tags::{Children, OriginId, TagMap, TagSet, TagSetId, TagTree};

/// What `Value::from_pairs` builds with the `preserve_order` feature.
type Mapping = indexmap::IndexMap<Value, Value>;

/// A number by kind and bits: integers apart from floats.
type NumberKey = (bool, u128);

/// Hashes an address or a number with one multiplication: the keys are never chosen by a
/// playbook, so they need no protection from collisions made on purpose.
#[derive(Default)]
struct KeyHasher(u64);

impl Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(u64::from(b));
        }
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }

    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }
}

type Keyed<K, V> = HashMap<K, V, BuildHasherDefault<KeyHasher>>;

#[derive(Debug, Default)]
pub(crate) struct TagRegistry {
    /// By address, with a clone that keeps the allocation alive, so that no other value takes
    /// its address while the render runs.
    held: Mutex<Keyed<usize, (TagSetId, Value)>>,
    /// Numbers have no allocation, so they are keyed by value, and a number two different sets
    /// meet in one render has none: `x: 1` and `y: 1` written on two lines leave `1` untagged.
    /// The ceiling of keying by value; the way past it is a tagged number type of its own.
    numbers: Mutex<Keyed<NumberKey, Option<TagSetId>>>,
    /// The variables read and not yet held above, each with the map and the index of its tree. A
    /// render rarely asks for a tag, and holding every part of a large variable on every read
    /// would cost more memory than the variable: only a question walks them.
    pending: Mutex<Vec<(Value, Arc<TagMap>, usize)>>,
}

impl TagRegistry {
    /// The template value of `value`, a result, with `tree` as its tags.
    pub(super) fn keeping(&self, value: &serde_json::Value, tree: Option<&TagTree>) -> Value {
        let out = built(value, tree);
        if let Some(tree) = tree {
            self.settle();
            self.hold_tree(&out, tree);
        }
        out
    }

    /// Notes that a render read `value`, the variable at `index` of `tags`.
    fn read(&self, value: &Value, tags: &Arc<TagMap>, index: usize) {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((value.clone(), Arc::clone(tags), index));
    }

    pub(crate) fn tag(&self, value: &Value, id: TagSetId) {
        self.settle();
        self.hold(value, id);
    }

    /// Holds what the reads so far left pending, in the order they were read.
    fn settle(&self) {
        let pending =
            std::mem::take(&mut *self.pending.lock().unwrap_or_else(PoisonError::into_inner));
        for (value, tags, index) in pending {
            if let Some((_, tree)) = tags.get_index(index) {
                self.hold_tree(&value, tree);
            }
        }
    }

    fn hold_tree(&self, value: &Value, tree: &TagTree) {
        self.hold(value, tree.own());
        match tree {
            TagTree::Leaf(_) => {}
            TagTree::Node(_, Children::Seq(kids)) => {
                let Some(items) = value.downcast_object_ref::<Vec<Value>>() else {
                    return;
                };
                for (i, kid) in kids {
                    if let Some(item) = items.get(*i) {
                        self.hold_tree(item, kid);
                    }
                }
            }
            TagTree::Node(_, Children::Map(kids)) => {
                let Some(map) = value.downcast_object_ref::<Mapping>() else {
                    return;
                };
                for (name, kid) in kids {
                    if let Some(item) = map.get(&Value::from(name.as_str())) {
                        self.hold_tree(item, kid);
                    }
                }
            }
        }
    }

    fn hold(&self, value: &Value, id: TagSetId) {
        if id.is_none() {
            return;
        }
        if let Some(key) = number_key(value) {
            let mut numbers = self.numbers.lock().unwrap_or_else(PoisonError::into_inner);
            let entry = numbers.entry(key).or_insert(Some(id));
            if *entry != Some(id) {
                *entry = None;
            }
        } else if let Some(at) = address(value) {
            self.held
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(at, (id, value.clone()));
        }
    }

    pub(crate) fn tags_of(&self, value: &Value) -> TagSetId {
        self.settle();
        self.held_tags(value)
    }

    fn held_tags(&self, value: &Value) -> TagSetId {
        let found = if let Some(key) = number_key(value) {
            self.numbers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&key)
                .copied()
                .flatten()
        } else {
            address(value).and_then(|at| {
                self.held
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&at)
                    .map(|(id, _)| *id)
            })
        };
        found.unwrap_or(TagSetId::NONE)
    }

    fn is_empty(&self) -> bool {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
            && self
                .numbers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_empty()
    }

    /// The tags of `value` and of what it holds, as far as this render knows them.
    pub(crate) fn tree_of(&self, value: &Value) -> Option<TagTree> {
        self.settle();
        if self.is_empty() {
            return None;
        }
        self.walk(value)
    }

    fn walk(&self, value: &Value) -> Option<TagTree> {
        let own = self.held_tags(value);
        let children = if let Some(items) = value.downcast_object_ref::<Vec<Value>>() {
            let kids: Vec<_> = items
                .iter()
                .enumerate()
                .filter_map(|(i, item)| Some((i, self.walk(item)?)))
                .collect();
            Children::Seq(kids)
        } else if let Some(map) = value.downcast_object_ref::<Mapping>() {
            let kids: Vec<_> = map
                .iter()
                .filter_map(|(key, item)| {
                    let name = key.as_str().map_or_else(|| key.to_string(), str::to_string);
                    Some((name, self.walk(item)?))
                })
                .collect();
            Children::Map(kids.into())
        } else {
            Children::Seq(Vec::new())
        };
        TagTree::node(own, children)
    }
}

/// The tags of a template's result, `found` being those the render knows for it: a result that
/// passed a value through keeps that value's, and one the render built gets `origin` (where the
/// template was written) and no trust.
pub(super) fn with_origin(found: Option<TagTree>, origin: Option<OriginId>) -> Option<TagTree> {
    if found.as_ref().is_some_and(|t| !t.own().is_none()) {
        return found;
    }
    let own = crate::tags::intern(TagSet {
        origin,
        ..TagSet::default()
    });
    match found {
        Some(TagTree::Node(_, children)) => TagTree::node(own, children),
        _ => TagTree::node(own, Children::Seq(Vec::new())),
    }
}

/// The tags the render `state` belongs to knows for `value`.
pub(super) fn tags_of(state: &minijinja::State, value: &Value) -> TagSetId {
    state
        .lookup(super::CONTEXT_KEY)
        .and_then(|root| {
            root.downcast_object_ref::<super::context::Context>()
                .map(|ctx| ctx.registry.tags_of(value))
        })
        .unwrap_or(TagSetId::NONE)
}

/// Tags `value` with `id` for the rest of the render `state` belongs to.
pub(super) fn tag(state: &minijinja::State, value: &Value, id: TagSetId) {
    if let Some(root) = state.lookup(super::CONTEXT_KEY)
        && let Some(ctx) = root.downcast_object_ref::<super::context::Context>()
    {
        ctx.registry.tag(value, id);
    }
}

/// The template value of `value`, a filter's result, with `tree` as its tags.
pub(super) fn kept(
    state: &minijinja::State,
    value: &serde_json::Value,
    tree: Option<&TagTree>,
) -> Value {
    let root = state.lookup(super::CONTEXT_KEY);
    match root
        .as_ref()
        .and_then(|root| root.downcast_object_ref::<super::context::Context>())
    {
        Some(ctx) => ctx.registry.keeping(value, tree),
        None => super::bigint::to_template(value),
    }
}

/// Records `value`, the value the last expression over `ctx` gave, or that the last render gave
/// text.
pub(super) fn set_result(ctx: &Value, value: Option<&Value>) {
    if let Some(root) = ctx.downcast_object_ref::<super::context::Context>() {
        *root.result.lock().unwrap_or_else(PoisonError::into_inner) = value.cloned();
    }
}

/// The tags of what [`set_result`] recorded last over `ctx`, taken.
pub(super) fn take_result(ctx: &Value) -> Option<TagTree> {
    let root = ctx.downcast_object_ref::<super::context::Context>()?;
    let value = root
        .result
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()?;
    let mut tree = root.registry.tree_of(&value);
    if crate::tags::any_masked() {
        tree = tree.and_then(without_masks);
    }
    if let Some(tree) = &tree
        && crate::tags::any_deprecated()
    {
        DEPRECATED_READS.with_borrow_mut(|read| note_deprecated(tree, read));
    }
    tree
}

/// `tree` with no masks: only a registered result holds ansible-core's objects, and what a
/// template makes of one holds the plain values the reference's templates turn them into.
fn without_masks(tree: TagTree) -> Option<TagTree> {
    let plain = |id: TagSetId| {
        let mut set = crate::tags::get(id);
        if set.masked.take().is_some() {
            crate::tags::intern(set)
        } else {
            id
        }
    };
    match tree {
        TagTree::Leaf(id) => TagTree::node(plain(id), Children::Seq(Vec::new())),
        TagTree::Node(id, Children::Map(kids)) => {
            let kids = kids
                .into_iter()
                .filter_map(|(key, kid)| Some((key, without_masks(kid)?)))
                .collect();
            TagTree::node(plain(id), Children::Map(kids))
        }
        TagTree::Node(id, Children::Seq(kids)) => {
            let kids = kids
                .into_iter()
                .filter_map(|(i, kid)| Some((i, without_masks(kid)?)))
                .collect();
            TagTree::node(plain(id), Children::Seq(kids))
        }
    }
}

thread_local! {
    /// The `Deprecated` tags of the values the renders on this thread returned, each once, since
    /// the last [`take_deprecated_reads`].
    static DEPRECATED_READS: std::cell::RefCell<Vec<Arc<crate::tags::Deprecated>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn note_deprecated(tree: &TagTree, read: &mut Vec<Arc<crate::tags::Deprecated>>) {
    if let Some(found) = crate::tags::get(tree.own()).deprecated
        && !read.iter().any(|d| Arc::ptr_eq(d, &found))
    {
        read.push(found);
    }
    match tree {
        TagTree::Leaf(_) => {}
        TagTree::Node(_, Children::Map(kids)) => {
            kids.iter().for_each(|(_, kid)| note_deprecated(kid, read));
        }
        TagTree::Node(_, Children::Seq(kids)) => {
            kids.iter().for_each(|(_, kid)| note_deprecated(kid, read));
        }
    }
}

/// The deprecated values the renders on this thread returned since the last call, in the order
/// they were first read.
pub(crate) fn take_deprecated_reads() -> Vec<Arc<crate::tags::Deprecated>> {
    DEPRECATED_READS.with_borrow_mut(std::mem::take)
}

fn number_key(value: &Value) -> Option<NumberKey> {
    if value.kind() != ValueKind::Number {
        return None;
    }
    if value.is_integer() {
        let n = i128::try_from(value.clone()).ok()?;
        Some((false, n.cast_unsigned()))
    } else {
        let f = f64::try_from(value.clone()).ok()?;
        Some((true, u128::from(f.to_bits())))
    }
}

/// Where the allocation of `value` lives: its text for a string, its object for a list or a
/// mapping. An inline string's text lives in the value itself, never at a held allocation.
fn address(value: &Value) -> Option<usize> {
    match value.kind() {
        ValueKind::String => value.as_str().map(|s| s.as_ptr() as usize),
        ValueKind::Seq => value
            .downcast_object_ref::<Vec<Value>>()
            .map(|items| std::ptr::from_ref(items) as usize),
        ValueKind::Map => value
            .downcast_object_ref::<Mapping>()
            .map(|map| std::ptr::from_ref(map) as usize),
        _ => None,
    }
}

/// The template value of the variable `name` of `tags`, its tags left for the registry to find
/// when something asks.
pub(crate) fn to_template_tagged(
    value: &serde_json::Value,
    name: &str,
    tags: Option<&Arc<TagMap>>,
    registry: &TagRegistry,
) -> Value {
    let Some((tags, (index, _, tree))) = tags.and_then(|t| Some((t, t.get_full(name)?))) else {
        return super::bigint::to_template(value);
    };
    let out = built(value, Some(tree));
    registry.read(&out, tags, index);
    out
}

/// [`to_template_tagged`] for the variable `name` of a map that does not change, converted once
/// into `cache` for all the renders that read it.
pub(crate) fn to_template_cached(
    value: &serde_json::Value,
    name: &str,
    tags: Option<&Arc<TagMap>>,
    registry: &TagRegistry,
    cache: &crate::vars::Converted,
) -> Value {
    let found = tags.and_then(|t| Some((t, t.get_full(name)?)));
    // Converted under the lock: renders that read the name at once wait for one conversion
    // instead of each making its own.
    let mut known = cache.lock().unwrap_or_else(PoisonError::into_inner);
    let out = if let Some(out) = known.get(name) {
        out.clone()
    } else {
        let out = built(value, found.map(|(_, (_, _, tree))| tree));
        known.insert(name.to_string(), out.clone());
        out
    };
    drop(known);
    if let Some((tags, (index, ..))) = found {
        registry.read(&out, tags, index);
    }
    out
}

/// [`to_template_tagged`] for the variable `name` of `layer`, converted once for all the renders
/// that read it until the layer is written.
pub(crate) fn to_template_layer(
    layer: &crate::tags::Tagged,
    name: &str,
    value: &serde_json::Value,
    registry: &TagRegistry,
) -> Value {
    let found = layer.tags().get_full(name);
    let out = layer.converted(name, || built(value, found.map(|(_, _, tree)| tree)));
    if let Some((index, ..)) = found {
        registry.read(&out, layer.tags(), index);
    }
    out
}

/// `to_template`, with each tagged string an allocation of its own, which is how a render finds
/// it again.
fn built(value: &serde_json::Value, tree: Option<&TagTree>) -> Value {
    use serde_json::Value as Json;
    let Some(tree) = tree else {
        return super::bigint::to_template(value);
    };
    match (value, tree) {
        (Json::String(s), _) if s == crate::vars::omit_token() => super::omit::value(),
        (Json::String(s), _)
            if crate::yaml::binary_text(s).is_none()
                && crate::yaml::date_text(s).is_none()
                && super::json_non_finite(value).is_none() =>
        {
            Value::from(Arc::<str>::from(s.as_str()))
        }
        (Json::Array(items), TagTree::Node(_, Children::Seq(kids))) => {
            let mut kids = kids.iter().peekable();
            items
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    let tree = kids.next_if(|(at, _)| *at == i).map(|(_, tree)| tree);
                    built(item, tree)
                })
                .collect()
        }
        (Json::Object(map), TagTree::Node(_, Children::Map(kids)))
            if super::typed_keys::keys(map).is_none() =>
        {
            // Most mappings are small, and a scan of a few names beats a table for each of them.
            let table: Option<HashMap<&str, &TagTree>> =
                (kids.len() > 8).then(|| kids.iter().map(|(name, t)| (name.as_str(), t)).collect());
            Value::from_pairs(map.iter().map(|(key, item)| {
                let tree = match &table {
                    Some(table) => table.get(key.as_str()).copied(),
                    None => kids.iter().find(|(name, _)| name == key).map(|(_, t)| t),
                };
                (Value::from(key.as_str()), built(item, tree))
            }))
        }
        _ => super::bigint::to_template(value),
    }
}

#[cfg(test)]
mod tests;
