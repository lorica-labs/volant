// SPDX-License-Identifier: GPL-3.0-or-later
//! The tags of a value's parts, in the value's own shape. Only the tagged parts and the
//! containers above them have a node: an untagged value has no tree at all.

use crate::value::Value;

use super::{Entries, TagSetId};

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum TagTree {
    Leaf(TagSetId),
    /// A container: its own tags, which may be none, and its tagged children.
    Node(TagSetId, Children),
}

/// The tagged children of a container, in the container's order: a list's by ascending index.
#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Children {
    Map(Entries),
    Seq(Vec<(usize, TagTree)>),
}

/// The tree of each variable of a layer, by name.
pub type TagMap = indexmap::IndexMap<String, TagTree>;

impl TagTree {
    /// A node with these children, or nothing when neither it nor they carry a tag.
    pub fn node(own: TagSetId, children: Children) -> Option<TagTree> {
        let empty = match &children {
            Children::Map(entries) => entries.is_empty(),
            Children::Seq(entries) => entries.is_empty(),
        };
        match (own.is_none(), empty) {
            (true, true) => None,
            (false, true) => Some(TagTree::Leaf(own)),
            _ => Some(TagTree::Node(own, children)),
        }
    }

    /// Whether every set the tree names was interned by this process.
    pub fn is_known(&self) -> bool {
        let kids_known = match self {
            TagTree::Leaf(_) => true,
            TagTree::Node(_, Children::Map(kids)) => kids.iter().all(|(_, t)| t.is_known()),
            TagTree::Node(_, Children::Seq(kids)) => kids.iter().all(|(_, t)| t.is_known()),
        };
        kids_known && super::is_known(self.own())
    }

    /// The tree with `SourceWasEncrypted` on every part: a value read from a vault-encrypted file.
    #[must_use]
    pub fn encrypted_source(self) -> TagTree {
        let mark = |id| {
            let mut set = super::get(id);
            set.source_encrypted = true;
            super::intern(set)
        };
        match self {
            TagTree::Leaf(id) => TagTree::Leaf(mark(id)),
            TagTree::Node(id, Children::Map(kids)) => TagTree::Node(
                mark(id),
                Children::Map(
                    kids.into_iter()
                        .map(|(k, t)| (k, t.encrypted_source()))
                        .collect(),
                ),
            ),
            TagTree::Node(id, Children::Seq(kids)) => TagTree::Node(
                mark(id),
                Children::Seq(
                    kids.into_iter()
                        .map(|(i, t)| (i, t.encrypted_source()))
                        .collect(),
                ),
            ),
        }
    }

    pub fn own(&self) -> TagSetId {
        match self {
            TagTree::Leaf(id) | TagTree::Node(id, _) => *id,
        }
    }

    pub fn at(&self, key: &str) -> Option<&TagTree> {
        match self {
            TagTree::Node(_, Children::Map(entries)) => entries.get(key),
            _ => None,
        }
    }

    /// [`TagTree::at`] for the `at`th key of a mapping walked in order: see
    /// [`Entries::get_nth`].
    pub fn at_nth(&self, at: usize, key: &str) -> Option<&TagTree> {
        match self {
            TagTree::Node(_, Children::Map(entries)) => entries.get_nth(at, key),
            _ => None,
        }
    }

    pub fn index(&self, i: usize) -> Option<&TagTree> {
        match self {
            // By halves: a walk over a list asks for every index in turn, and a scan per index
            // made that walk quadratic in the list's length.
            TagTree::Node(_, Children::Seq(entries)) => entries
                .binary_search_by_key(&i, |(at, _)| *at)
                .ok()
                .map(|k| &entries[k].1),
            _ => None,
        }
    }
}

/// The tree of a value whose every part comes from one place: each string, number, list and
/// mapping carries `origin`, and each string is trusted when `trusted` says so.
pub fn uniform(value: &Value, origin: super::OriginId, trusted: bool) -> Option<TagTree> {
    let set = |trusted| {
        super::intern(super::TagSet {
            origin: Some(origin),
            trusted,
            ..super::TagSet::default()
        })
    };
    match value {
        Value::Null | Value::Bool(_) => None,
        Value::String(_) => Some(TagTree::Leaf(set(trusted))),
        Value::Number(_) => Some(TagTree::Leaf(set(false))),
        Value::Array(items) => {
            let children = items
                .iter()
                .enumerate()
                .filter_map(|(i, item)| Some((i, uniform(item, origin, trusted)?)))
                .collect();
            TagTree::node(set(false), Children::Seq(children))
        }
        Value::Object(map) => {
            let children = map
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), uniform(v, origin, trusted)?)))
                .collect();
            TagTree::node(set(false), Children::Map(children))
        }
    }
}

/// The tree of `merge_hash(old, new)`, from the trees of `old` and `new`: mappings merge key by
/// key all the way down, so each leaf keeps the tags of the side its value came from; anything
/// else is `new`'s, with `new`'s tree or none. The merged mapping keeps `old`'s own tags, as
/// `merge_hash` works on a copy of `old`.
pub fn merge(
    mine: Option<&TagTree>,
    theirs: Option<&TagTree>,
    old: &Value,
    new: &Value,
) -> Option<TagTree> {
    let (Value::Object(old), Value::Object(new)) = (old, new) else {
        return theirs.cloned();
    };
    let mut children = Vec::new();
    for (key, value) in old.iter() {
        let tree = match new.get(key) {
            Some(fresh) => merge(
                mine.and_then(|t| t.at(key)),
                theirs.and_then(|t| t.at(key)),
                value,
                fresh,
            ),
            None => mine.and_then(|t| t.at(key)).cloned(),
        };
        children.extend(tree.map(|tree| (key.clone(), tree)));
    }
    for key in new.keys().filter(|key| !old.contains_key(*key)) {
        if let Some(tree) = theirs.and_then(|t| t.at(key)) {
            children.push((key.clone(), tree.clone()));
        }
    }
    let own = mine.map_or(TagSetId::NONE, TagTree::own);
    TagTree::node(own, Children::Map(children.into()))
}
