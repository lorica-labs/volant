// SPDX-License-Identifier: GPL-3.0-or-later
//! Resolving the variables that hold templates: the whole map ahead of a task, and one variable
//! when a template reads it.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::value::{Map, Value};

use super::connection::Reach;
use super::context::{Vars, context_of};
use super::tagged::{take_result, with_origin};
use super::templar::Templar;
use super::vm::holds_trusted_template;
use super::{Tainted, TemplateError};
use crate::tags::{Children, TagMap, TagSetId, TagTree, Tagged};

mod memo;
pub(super) use memo::Memo;

/// The tags of what the last render over `ctx` gave, for a string written with `tree`: what it
/// passed through, or the place the string was written and no trust.
fn result_tree(ctx: &minijinja::Value, tree: Option<&TagTree>) -> Option<TagTree> {
    let origin = tree.and_then(|t| crate::tags::get(t.own()).origin);
    with_origin(take_result(ctx), origin)
}

/// Whether `map` holds a trusted template a pass can render: one outside `left`.
fn holds(map: &Map<String, Value>, tags: &TagMap, left: &HashSet<String>) -> bool {
    tags.iter().any(|(name, tree)| {
        map.get(name)
            .is_some_and(|v| holds_trusted_template(v, Some(tree)))
            && !left.contains(name)
    })
}

impl Templar {
    /// What a template reads a variable as when the variable holds a template: a string renders
    /// like any other, and a failure comes back to the reader. A list or mapping renders string
    /// by string and leaves one that fails as written, so a member nothing reads raises nothing.
    pub(super) fn render_read(
        &self,
        value: &Value,
        tree: Option<&TagTree>,
        ctx: &minijinja::Value,
        tainted: &Tainted,
        any: &mut bool,
    ) -> Result<(Value, Option<TagTree>), TemplateError> {
        match value {
            Value::String(text) => {
                let out = self.render_in(text, ctx, tainted)?;
                *any |= tainted.load(Ordering::Relaxed);
                Ok((out, result_tree(ctx, tree)))
            }
            other => Ok(self.render_value_lenient(other, tree, ctx, tainted, any)),
        }
    }

