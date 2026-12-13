// SPDX-License-Identifier: GPL-3.0-or-later
//! Data tags, as ansible-core 2.19 puts them on values: where a value came from (`Origin`),
//! whether it may be rendered as a template (`TrustedAsTemplate`), its vault provenance
//! (`VaultedValue`, `SourceWasEncrypted`) and a module's deprecation of it (`Deprecated`).
//!
//! A value's tags are a [`TagSet`], interned once and named by a [`TagSetId`]; a [`TagTree`]
//! beside a `serde_json::Value` holds the ids of the parts of it that carry tags.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::{Arc, LazyLock, OnceLock, PoisonError, RwLock};

use indexmap::IndexSet;

mod converted;
mod entries;
mod stack;
mod tagged;
mod tree;

pub use converted::Converted;
pub use entries::Entries;
pub use stack::Stack;
pub use tagged::{Tagged, top_level};

pub use tree::{Children, TagMap, TagTree, merge, uniform};

/// An interned origin: a path with its line and column, or a description such as
/// `<environment variable 'HOME'>`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct OriginId(u32);

/// An interned [`TagSet`]. [`TagSetId::NONE`] is the empty set; trees never store it on a leaf.
/// It means something only in the process that interned it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
pub struct TagSetId(u32);

impl TagSetId {
    pub const NONE: TagSetId = TagSetId(0);

    pub fn is_none(self) -> bool {
        self == Self::NONE
    }
}

/// The tags one value carries. `bool` and null values carry none, as in Python.
#[derive(Clone, PartialEq, Eq, Hash, Default, Debug)]
pub struct TagSet {
    pub origin: Option<OriginId>,
    /// `TrustedAsTemplate`: the string may be rendered as a template.
    pub trusted: bool,
    /// `SourceWasEncrypted`: loaded from a vault-encrypted file.
    pub source_encrypted: bool,
    /// `VaultedValue`: the ciphertext the value was decrypted from.
    pub vaulted: Option<Arc<str>>,
    pub deprecated: Option<Arc<Deprecated>>,
    /// The value came from a managed host: `host_named_paths` refuses a path built from one. Trust
    /// cannot say this, as a string a playbook builds from its own values is untrusted too. It has
    /// no counterpart in ansible-core, so no tag name shows it.
    pub from_host: bool,
    /// The ansible-core object a registered result holds here, which a template sees as a plain
    /// value and `ansible._protomatter.unmask` gives back: `WarningSummary`, `DeprecationSummary`
    /// or `PluginInfo`. A mask, not a tag, so no tag name shows it.
    pub masked: Option<&'static str>,
}

/// The `Deprecated` tag a module puts on a value it returns.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Deprecated {
    pub msg: String,
    pub help_text: Option<String>,
    pub date: Option<String>,
    pub version: Option<String>,
    /// The deprecator's resolved name and type.
    pub deprecator: Option<(String, String)>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Origin {
    path: Option<Arc<str>>,
    description: Option<Arc<str>>,
    line: u32,
    col: u32,
}

/// Every origin and tag set of the process. They are never evicted: memory grows with the number
/// of distinct origins and tag sets the run meets (a 200-host run with a large role: well under
/// a megabyte). A per-run arena dropped with the run would bound it.
struct Tables {
    strings: HashSet<Arc<str>>,
    /// An origin's index is its id.
    origins: IndexSet<Origin>,
    /// The sets by id, in blocks a thread can keep hold of while more sets are added.
    sets: Vec<Block>,
    /// One entry per set, so its length is the next id.
    set_ids: HashMap<Arc<TagSet>, u32>,
}

/// The sets of [`BLOCK`] ids in a row, each written once, before its id is handed out.
type Block = Arc<[OnceLock<Arc<TagSet>>]>;

const BLOCK: usize = 1024;

static TABLES: LazyLock<RwLock<Tables>> = LazyLock::new(|| {
    let mut tables = Tables {
        strings: HashSet::new(),
        origins: IndexSet::new(),
        sets: Vec::new(),
        set_ids: HashMap::new(),
    };
    tables.add(TagSet::default());
    RwLock::new(tables)
});

