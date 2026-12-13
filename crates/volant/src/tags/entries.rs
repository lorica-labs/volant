// SPDX-License-Identifier: GPL-3.0-or-later
//! The tagged children of a mapping, in the mapping's order, found by name without a scan.

use std::sync::{Arc, OnceLock};

use super::TagTree;

/// Up to this many children a lookup by name scans them: most mappings are small.
const SCANNED: usize = 8;

/// The children of a mapping's tree. A walk over a mapping asks for every name in turn, and a
/// scan per name made that walk quadratic in the mapping's size, so past `SCANNED` children
/// the first lookup sorts their positions by name once and the next ones search by halves.
///
/// Both are shared: the layers of every host's variables clone the trees of the same files, and
/// a clone is a pointer, not a copy of the tree.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(from = "Vec<(String, TagTree)>", into = "Vec<(String, TagTree)>")]
pub struct Entries {
    list: Arc<Vec<(String, TagTree)>>,
    /// Positions in `list`, sorted by name, equal names in list order.
    by_name: Arc<OnceLock<Vec<usize>>>,
}

impl Entries {
    /// The tree of the first child named `key`.
    pub fn get(&self, key: &str) -> Option<&TagTree> {
        if self.list.len() <= SCANNED {
            return self.list.iter().find(|(k, _)| k == key).map(|(_, t)| t);
        }
        let order = self.by_name.get_or_init(|| {
            let mut order: Vec<usize> = (0..self.list.len()).collect();
            order.sort_by(|a, b| self.list[*a].0.cmp(&self.list[*b].0));
            order
        });
        let first = order.partition_point(|i| self.list[*i].0.as_str() < key);
        order
            .get(first)
            .filter(|i| self.list[**i].0 == key)
            .map(|i| &self.list[*i].1)
    }
}

impl PartialEq for Entries {
    fn eq(&self, other: &Self) -> bool {
        self.list == other.list
    }
}

impl Eq for Entries {}

impl std::ops::Deref for Entries {
    type Target = [(String, TagTree)];

    fn deref(&self) -> &[(String, TagTree)] {
        &self.list
    }
}

impl From<Vec<(String, TagTree)>> for Entries {
    fn from(list: Vec<(String, TagTree)>) -> Self {
        Self {
            list: Arc::new(list),
            by_name: Arc::default(),
        }
    }
}

impl From<Entries> for Vec<(String, TagTree)> {
    fn from(entries: Entries) -> Self {
        Arc::unwrap_or_clone(entries.list)
    }
}

impl FromIterator<(String, TagTree)> for Entries {
    fn from_iter<I: IntoIterator<Item = (String, TagTree)>>(iter: I) -> Self {
        Self::from(iter.into_iter().collect::<Vec<_>>())
    }
}

impl IntoIterator for Entries {
    type Item = (String, TagTree);
    type IntoIter = std::vec::IntoIter<(String, TagTree)>;

    fn into_iter(self) -> Self::IntoIter {
        Arc::unwrap_or_clone(self.list).into_iter()
    }
}

impl<'a> IntoIterator for &'a Entries {
    type Item = &'a (String, TagTree);
    type IntoIter = std::slice::Iter<'a, (String, TagTree)>;

    fn into_iter(self) -> Self::IntoIter {
        self.list.iter()
    }
}