    /// Templates the trusted strings of a variable map against the map itself, a few passes, until
    /// nothing changes. Best effort: a value that fails to render is left as written, so the
    /// error surfaces where the value is used, as it does in Ansible.
    ///
    /// Each value that comes out carries the tags of what it rendered to, so a result is rendered
    /// no further, and one built from what a managed host sent carries that as well: a task's own
    /// `vars:` are resolved here and read nowhere else, so its arguments learn it from these tags.
    ///
    /// A variable that renders to a date stays one, as a date a variable file writes does.
    pub fn resolve_vars<'a>(&self, vars: impl Into<Vars<'a>>) -> Tagged {
        let vars = vars.into();
        super::keeping_dates(|| self.resolve_all(vars))
    }

    fn resolve_all(&self, vars: Vars<'_>) -> Tagged {
        let mut tags = vars.tags.cloned().unwrap_or_default();
        // Most maps hold no template at all: walking them once is far cheaper than the two
        // clones a pass costs.
        if !holds(vars.map, &tags, &HashSet::new()) {
            return match vars.arc {
                Some(values) => Tagged::shared(Arc::clone(values), tags),
                None => Tagged::with_shared_tags(vars.map.clone(), tags),
            };
        }
        // Shared, and copied only where a pass writes into it: a host's map can hold a large
        // registered result, and copying it at every pass of every task cost more than the
        // renders.
        let mut current = match vars.arc {
            Some(values) => Arc::clone(values),
            None => Arc::new(vars.map.clone()),
        };
        // What a `!vault` holds is text from here on: a sibling that reads it must see the text,
        // not the wrapper. The text keeps the tags of the encrypted value, without trust, and
        // `VaultedValue`. A container keeps its wrappers: they render to their text while the
        // rest of the container still renders, and one that does not decrypt stays as it is, to
        // raise when something renders it.
        let mut revealed = Vec::new();
        for (k, v) in current.iter() {
            let Some(own) = tags.get(k).map(TagTree::own) else {
                continue;
            };
            let Value::String(s) = v else { continue };
            let Some(ciphertext) =
                crate::yaml::vault_text(s).filter(|_| crate::tags::is_trusted(own))
            else {
                continue;
            };
            if let Ok(text) = crate::vault::reveal(&ciphertext) {
                let tree = TagTree::Leaf(crate::tags::vaulted(own, &ciphertext));
                Arc::make_mut(&mut tags).insert(k.clone(), tree);
                revealed.push((k.clone(), Value::from(text)));
            }
        }
        if !revealed.is_empty() {
            Arc::make_mut(&mut current).extend(revealed);
        }
        // The conversions of the renders the memo answered, which every map they are written
        // into shares: converting a large rendered value at every read of every task cost more
        // than the render.
        let mut kept = std::collections::HashMap::<String, memo::Slot>::new();
        // The variables that read a connection name: no pass over this map can render them.
        let mut left = HashSet::<String>::new();
        for _ in 0..5 {
            if !holds(&current, &tags, &left) {
                break;
            }
            // One context for the whole pass: every value of the map renders against the same
            // map, so building it per value paid for the same conversion once per variable.
            let pass = Vars {
                map: &current,
                arc: Some(&current),
                tags: Some(&tags),
                converted: None,
                ..vars
            };
            let (ctx, tainted) = context_of(self, pass);
            let reads_of = |text: &str| self.reads(text);
            let nested = memo::Nested::new(&reads_of);
            let mut written = Vec::new();
            let mut next_tags = Arc::clone(&tags);
            let mut changed = false;
            for (name, tree) in tags.iter() {
                let Some(value) = current.get(name) else {
                    continue;
                };
                if left.contains(name) || !holds_trusted_template(value, Some(tree)) {
                    continue;
                }
                let (rendered, fresh, any, slot) =
                    self.render_var((name, value), tree, &ctx, &tainted, (&pass, &nested));
                if nested.reach.get().leaves(name) {
                    left.insert(name.clone());
                    continue;
                }
                let fresh = if any {
                    Some(crate::tags::from_host(fresh))
                } else {
                    fresh
                };
                if rendered != *value || fresh.as_ref() != Some(tree) {
                    changed = true;
                    match slot {
                        Some(slot) if !any => _ = kept.insert(name.clone(), slot),
                        _ => _ = kept.remove(name),
                    }
                    written.push((name.clone(), rendered));
                    let table = Arc::make_mut(&mut next_tags);
                    match fresh {
                        Some(fresh) => _ = table.insert(name.clone(), fresh),
                        None => _ = table.swap_remove(name),
                    }
                }
            }
            // The context holds the map: let it go, so the writes land in place.
            drop(ctx);
            if !written.is_empty() {
                Arc::make_mut(&mut current).extend(written);
            }
            tags = next_tags;
            if !changed {
                break;
            }
        }
        let out = Tagged::shared(current, tags);
        for (name, slot) in kept {
            out.conversions().share(&name, slot);
        }
        out
    }

    /// [`Templar::render_value_lenient`] over one variable of the map `pass` holds, answered from the
    /// [`Memo`] when it holds the same render. Also says whether the render read what a managed
    /// host sent.
    fn render_var(
        &self,
        (name, value): (&str, &Value),
        tree: &TagTree,
        ctx: &minijinja::Value,
        tainted: &Tainted,
        (pass, nested): (&Vars<'_>, &memo::Nested<'_>),
    ) -> (Value, Option<TagTree>, bool, Option<memo::Slot>) {
        nested.reach.set(Reach::None);
        let key = match value {
            Value::String(text) => self
                .reads(text)
                .and_then(|reads| self.memo().key(text, Some(tree), &reads, pass, nested)),
            _ => None,
        };
        if let Some(kept) = key.as_ref().and_then(|key| self.memo().get(key)) {
            let slot = Arc::clone(&kept.converted);
            return (
                kept.value.clone(),
                kept.tree.clone(),
                kept.from_host,
                Some(slot),
            );
        }
        // A list or mapping is read lazily, a member when something reads it, and so is a
        // variable that is one: rendering them here would render every member, read or not.
        let as_written = || (value.clone(), Some(tree.clone()), false, None);
        if value.is_array() || value.is_object() || nested.reach.get().leaves(name) {
            return as_written();
        }
        let mut any = false;
        let ((((rendered, fresh), lazy), deprecated), reach) = super::connection::ahead(|| {
            super::audit::ahead(|| {
                super::context::passing_lazy(ctx, || {
                    self.render_value_lenient(value, Some(tree), ctx, tainted, &mut any)
                })
            })
        });
        nested.reach.set(reach);
        // One that reads a deprecated value is left to the template that reads it, for the read to
        // be told then. The engine reads its own variables as values.
        if lazy.is_some() || (deprecated && !name.starts_with("ansible_")) || reach.leaves(name) {
            return as_written();
        }
        // A render that failed leaves the value as written: it runs again next time, where its
        // failure is the reader's.
        if let Some(key) = key
            && rendered != *value
        {
            let kept = memo::Rendered {
                value: rendered.clone(),
                tree: fresh.clone(),
                from_host: any,
                converted: memo::Slot::default(),
            };
            let slot = Arc::clone(&kept.converted);
            self.memo().keep(key, kept);
            return (rendered, fresh, any, Some(slot));
        }
        (rendered, fresh, any, None)
    }

    fn render_value_lenient(
        &self,
        value: &Value,
        tree: Option<&TagTree>,
        ctx: &minijinja::Value,
        tainted: &Tainted,
        any: &mut bool,
    ) -> (Value, Option<TagTree>) {
        let own = tree.map_or(TagSetId::NONE, TagTree::own);
        match value {
            // A value that fails stays as written and keeps its tags: a loop variable it names is
            // bound later, and the render for that item is the one that can finish it.
            Value::String(_) if holds_trusted_template(value, tree) => {
                let Value::String(text) = value else {
                    unreachable!("the arm matched a string")
                };
                match self.render_in(text, ctx, tainted) {
                    Ok(out) => {
                        *any |= tainted.load(Ordering::Relaxed);
                        (out, result_tree(ctx, tree))
                    }
                    Err(_) => (value.clone(), tree.cloned()),
                }
            }
            Value::Array(items) => {
                let mut kids = Vec::new();
                let out = items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| {
                        let kid = tree.and_then(|t| t.index(i));
                        let (out, kid) = self.render_value_lenient(item, kid, ctx, tainted, any);
                        kids.extend(kid.map(|kid| (i, kid)));
                        out
                    })
                    .collect::<Vec<_>>()
                    .into();
                (Value::Array(out), TagTree::node(own, Children::Seq(kids)))
            }
            Value::Object(map) => {
                let mut kids = Vec::new();
                let out = map
                    .iter()
                    .map(|(k, item)| {
                        let kid = tree.and_then(|t| t.at(k));
                        let (out, kid) = self.render_value_lenient(item, kid, ctx, tainted, any);
                        kids.extend(kid.map(|kid| (k.clone(), kid)));
                        (k.clone(), out)
                    })
                    .collect::<Map>()
                    .into();
                (
                    Value::Object(out),
                    TagTree::node(own, Children::Map(kids.into())),
                )
            }
            other => (other.clone(), tree.cloned()),
        }
    }
}
