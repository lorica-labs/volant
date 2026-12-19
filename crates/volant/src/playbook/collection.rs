// SPDX-License-Identifier: GPL-3.0-or-later
//! The playbooks of collections: the file `namespace.collection.playbook` names, and the
//! collection a playbook puts in front of those its plays search. Measured on ansible-core 2.22.1.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::model::Play;
use crate::galaxy::{collections_root, requirements::is_collection_name};
use crate::stats::Refusal;
use crate::vault::normalize;

/// What loading the run's playbooks knows of their collections.
#[derive(Default)]
pub(super) struct Collections {
    configured: Vec<PathBuf>,
    /// The `collections/` beside each playbook read so far that no collection holds.
    beside: RefCell<Vec<PathBuf>>,
    /// The collection of the last collection playbook read. An import sets it for the plays
    /// behind it too, those of the importing file included; a playbook of the command line
    /// starts from none.
    current: RefCell<Option<Arc<str>>>,
    warnings: RefCell<Vec<String>>,
}

impl Collections {
    pub(super) fn new(configured: &[PathBuf]) -> Self {
        Self {
            configured: configured.to_vec(),
            ..Self::default()
        }
    }

    fn roots(&self) -> Vec<PathBuf> {
        let beside = self.beside.borrow();
        beside.iter().chain(&self.configured).cloned().collect()
    }

    /// The file a name of the command line stands for, `None` when it names no collection
    /// playbook. No `collections/` beside a playbook is searched for it.
    pub(super) fn named(&self, name: &Path) -> anyhow::Result<Option<PathBuf>> {
        let found = name.to_str().and_then(|n| find(n, &self.configured));
        found
            .map(|(file, held)| self.accept(&held).map(|()| file))
            .transpose()
    }

    /// A playbook of the command line starts.
    pub(super) fn start(&self, file: &Path) -> anyhow::Result<()> {
        *self.current.borrow_mut() = None;
        self.enter(file)
    }

    /// The file an `import_playbook` written in `dir` names: a collection's playbook before a
    /// file of the same name.
    pub(super) fn import(&self, name: &str, dir: &Path) -> anyhow::Result<PathBuf> {
        let found = find(name, &self.roots());
        let file = found.map_or_else(|| dir.join(name), |(file, _)| file);
        self.enter(&file)?;
        Ok(file)
    }

    fn enter(&self, file: &Path) -> anyhow::Result<()> {
        let Some(held) = containing(file, &self.roots()) else {
            let dir = super::base_dir(file).join("collections");
            self.beside.borrow_mut().push(dir);
            return Ok(());
        };
        self.accept(&held)?;
        *self.current.borrow_mut() = Some(held.name.into());
        Ok(())
    }

    /// Puts the collection being read in front of those `play` searches.
    pub(super) fn settle(&self, play: &mut Play) {
        play.default_collection.clone_from(&self.current.borrow());
        if let Some(default) = &play.default_collection {
            crate::roles::put_first(default, play.collections.get_or_insert_default());
        }
    }

    /// What `collections_on_ansible_version_mismatch` makes of a collection whose
    /// `requires_ansible` excludes this release.
    fn accept(&self, held: &Held) -> anyhow::Result<()> {
        let run = crate::config::run();
        if run.collections_mismatch_ignore || !crate::roles::excludes_release(&held.dir) {
            return Ok(());
        }
        let release = crate::vars::ansible_version();
        let message = format!(
            "Collection {} does not support Ansible version {}",
            held.name,
            release["full"].as_str().unwrap_or_default()
        );
        if run.collections_mismatch_error {
            return Err(Refusal::plain(1, message));
        }
        self.warnings.borrow_mut().push(message);
        Ok(())
    }

    pub(super) fn take_warnings(&self) -> Vec<String> {
        self.warnings.take()
    }

    /// The collection that holds `file`.
    pub(super) fn of(&self, file: &Path) -> Option<String> {
        containing(file, &self.roots()).map(|held| held.name)
    }
}

/// An installed collection.
struct Held {
    name: String,
    dir: PathBuf,
}

/// `namespace.collection` under the first of `roots` that has it.
fn installed(name: &str, roots: &[PathBuf]) -> Option<Held> {
    let (namespace, collection) = name.split_once('.')?;
    let dir = roots
        .iter()
        .map(|root| normalize(&collections_root(root).join(namespace).join(collection)))
        .find(|dir| dir.is_dir())?;
    Some(Held {
        name: name.to_string(),
        dir,
    })
}

