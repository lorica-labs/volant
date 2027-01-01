// SPDX-License-Identifier: GPL-3.0-or-later
//! A list or mapping variable whose members hold templates, read as ansible-core reads its lazy
//! containers: a member renders when something reads it. A member nothing reads raises nothing
//! and runs no lookup; writing the whole value out, as a task's result does, reads every member.

use std::cell::RefCell;
use std::sync::{Arc, Weak};

use crate::value::Value;
use minijinja::value::{Enumerator, Object, ObjectRepr};

use super::Context;
use crate::tags::TagTree;

#[derive(Debug)]
pub(super) struct Lazy {
    /// The variable, then the key of each member down to this one: `lowest.key2`.
    name: String,
    raw: Value,
    tree: Option<TagTree>,
    /// Weak: the render's memo keeps what it read, this value among them.
    ctx: Weak<Context>,
}

impl Lazy {
    pub(super) fn value(
        ctx: &Arc<Context>,
        name: &str,
        raw: &Value,
        tree: Option<&TagTree>,
    ) -> minijinja::Value {
        minijinja::Value::from_object(Lazy {
            name: name.to_string(),
            raw: raw.clone(),
            tree: tree.cloned(),
            ctx: Arc::downgrade(ctx),
        })
    }
}

impl Lazy {
    /// The value as a plain list or mapping, each member read. A member that reads a name with no
    /// value, or fails to render, stays as written, its template kept for whoever writes it out
    /// to word: what a `debug: var=` marks one member at a time. A `!vault` no secret opens still
    /// fails the render.
    fn plain(self: &Arc<Self>) -> Option<minijinja::Value> {
        let ctx = self.ctx.upgrade()?;
        let member = |key: minijinja::Value, raw: &Value, tree: Option<&TagTree>| {
            let earlier = ctx.failed.load(std::sync::atomic::Ordering::Relaxed);
            let value = self.get_value(&key).unwrap_or_default();
            let failed = !earlier && ctx.failed.load(std::sync::atomic::Ordering::Relaxed);
            let forgiven = failed && !super::held::is_vault(&value) && {
                let mut failure = ctx.failure.lock().expect("template failure");
                let vault = failure
                    .as_ref()
                    .is_some_and(|e| e.0.starts_with(crate::vault::UNDECRYPTABLE));
                if !vault {
                    *failure = None;
                    ctx.failed
                        .store(false, std::sync::atomic::Ordering::Relaxed);
                }
                !vault
            };
            let value = if (forgiven || value.is_undefined()) && raw.is_string() {
                ctx.registry.keeping(raw, tree)
            } else {
                value
            };
            materialized(&value).unwrap_or(value)
        };
        Some(match &self.raw {
            Value::Object(map) => {
                let out: indexmap::IndexMap<minijinja::Value, minijinja::Value> = map
                    .iter()
                    .map(|(k, raw)| {
                        let tree = self.tree.as_ref().and_then(|t| t.at(k));
                        let key = minijinja::Value::from(k.as_str());
                        (key.clone(), member(key, raw, tree))
                    })
                    .collect();
                minijinja::Value::from_object(out)
            }
            Value::Array(items) => items
                .iter()
                .enumerate()
                .map(|(i, raw)| {
                    let tree = self.tree.as_ref().and_then(|t| t.index(i));
                    member(minijinja::Value::from(i), raw, tree)
                })
                .collect(),
            _ => return None,
        })
    }
}

