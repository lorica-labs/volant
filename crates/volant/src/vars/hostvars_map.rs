// SPDX-License-Identifier: GPL-3.0-or-later
//! The `hostvars` map: every host's view, each one shared on its own, held in blocks that are
//! shared in turn.
//!
//! A host whose variables changed gets a new entry while a render still holding the previous map
//! keeps it whole. Copying the views themselves on each `set_fact` cost 11 s of a 15 s run on a
//! thousand local hosts; copying one pointer per host still made a `set_fact` step cost the
//! square of the host count, in the copy and in freeing it again. A copy is now one pointer per
//! block of hosts, and a write copies the one block it lands in.

use std::sync::Arc;

use indexmap::IndexSet;

use super::HostEntry;

/// Hosts per block: a write copies this many pointers, a copy of the map one per block.
const BLOCK: usize = 64;

#[derive(Debug, Default, Clone)]
pub struct HostvarsMap {
    /// The hosts, in the order they were added: a host's place is its index here.
    names: Arc<IndexSet<String>>,
    blocks: Vec<Arc<Vec<Arc<HostEntry>>>>,
}

impl HostvarsMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub fn contains_key(&self, host: &str) -> bool {
        self.names.contains(host)
    }

    pub fn get(&self, host: &str) -> Option<&Arc<HostEntry>> {
        self.names.get_index_of(host).map(|i| self.at(i))
    }

    /// Writes `host`'s entry, in its place when it has one and last otherwise, and returns the
    /// entry it replaced.
    pub fn insert(&mut self, host: String, entry: Arc<HostEntry>) -> Option<Arc<HostEntry>> {
        if let Some(i) = self.names.get_index_of(&host) {
            let block = Arc::make_mut(&mut self.blocks[i / BLOCK]);
            return Some(std::mem::replace(&mut block[i % BLOCK], entry));
        }
        let i = self.names.len();
        Arc::make_mut(&mut self.names).insert(host);
        if i.is_multiple_of(BLOCK) {
            self.blocks.push(Arc::new(Vec::with_capacity(BLOCK)));
        }
        if let Some(last) = self.blocks.last_mut() {
            Arc::make_mut(last).push(entry);
        }
        None
    }

    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.names.iter()
    }

    pub fn values(&self) -> impl Iterator<Item = &Arc<HostEntry>> {
        self.blocks.iter().flat_map(|block| block.iter())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Arc<HostEntry>)> {
        self.names.iter().zip(self.values())
    }

    fn at(&self, i: usize) -> &Arc<HostEntry> {
        &self.blocks[i / BLOCK][i % BLOCK]
    }
}

/// The same hosts with equal entries, in any order, as two `IndexMap`s compare.
impl PartialEq for HostvarsMap {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self
                .iter()
                .all(|(host, entry)| other.get(host) == Some(entry))
    }
}

/// A host's entry, which must be there, as an `IndexMap` answers `map[host]`.
impl std::ops::Index<&str> for HostvarsMap {
    type Output = Arc<HostEntry>;

    fn index(&self, host: &str) -> &Arc<HostEntry> {
        self.get(host).expect("a host of the hostvars map")
    }
}

impl FromIterator<(String, Arc<HostEntry>)> for HostvarsMap {
    fn from_iter<I: IntoIterator<Item = (String, Arc<HostEntry>)>>(iter: I) -> Self {
        let mut map = Self::new();
        for (host, entry) in iter {
            map.insert(host, entry);
        }
        map
    }
}

impl<'a> IntoIterator for &'a HostvarsMap {
    type Item = (&'a String, &'a Arc<HostEntry>);
    type IntoIter = Box<dyn Iterator<Item = Self::Item> + 'a>;

    fn into_iter(self) -> Self::IntoIter {
        Box::new(self.iter())
    }
}