fn tables() -> std::sync::RwLockReadGuard<'static, Tables> {
    TABLES.read().unwrap_or_else(PoisonError::into_inner)
}

thread_local! {
    /// The blocks of sets this thread has asked for. A set is never changed or removed once
    /// interned, so only an id past them sends it back to the table. Every render asks about
    /// tags, from every thread, which made the table's lock the busiest of a run on many hosts.
    /// The blocks are shared: a copy of the sets for each thread grew with threads times values.
    static SEEN: std::cell::RefCell<Vec<Block>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// `read` over the set `id` names, from this thread's copy.
fn with_set<T>(id: TagSetId, read: impl FnOnce(&TagSet) -> T) -> T {
    SEEN.with_borrow_mut(|seen| {
        let at = id.0 as usize;
        if at / BLOCK >= seen.len() {
            let known = seen.len();
            seen.extend_from_slice(&tables().sets[known..]);
        }
        read(seen[at / BLOCK][at % BLOCK].get().expect("an interned id"))
    })
}

fn tables_mut() -> std::sync::RwLockWriteGuard<'static, Tables> {
    TABLES.write().unwrap_or_else(PoisonError::into_inner)
}

impl Tables {
    fn string(&mut self, text: &str) -> Arc<str> {
        if let Some(found) = self.strings.get(text) {
            return found.clone();
        }
        let interned: Arc<str> = Arc::from(text);
        self.strings.insert(interned.clone());
        interned
    }

    fn origin(
        &mut self,
        path: Option<&str>,
        description: Option<&str>,
        line: u32,
        col: u32,
    ) -> OriginId {
        let origin = Origin {
            path: path.map(|p| self.string(p)),
            description: description.map(|d| self.string(d)),
            line,
            col,
        };
        let (id, _) = self.origins.insert_full(origin);
        OriginId(u32::try_from(id).expect("fewer than 2^32 origins"))
    }

    /// Adds `set`, which the table does not hold, and gives it its id.
    fn add(&mut self, set: TagSet) -> u32 {
        let at = self.set_ids.len();
        let id = u32::try_from(at).expect("fewer than 2^32 tag sets");
        if at.is_multiple_of(BLOCK) {
            self.sets
                .push((0..BLOCK).map(|_| OnceLock::new()).collect());
        }
        let set = Arc::new(set);
        self.sets[at / BLOCK][at % BLOCK].get_or_init(|| Arc::clone(&set));
        self.set_ids.insert(set, id);
        id
    }
}

/// The origin `path:line:col`. A line or column of 0 is unknown and left out of the text.
pub fn origin_at(path: &str, line: u32, col: u32) -> OriginId {
    origin_of(Some(path), None, line, col)
}

/// An origin known only by its description, such as `<CLI option '-e'>`.
pub fn origin_described(description: &str) -> OriginId {
    origin_of(None, Some(description), 0, 0)
}

/// An origin as [`Origin`] holds it, borrowed: it hashes as the [`Origin`] it names does.
#[derive(Hash)]
struct OriginKey<'a> {
    path: Option<&'a str>,
    description: Option<&'a str>,
    line: u32,
    col: u32,
}

impl indexmap::Equivalent<Origin> for OriginKey<'_> {
    fn equivalent(&self, origin: &Origin) -> bool {
        self.path == origin.path.as_deref()
            && self.description == origin.description.as_deref()
            && self.line == origin.line
            && self.col == origin.col
    }
}

/// The id of an origin, looked up under the read lock: most are known already, and the write
/// lock would stop every reader of the tables.
fn origin_of(path: Option<&str>, description: Option<&str>, line: u32, col: u32) -> OriginId {
    let key = OriginKey {
        path,
        description,
        line,
        col,
    };
    if let Some(id) = tables().origins.get_index_of(&key) {
        return OriginId(u32::try_from(id).expect("fewer than 2^32 origins"));
    }
    tables_mut().origin(path, description, line, col)
}