impl Object for Lazy {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        if self.raw.is_array() {
            ObjectRepr::Seq
        } else {
            ObjectRepr::Map
        }
    }

    fn get_value(self: &Arc<Self>, key: &minijinja::Value) -> Option<minijinja::Value> {
        let ctx = self.ctx.upgrade()?;
        let (at, raw, tree) = match &self.raw {
            Value::Object(map) => {
                let key = key.as_str()?;
                let tree = self.tree.as_ref().and_then(|t| t.at(key));
                (key.to_string(), map.get(key)?, tree)
            }
            Value::Array(items) => {
                let i = key.as_i64()?;
                let i = usize::try_from(if i < 0 {
                    i + i64::try_from(items.len()).ok()?
                } else {
                    i
                })
                .ok()?;
                (
                    i.to_string(),
                    items.get(i)?,
                    self.tree.as_ref().and_then(|t| t.index(i)),
                )
            }
            _ => return None,
        };
        Some(ctx.member(&format!("{}.{at}", self.name), raw, tree))
    }

    fn enumerate(self: &Arc<Self>) -> Enumerator {
        match &self.raw {
            Value::Object(map) => Enumerator::Values(
                map.keys()
                    .map(|k| minijinja::Value::from(k.as_str()))
                    .collect(),
            ),
            Value::Array(items) => Enumerator::Seq(items.len()),
            _ => Enumerator::Empty,
        }
    }
}

thread_local! {
    /// The render that may hand a lazy value back as it is, by its context and the depth of its
    /// reads, and the value once it does.
    static PASSED: RefCell<Option<(usize, usize, Option<minijinja::Value>)>> =
        const { RefCell::new(None) };
}

fn place(ctx: &minijinja::Value) -> Option<(usize, usize)> {
    let root = ctx.downcast_object_ref::<Context>()?;
    let depth = root.resolving.lock().map_or(0, |stack| stack.len());
    Some((std::ptr::from_ref(root) as usize, depth))
}

/// Runs `render`, a render through `ctx` whose result is stored as data, and gives back the lazy
/// value its one expression evaluated to, if it was one: storing it would render every member.
pub(in crate::template) fn passing<T>(
    ctx: &minijinja::Value,
    render: impl FnOnce() -> T,
) -> (T, Option<minijinja::Value>) {
    let Some((root, depth)) = place(ctx) else {
        return (render(), None);
    };
    let outer = PASSED.replace(Some((root, depth, None)));
    let out = render();
    let passed = PASSED.replace(outer).and_then(|(_, _, value)| value);
    (out, passed)
}

/// Whether `value`, what an expression evaluated to through `ctx`, is a lazy value the render
/// under [`passing`] takes as it is; it is kept for that render when it is.
pub(in crate::template) fn pass(ctx: &minijinja::Value, value: &minijinja::Value) -> bool {
    if value.downcast_object_ref::<Lazy>().is_none() {
        return false;
    }
    let Some((root, depth)) = place(ctx) else {
        return false;
    };
    PASSED.with_borrow_mut(|slot| match slot {
        Some((r, d, kept)) if *r == root && *d == depth => {
            *kept = Some(value.clone());
            true
        }
        _ => false,
    })
}

/// `value` with each lazy list or mapping in it, at any depth, built as a plain one from its
/// members, which this reads: what leaves the template system is plain data. `None` when `value`
/// holds no lazy value.
pub(in crate::template) fn materialized(value: &minijinja::Value) -> Option<minijinja::Value> {
    if let Some(lazy) = value.downcast_object::<Lazy>() {
        return lazy.plain();
    }
    match value.kind() {
        minijinja::value::ValueKind::Seq => {
            let items: Vec<minijinja::Value> = value.try_iter().ok()?.collect();
            let fresh: Vec<Option<minijinja::Value>> = items.iter().map(materialized).collect();
            fresh.iter().any(Option::is_some).then(|| {
                fresh
                    .into_iter()
                    .zip(items)
                    .map(|(fresh, item)| fresh.unwrap_or(item))
                    .collect()
            })
        }
        minijinja::value::ValueKind::Map => {
            let mut changed = false;
            let mut out = indexmap::IndexMap::new();
            for key in value.try_iter().ok()? {
                let item = value.get_item(&key).unwrap_or_default();
                let fresh = materialized(&item);
                changed |= fresh.is_some();
                out.insert(key, fresh.unwrap_or(item));
            }
            changed.then(|| minijinja::Value::from_object(out))
        }
        _ => None,
    }
}
