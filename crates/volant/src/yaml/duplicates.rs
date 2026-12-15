// SPDX-License-Identifier: GPL-3.0-or-later
//! The duplicate keys of a YAML text, found from the parser's events as PyYAML's constructor
//! finds them, merge keys included.

use std::collections::HashMap;

use saphyr_parser::{Event, Marker, ScalarStyle};

/// A key written twice in one mapping: the key, and the line and column of the second one, both
/// counted from 1.
pub(super) type Duplicate = (String, usize, usize);

std::thread_local! {
    /// The duplicate keys of the texts this thread fed, taken by [`take_duplicates`].
    pub(super) static DUPLICATES: std::cell::RefCell<Vec<Duplicate>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The duplicate keys [`super::limits::feed`] found since the last call.
pub(super) fn take_duplicates() -> Vec<Duplicate> {
    DUPLICATES.with(|d| std::mem::take(&mut *d.borrow_mut()))
}

/// A mapping key as PyYAML's constructor compares it, and as its warning names it (Python's
/// `repr`). A plain scalar that reads as a number or a boolean is that number, so `1`, `1.0` and
/// `true` are one key, measured on ansible-core 2.19.12: `Found duplicate mapping key True.`
fn key_identity(text: &str, plain: bool) -> (String, String) {
    let resolved = if plain {
        super::scalar::plain(std::borrow::Cow::Borrowed(text)).ok()
    } else {
        None
    };
    match resolved.as_ref().and_then(super::walk::key_number) {
        Some(number) => (
            format!("#{number}"),
            super::walk::key_repr(resolved.as_ref()),
        ),
        None if matches!(resolved, Some(saphyr::Yaml::Value(saphyr::Scalar::Null))) => {
            ("~".to_string(), "None".to_string())
        }
        None => (format!("'{text}"), super::scalar::py_repr(text)),
    }
}

/// A mapping key: its identity as PyYAML's constructor compares it, how the warning shows it,
/// and its line and column, counted from 1. `merge` is what a merge tells it apart by: its text
/// when CPython keeps one copy of it, else its place (see `merge::merge_identity`).
#[derive(Clone)]
struct Key {
    same: String,
    merge: String,
    shown: String,
    line: usize,
    col: usize,
}

/// The keys of every open mapping, to find one written twice as PyYAML's constructor does: after
/// a merge `<<` its constructor holds the merged keys first, in the order the merges name them
/// and without one already merged, then the mapping's own, and warns at every key one before it
/// already set.
#[derive(Default)]
pub(super) struct Keys {
    open: Vec<Held>,
    /// The keys of each anchored mapping, merged ones first, for a merge that names it.
    anchored: HashMap<usize, Vec<Key>>,
    /// Each key written twice, after its mapping's depth, line and column.
    pub(super) duplicates: Vec<((usize, usize, usize), Duplicate)>,
}

enum Held {
    Mapping {
        anchor: usize,
        /// Its depth, line and column.
        start: (usize, usize, usize),
        own: Vec<Key>,
        /// The keys of each mapping merged in, in the order the merge lists them.
        merged: Vec<Vec<Key>>,
        /// How many of its nodes are done.
        done: usize,
        /// Whether the node being read is the value of `<<`.
        merging: bool,
    },
    /// A sequence, with the keys of its mappings when it is the value of `<<`.
    Sequence(Option<Vec<Vec<Key>>>),
}

impl Keys {
    pub(super) fn see(&mut self, event: &Event<'_>, at: Marker) {
        match event {
            Event::Scalar(text, style, _, tag) => {
                if let Some(Held::Mapping {
                    own, done, merging, ..
                }) = self.open.last_mut()
                    && *done % 2 == 0
                {
                    if text.as_ref() == "<<" {
                        *merging = true;
                    } else {
                        let plain = *style == ScalarStyle::Plain && tag.is_none();
                        let (same, shown) = key_identity(text, plain);
                        let merge = if super::merge::cached(text) {
                            format!("'{text}")
                        } else {
                            format!("@{}:{}", at.line(), at.col())
                        };
                        own.push(Key {
                            same,
                            merge,
                            shown,
                            line: at.line(),
                            col: at.col() + 1,
                        });
                    }
                }
                self.done();
            }
            Event::Alias(anchor) => {
                if self.merges_into() {
                    let keys = self.anchored.get(anchor).cloned().unwrap_or_default();
                    self.merge(keys);
                }
                self.done();
            }
            Event::MappingStart(anchor, _) => self.open.push(Held::Mapping {
                anchor: *anchor,
                start: (self.open.len(), at.line(), at.col()),
                own: Vec::new(),
                merged: Vec::new(),
                done: 0,
                merging: false,
            }),
            Event::SequenceStart(..) => {
                let merge = matches!(self.open.last(), Some(Held::Mapping { merging: true, .. }));
                self.open.push(Held::Sequence(merge.then(Vec::new)));
            }
            Event::MappingEnd => {
                if let Some(Held::Mapping {
                    anchor,
                    start,
                    own,
                    merged,
                    ..
                }) = self.open.pop()
                {
                    let mut taken = std::collections::HashSet::new();
                    let merged = merged.into_iter().flatten();
                    let merged = merged.filter(|key| taken.insert(key.merge.clone()));
                    let keys: Vec<Key> = merged.chain(own).collect();
                    let mut set = std::collections::HashSet::new();
                    for key in &keys {
                        if !set.insert(&key.same) {
                            let found = (key.shown.clone(), key.line, key.col);
                            self.duplicates.push((start, found));
                        }
                    }
                    if self.merges_into() {
                        self.merge(keys.clone());
                    }
                    if anchor > 0 {
                        self.anchored.insert(anchor, keys);
                    }
                }
                self.done();
            }
            Event::SequenceEnd => {
                if let Some(Held::Sequence(Some(items))) = self.open.pop()
                    && let Some(Held::Mapping { merged, .. }) = self.open.last_mut()
                {
                    merged.extend(items);
                }
                self.done();
            }
            _ => {}
        }
    }

    /// Whether the node being read merges into the mapping that holds it, directly or from a
    /// list.
    fn merges_into(&self) -> bool {
        matches!(
            self.open.last(),
            Some(Held::Mapping { merging: true, .. } | Held::Sequence(Some(_)))
        )
    }

    fn merge(&mut self, keys: Vec<Key>) {
        match self.open.last_mut() {
            Some(Held::Mapping { merged, .. }) => merged.push(keys),
            Some(Held::Sequence(Some(items))) => items.push(keys),
            _ => {}
        }
    }

    /// A node of the innermost collection is complete.
    fn done(&mut self) {
        if let Some(Held::Mapping { done, merging, .. }) = self.open.last_mut() {
            *done += 1;
            if *done % 2 == 0 {
                *merging = false;
            }
        }
    }
}
