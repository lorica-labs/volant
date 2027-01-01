// SPDX-License-Identifier: GPL-3.0-or-later
//! The values tagged `Deprecated` that a template reads: ansible-core's
//! `DeprecatedAccessAuditContext`. Each is printed once the outermost template is done, placed at
//! the innermost one that read it. Nothing here runs until a result brings such a value.
//!
//! A read is a name, an attribute, an item, what a filter goes over, and what a template prints
//! or answers. The operands of a comparison of two lists, and what a `for` walks without printing
//! it, are not followed.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::sync::Arc;

use minijinja::value::ValueKind;
use minijinja::{State, Value};

use super::context::Context;
use crate::playbook::Origin;
use crate::tags::{Children, Deprecated, TagTree, any_deprecated};

/// Where a template being rendered was written.
#[derive(Clone)]
enum Place {
    /// What the outermost render is given, at this path inside it (`[1][b]`).
    Inside(String),
    /// A variable's template or a file.
    At(Option<Origin>),
}

struct Frame {
    /// The template, `None` for a list or a mapping of them.
    text: Option<String>,
    place: Place,
}

struct Read {
    text: Option<String>,
    place: Place,
    deprecated: Arc<Deprecated>,
}

#[derive(Default)]
struct Audit {
    frames: Vec<Frame>,
    reads: Vec<Read>,
}

thread_local! {
    static AUDIT: RefCell<Audit> = RefCell::default();
}

/// Runs `render`, whose outermost render is of a value written at `at`.
pub(crate) fn placed<T>(at: Option<&Origin>, render: impl FnOnce() -> T) -> T {
    resolving(None, &|_| at.cloned(), render)
}

/// Runs `render`, the render of `text` or of a container when there is none.
pub(super) fn template<T>(text: Option<&str>, render: impl FnOnce() -> T) -> T {
    resolving(text, &|_| None, render)
}

/// [`template`], with `origin_of` the place of each path inside what is rendered, which only the
/// outermost render is asked for.
pub(crate) fn resolving<T>(
    text: Option<&str>,
    origin_of: &dyn Fn(&str) -> Option<Origin>,
    render: impl FnOnce() -> T,
) -> T {
    if !any_deprecated() {
        return render();
    }
    let path = AUDIT.with_borrow(|a| match a.frames.last() {
        Some(Frame {
            place: Place::Inside(path),
            ..
        }) => path.clone(),
        _ => String::new(),
    });
    within(text, Place::Inside(path), origin_of, render)
}

/// Runs `render`, the render of the template `text` that a variable or a file holds, written at
/// `origin`.
pub(super) fn held<T>(
    text: Option<&str>,
    origin: impl FnOnce() -> Option<Origin>,
    render: impl FnOnce() -> T,
) -> T {
    if !any_deprecated() {
        return render();
    }
    within(text, Place::At(origin()), &|_| None, render)
}

/// Runs `render`, and says whether it read a deprecated value, which is not printed: the render is
/// one ahead of the template that reads the variable.
pub(super) fn ahead<T>(render: impl FnOnce() -> T) -> (T, bool) {
    if !any_deprecated() {
        return (render(), false);
    }
    let outer = AUDIT.take();
    AUDIT.with_borrow_mut(|a| {
        a.frames.push(Frame {
            text: None,
            place: Place::At(None),
        });
    });
    let out = render();
    let found = !AUDIT.replace(outer).reads.is_empty();
    (out, found)
}

/// Runs `render`, the render of what the value being rendered holds under `step`.
pub(super) fn step<T>(step: &dyn std::fmt::Display, render: impl FnOnce() -> T) -> T {
    if !any_deprecated() {
        return render();
    }
    let length = AUDIT.with_borrow_mut(|a| match a.frames.last_mut() {
        Some(Frame {
            place: Place::Inside(path),
            ..
        }) => {
            let length = path.len();
            _ = write!(path, "[{step}]");
            Some(length)
        }
        _ => None,
    });
    let out = render();
    if let Some(length) = length {
        AUDIT.with_borrow_mut(|a| {
            if let Some(Frame {
                place: Place::Inside(path),
                ..
            }) = a.frames.last_mut()
            {
                path.truncate(length);
            }
        });
    }
    out
}