/// The playbook `namespace.collection[.directory...].playbook` names (`_get_collection_playbook_path`):
/// a file of the collection's `playbooks/`, its extension written or not.
fn find(name: &str, roots: &[PathBuf]) -> Option<(PathBuf, Held)> {
    let written = [".yml", ".yaml"].into_iter().find(|e| name.ends_with(e));
    let stem = name.strip_suffix(written.unwrap_or_default())?;
    let word =
        |part: &&str| !part.is_empty() && part.chars().all(|c| c == '_' || c.is_alphanumeric());
    let parts: Vec<&str> = stem.split('.').collect();
    let [namespace, collection, dirs @ .., playbook] = parts.as_slice() else {
        return None;
    };
    let collection = format!("{namespace}.{collection}");
    if !parts.iter().all(word) || !is_collection_name(&collection) {
        return None;
    }
    let held = installed(&collection, roots)?;
    let mut dir = held.dir.join("playbooks");
    dir.extend(dirs);
    let extensions: &[&str] = match &written {
        Some(extension) => std::slice::from_ref(extension),
        None => &["", ".yml", ".yaml"],
    };
    let file = extensions
        .iter()
        .map(|extension| dir.join(format!("{playbook}{extension}")))
        .find(|file| file.exists())?;
    Some((file, held))
}

/// The collection `path` lies in, when `roots` lead to that very copy of it
/// (`_get_collection_name_from_path`).
fn containing(path: &Path, roots: &[PathBuf]) -> Option<Held> {
    let path = normalize(path);
    let parts: Vec<_> = path
        .components()
        .map(std::path::Component::as_os_str)
        .collect();
    let is_root = |part: &&std::ffi::OsStr| **part == *"ansible_collections";
    let at = parts.iter().position(is_root)?;
    if parts.iter().copied().filter(|p| is_root(p)).count() != 1 {
        return None;
    }
    let name = format!(
        "{}.{}",
        parts.get(at + 1)?.to_str()?,
        parts.get(at + 2)?.to_str()?
    );
    installed(&name, roots).filter(|held| path.starts_with(&held.dir))
}

/// The directories whose plugins and `collections/` the run reads beside its playbooks, one per
/// playbook of the command line that no collection holds.
pub(crate) fn dirs_beside(playbooks: &[PathBuf], configured: &[PathBuf]) -> Vec<PathBuf> {
    playbooks
        .iter()
        .filter(|file| {
            let named = file.to_str().and_then(|name| find(name, configured));
            named.is_none() && containing(file, configured).is_none()
        })
        .filter_map(|file| Some(std::path::absolute(file).ok()?.parent()?.to_path_buf()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[rstest::rstest]
    #[case::no_extension("demo.fine.plain", Some("plain.yml"))]
    #[case::extension("demo.fine.plain.yml", Some("plain.yml"))]
    #[case::other_extension("demo.fine.plain.yaml", None)]
    #[case::directory("demo.fine.sub.deep", Some("sub/deep.yaml"))]
    #[case::missing("demo.fine.nope", None)]
    #[case::unknown_collection("demo.none.plain", None)]
    #[case::file("fine.plain.yml", None)]
    #[case::path("./demo.fine.plain", None)]
    fn a_name_finds_a_playbook_of_its_collection(#[case] name: &str, #[case] file: Option<&str>) {
        let root = tempfile::tempdir().unwrap();
        let books = root.path().join("ansible_collections/demo/fine/playbooks");
        std::fs::create_dir_all(books.join("sub")).unwrap();
        for book in ["plain.yml", "sub/deep.yaml"] {
            std::fs::write(books.join(book), "").unwrap();
        }
        let roots = [root.path().to_path_buf()];
        let found = find(name, &roots).map(|(file, _)| file);
        assert_eq!(found, file.map(|file| normalize(&books.join(file))));
        // The file leads back to its collection, unless the collection is not on the path.
        if let Some(found) = found {
            assert_eq!(containing(&found, &roots).unwrap().name, "demo.fine");
            assert!(containing(&found, &[]).is_none());
        }
    }
}
