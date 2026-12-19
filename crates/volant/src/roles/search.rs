// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a role is found on disk.

use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::stats::Refusal;

use super::{folded, identity};
use crate::playbook::Play;

/// Where a role is looked for.
///
/// Measured on ansible-core 2.19.12: with no `roles_path` set, a missing role names
/// `<playbook_dir>/roles`, `~/.ansible/roles`, `/usr/share/ansible/roles`, `/etc/ansible/roles`
/// and `<playbook_dir>`, in that order and separated by colons. A `roles_path` from `ansible.cfg`
/// or from `ANSIBLE_ROLES_PATH` replaces the three middle entries rather than adding to them,
/// and the environment wins over the file - both measured the same way, by reading the list a
/// missing role prints.
#[derive(Debug, Clone, Default)]
pub struct RoleSearch {
    pub paths: Vec<PathBuf>,
    pub collections: Vec<PathBuf>,
    /// The collection of the playbook the play is written in, searched first by everything but
    /// the roles of another collection.
    pub default_collection: Option<std::sync::Arc<str>>,
}

impl RoleSearch {
    /// The playbook's directory, whose `roles/` is the first place searched.
    pub fn playbook_dir(&self) -> Option<&Path> {
        self.paths.first().and_then(|roles| roles.parent())
    }

    pub fn new(playbook_dir: &Path, config: &Config) -> Self {
        // The reference makes every one of these absolute and folds `.` and `..` out of the text
        // (`unfrackpath`); the search path a role's lookups read is built from them, and so is
        // what an `included:` line shows.
        let playbook_dir = folded(playbook_dir);
        let mut paths = vec![playbook_dir.join("roles")];
        paths.extend(config.roles_path.iter().cloned());
        paths.push(playbook_dir.clone());
        let mut collections = vec![playbook_dir.join("collections")];
        collections.extend(config.collections_path.iter().cloned());
        Self {
            paths,
            collections,
            default_collection: None,
        }
    }

    /// Where the roles of `play` are looked for. A play of a collection also searches the
    /// collections installed with its own, which lie beside the playbook that imported it when
    /// no configured path has them.
    pub fn of_play(play: &Play, config: &Config) -> Self {
        let mut search = Self::new(&play.dir, config);
        search
            .default_collection
            .clone_from(&play.default_collection);
        let installed = play
            .dir
            .ancestors()
            .find(|dir| dir.ends_with("ansible_collections"))
            .and_then(Path::parent)
            .filter(|_| play.default_collection.is_some());
        if let Some(root) = installed.map(Path::to_path_buf)
            && !search.collections.contains(&root)
        {
            search.collections.push(root);
        }
        search
    }

    /// Puts the playbook's collection in front of a `collections` list, where there is one.
    pub(crate) fn prefer_default(&self, names: &mut Vec<String>) {
        if let Some(default) = &self.default_collection {
            put_first(default, names);
        }
    }

    /// The directory of the role a `roles:` entry, an `import_role` or an `include_role` names,
    /// from a statement that searches `collections`, inside the role at `role_dir` if any.
    ///
    /// Measured on ansible-core 2.19.12: a short name is looked for in each of those collections
    /// before any path, so `collections: [n.c]` with `roles: [r]` runs `n.c.r` even beside a
    /// `roles/r`. A collection role searches its own collection first. A missing one names the
    /// collections in front of the paths, with `ansible.legacy` added when neither it nor
    /// `ansible.builtin` is there (`_ensure_default_collection`).
    ///
    /// A role found on the search path is named by its real path, links followed, as the
    /// reference's `unfrackpath` names it: a `~/.ansible/roles/geerlingguy.nginx` link to a
    /// checkout makes `included:` lines and `role_path` show the checkout.
    ///
    /// A three-part name is a collection role and is looked for under
    /// `<collection path>/ansible_collections/<namespace>/<collection>/roles/<role>`; measured,
    /// a `collections/` directory beside the playbook is searched, and the paths a missing one
    /// names are the ordinary ones and not the collection ones.
    pub fn locate_in(
        &self,
        name: &str,
        role_dir: Option<&Path>,
        collections: &[String],
    ) -> anyhow::Result<PathBuf> {
        let mut searched: Vec<String> = role_dir
            .and_then(|dir| identity(dir, "").1)
            .into_iter()
            .collect();
        for collection in collections {
            if !searched.contains(collection) {
                searched.push(collection.clone());
            }
        }
        if !searched.is_empty() && !searched.iter().any(|c| synthetic(c)) {
            searched.push("ansible.legacy".to_string());
        }
        self.find(name, None, &searched)
    }