/// `str(Origin)` of ansible-core: the path or the description, then `:line` and `:col` when known.
pub fn origin_text(id: OriginId) -> String {
    let tables = tables();
    let origin = &tables.origins[id.0 as usize];
    let mut text = origin
        .path
        .as_deref()
        .or(origin.description.as_deref())
        .unwrap_or_default()
        .to_string();
    if origin.line > 0 {
        _ = write!(text, ":{}", origin.line);
        if origin.col > 0 {
            _ = write!(text, ":{}", origin.col);
        }
    }
    text
}

/// The path, line and column of an origin that has a path.
pub fn origin_place(id: OriginId) -> Option<(Arc<str>, u32, u32)> {
    let tables = tables();
    let origin = &tables.origins[id.0 as usize];
    origin
        .path
        .clone()
        .map(|path| (path, origin.line, origin.col))
}

pub fn intern(set: TagSet) -> TagSetId {
    if let Some(&id) = tables().set_ids.get(&set) {
        return TagSetId(id);
    }
    if set.deprecated.is_some() {
        ANY_DEPRECATED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    if set.masked.is_some() {
        ANY_MASKED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let mut tables = tables_mut();
    if let Some(&id) = tables.set_ids.get(&set) {
        return TagSetId(id);
    }
    TagSetId(tables.add(set))
}

/// Set once a set with `Deprecated` is interned: until then no render looks for one.
static ANY_DEPRECATED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether this process has interned a set with `Deprecated`.
pub fn any_deprecated() -> bool {
    ANY_DEPRECATED.load(std::sync::atomic::Ordering::Relaxed)
}

static ANY_MASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether this process has interned a set with a mask.
pub fn any_masked() -> bool {
    ANY_MASKED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether the set `id` names holds `TrustedAsTemplate`.
pub fn is_trusted(id: TagSetId) -> bool {
    with_set(id, |set| set.trusted)
}

/// The tags of the text a `!vault` value decrypts to: those of the encrypted value, without
/// trust, and `VaultedValue`.
pub fn vaulted(id: TagSetId, ciphertext: &str) -> TagSetId {
    let mut set = get(id);
    set.trusted = false;
    set.vaulted = Some(Arc::from(ciphertext));
    intern(set)
}

/// Whether the set `id` names says its value came from a managed host.
pub fn is_from_host(id: TagSetId) -> bool {
    with_set(id, |set| set.from_host)
}

/// The tree of a value a managed host sent, over the tags it already carries.
pub fn from_host(tree: Option<TagTree>) -> TagTree {
    match tree {
        Some(TagTree::Leaf(id)) => TagTree::Leaf(with_host_mark(id)),
        Some(TagTree::Node(id, children)) => TagTree::Node(with_host_mark(id), children),
        None => TagTree::Leaf(with_host_mark(TagSetId::NONE)),
    }
}

fn with_host_mark(id: TagSetId) -> TagSetId {
    if is_from_host(id) {
        return id;
    }
    let mut set = get(id);
    set.from_host = true;
    intern(set)
}

/// Whether `id` names a set this process interned: one read back from JSON may not.
pub fn is_known(id: TagSetId) -> bool {
    (id.0 as usize) < tables().set_ids.len()
}

pub fn get(id: TagSetId) -> TagSet {
    with_set(id, TagSet::clone)
}

/// The names of the tags in a set, sorted as `ansible._protomatter.tag_names` sorts them.
pub fn names(id: TagSetId) -> Vec<&'static str> {
    let set = get(id);
    let mut names = Vec::new();
    if set.deprecated.is_some() {
        names.push("Deprecated");
    }
    if set.origin.is_some() {
        names.push("Origin");
    }
    if set.source_encrypted {
        names.push("SourceWasEncrypted");
    }
    if set.trusted {
        names.push("TrustedAsTemplate");
    }
    if set.vaulted.is_some() {
        names.push("VaultedValue");
    }
    names
}

#[cfg(test)]
mod tests;