fn within<T>(
    text: Option<&str>,
    place: Place,
    origin_of: &dyn Fn(&str) -> Option<Origin>,
    render: impl FnOnce() -> T,
) -> T {
    let text = text.map(str::to_string);
    AUDIT.with_borrow_mut(|a| a.frames.push(Frame { text, place }));
    let out = render();
    let reads = AUDIT.with_borrow_mut(|a| {
        a.frames.pop();
        if a.frames.is_empty() {
            std::mem::take(&mut a.reads)
        } else {
            Vec::new()
        }
    });
    for read in reads {
        let origin = match &read.place {
            Place::At(origin) => origin.clone(),
            Place::Inside(path) => origin_of(path),
        };
        let text = read.text.as_deref().unwrap_or("<<container>>");
        crate::executor::deprecated_read(&read.deprecated, text, origin.as_ref());
    }
    out
}

/// Whether a render that looks for deprecated values is under way.
fn watching() -> bool {
    any_deprecated() && AUDIT.with_borrow(|a| !a.frames.is_empty())
}

fn note(tree: &TagTree) {
    let Some(deprecated) = crate::tags::get(tree.own()).deprecated else {
        return;
    };
    AUDIT.with_borrow_mut(|a| {
        let Some(frame) = a.frames.last() else { return };
        // Only the first read of each one counts, whatever template it is in.
        if !a.reads.iter().any(|r| r.deprecated == deprecated) {
            let (text, place) = (frame.text.clone(), frame.place.clone());
            a.reads.push(Read {
                text,
                place,
                deprecated,
            });
        }
    });
}

/// Notes `tree` and the values under it, down to `depth` levels.
fn note_under(tree: &TagTree, depth: usize) {
    note(tree);
    if depth == 0 {
        return;
    }
    if let TagTree::Node(_, children) = tree {
        match children {
            Children::Seq(kids) => kids.iter().for_each(|(_, kid)| note_under(kid, depth - 1)),
            Children::Map(kids) => kids.iter().for_each(|(_, kid)| note_under(kid, depth - 1)),
        }
    }
}

/// Notes that the render over `ctx` read `value`, itself and not what it holds.
pub(super) fn read_in(ctx: &Context, value: &Value) {
    if watching() && !value.is_undefined() {
        note(&TagTree::Leaf(ctx.registry.tags_of(value)));
    }
}

/// [`read_in`] for the render `state` belongs to.
pub(super) fn read(state: &State, value: &Value) {
    read_under(state, value, 0);
}

/// Notes that the render `state` belongs to read `value` and everything in it.
pub(super) fn read_whole(state: &State, value: &Value) {
    read_under(state, value, usize::MAX);
}

fn read_under(state: &State, value: &Value, depth: usize) {
    if watching()
        && let Some(root) = state.lookup(super::CONTEXT_KEY)
    {
        read_over(&root, value, depth);
    }
}

fn read_over(root: &Value, value: &Value, depth: usize) {
    if let Some(ctx) = root.downcast_object_ref::<Context>() {
        if depth == 0 {
            read_in(ctx, value);
        } else if let Some(tree) = ctx.registry.tree_of(value) {
            note_under(&tree, depth);
        }
    }
}

/// Notes that the value a render over `ctx` answers was read whole, which ends the outermost
/// render: what a variable's template answers is read by the template that reads the variable.
pub(super) fn answered(ctx: &Value, value: &Value) {
    let outermost =
        || AUDIT.with_borrow(|a| a.frames.iter().all(|f| matches!(f.place, Place::Inside(_))));
    if watching() && outermost() {
        read_over(ctx, value, usize::MAX);
    }
}

/// Notes what the filter `name` reads of `args`, and what it picked for its `answer`.
pub(super) fn filtered(state: &State, name: &str, args: &[Value], answer: &Value) {
    if !watching() {
        return;
    }
    match name {
        "length" | "count" | "type_debug" | "default" | "d" | "mandatory" | "ternary" => {}
        "to_json" | "to_nice_json" | "to_yaml" | "to_nice_yaml" | "string" | "join" | "pprint"
        | "quote" | "urlencode" | "hash" | "b64encode" => {
            args.iter().for_each(|arg| read_whole(state, arg));
        }
        _ => {
            for arg in args {
                let walks = match arg.kind() {
                    ValueKind::Seq | ValueKind::Iterable => true,
                    ValueKind::Map => matches!(name, "dict2items" | "dictsort" | "items"),
                    _ => false,
                };
                if walks {
                    read_under(state, arg, 1);
                }
            }
            if let ("selectattr" | "rejectattr" | "groupby", [list, attr, ..]) = (name, args)
                && let (Ok(items), Some(attr)) = (list.try_iter(), attr.as_str())
            {
                for item in items {
                    _ = item.get_attr(attr).map(|value| read(state, &value));
                }
            }
        }
    }
    // What `map(attribute=...)`, `first` or `max` answers is a value they read.
    if matches!(answer.kind(), ValueKind::Seq) {
        read_under(state, answer, 1);
    } else {
        read(state, answer);
    }
}