    /// A role a `meta/main.yml` names, `owner` being the role that holds the file.
    ///
    /// ansible-core 2.19.12 also searches the directory that holds the owner, after `roles_path`
    /// and before the playbook's directory (`RoleDefinition._role_basedir`). kubespray's
    /// `roles/kubernetes-apps/policy_controller` depends on `policy_controller/calico`, found as
    /// `roles/kubernetes-apps/policy_controller/calico`. A missing one names the collections the
    /// owner searches in front of the paths, `ansible.legacy` last among them, measured.
    pub fn locate_dependency(
        &self,
        name: &str,
        owner: &Path,
        collections: &[String],
    ) -> anyhow::Result<PathBuf> {
        let mut searched = Vec::new();
        if let (_, Some(own)) = identity(owner, "") {
            searched.push(own);
        }
        for collection in collections.iter().chain([&"ansible.legacy".to_string()]) {
            if !searched.contains(collection) {
                searched.push(collection.clone());
            }
        }
        self.find(name, owner.parent(), &searched)
    }

    fn find(
        &self,
        name: &str,
        basedir: Option<&Path>,
        collections: &[String],
    ) -> anyhow::Result<PathBuf> {
        // A short name is a role of the first collection searched that holds one.
        if !name.contains(['.', '/']) {
            for collection in collections.iter().filter(|c| !synthetic(c)) {
                if let Some((namespace, collection)) = collection.split_once('.')
                    && let Some(found) = self.in_collection(namespace, collection, name)
                {
                    return Ok(found);
                }
            }
        }
        // The playbook's directory is the last entry, and the owner's goes in front of it.
        let mut paths: Vec<&Path> = self.paths.iter().map(PathBuf::as_path).collect();
        if let Some(basedir) = basedir {
            paths.insert(paths.len().saturating_sub(1), basedir);
        }
        for base in &paths {
            let candidate = base.join(name);
            if candidate.is_dir() {
                return Ok(crate::dirs::canonical(&candidate).unwrap_or(candidate));
            }
        }
        let parts: Vec<&str> = name.split('.').collect();
        if let [namespace, collection, role] = parts[..]
            && let Some(found) = self.in_collection(namespace, collection, role)
        {
            return Ok(found);
        }
        // Exit 1, measured, and notably not the 4 the rest of a playbook this engine cannot make
        // sense of gets. It is built with its own code so the blanket code the compiler wraps its
        // failures in cannot bury it.
        Err(Refusal::at(
            1,
            format!(
                "The role '{name}' was not found in: {}",
                collections
                    .iter()
                    .cloned()
                    .chain(paths.iter().map(|p| p.display().to_string()))
                    .collect::<Vec<_>>()
                    .join(crate::dirs::LIST_SEPARATOR_TEXT)
            ),
        ))
    }

    /// `<namespace>.<collection>.<role>` under the first collection path that holds it.
    fn in_collection(&self, namespace: &str, collection: &str, role: &str) -> Option<PathBuf> {
        self.collections
            .iter()
            .map(|base| {
                base.join("ansible_collections")
                    .join(namespace)
                    .join(collection)
                    .join("roles")
                    .join(role)
            })
            .find(|candidate| candidate.is_dir() && !unsupported(candidate))
    }
}

/// The two names that stand for ansible-core itself rather than for an installed collection.
fn synthetic(collection: &str) -> bool {
    matches!(collection, "ansible.builtin" | "ansible.legacy")
}

/// Whether `collections_on_ansible_version_mismatch=error` hides a collection role: measured on
/// ansible-core 2.19.12, a role of a collection whose `meta/runtime.yml` says a `requires_ansible`
/// this release does not meet is not found. A specifier this engine cannot read (`~=`) hides
/// nothing.
fn unsupported(role: &Path) -> bool {
    if !crate::config::run().collections_mismatch_error {
        return false;
    }
    role.parent()
        .and_then(Path::parent)
        .is_some_and(excludes_release)
}

/// `name` in front of `names`, unless the list has it already.
pub(crate) fn put_first(name: &str, names: &mut Vec<String>) {
    if !names.iter().any(|n| n == name) {
        names.insert(0, name.to_string());
    }
}

/// Whether the `requires_ansible` of the collection at `collection` excludes this release.
pub(crate) fn excludes_release(collection: &Path) -> bool {
    let path = collection.join("meta").join("runtime.yml");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return false;
    };
    let Some(Ok(runtime)) = crate::yaml::load(&text, &path.display().to_string())
        .ok()
        .and_then(|docs| docs.first().map(crate::yaml::to_data_json))
    else {
        return false;
    };
    let Some(spec) = runtime["requires_ansible"].as_str() else {
        return false;
    };
    let spec = spec.replace(' ', "");
    let release = crate::vars::ansible_version();
    let release = release["full"].as_str().unwrap_or_default();
    !spec.contains('~') && !crate::galaxy::version::meets(release, &spec)
}
