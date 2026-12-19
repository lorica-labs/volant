// SPDX-License-Identifier: GPL-3.0-or-later
//! What the playbooks of a run are loaded with.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::collection::Collections;
use crate::bridge::Bridge;
use crate::template::Templar;

/// What the name of an `import_playbook` is rendered with, and where the playbooks of
/// collections are found.
pub struct Rendering<'a> {
    pub(super) templar: Templar,
    pub(super) vars: &'a crate::tags::Tagged,
    pub(super) collections: Collections,
}

impl<'a> Rendering<'a> {
    #[must_use]
    pub fn new(
        bridge: Option<Arc<Bridge>>,
        vars: &'a crate::tags::Tagged,
        collections_path: &[PathBuf],
    ) -> Self {
        Self {
            templar: Templar::with_bridge(PathBuf::from("."), bridge),
            vars,
            collections: Collections::new(collections_path),
        }
    }
}

impl Rendering<'_> {
    /// Gives the helper the plugin directories beside `files` before any of their imports is
    /// named: measured on ansible-core 2.19.12, a filter of the playbook's `filter_plugins/`
    /// renders an `import_playbook` name.
    ///
    /// # Errors
    /// Why the running helper refused the directories.
    pub fn add_plugin_dirs(&self, files: &[PathBuf]) -> anyhow::Result<()> {
        match self.templar.bridge() {
            Some(bridge) => {
                bridge.set_plugin_dirs(files.iter().map(|f| super::base_dir(f)).collect())
            }
            None => Ok(()),
        }
    }

    /// The file of each playbook the command line names: a collection's playbook by its name,
    /// else the path as written.
    ///
    /// # Errors
    /// A collection this release is refused by, under
    /// `collections_on_ansible_version_mismatch = error`.
    pub fn files(&self, names: &[PathBuf]) -> anyhow::Result<Vec<PathBuf>> {
        names
            .iter()
            .map(|name| {
                Ok(self
                    .collections
                    .named(name)?
                    .unwrap_or_else(|| name.clone()))
            })
            .collect()
    }

    /// The warnings the load left to print.
    pub fn take_warnings(&self) -> Vec<String> {
        self.collections.take_warnings()
    }

    /// The collection that holds a playbook.
    pub fn collection_of(&self, file: &Path) -> Option<String> {
        self.collections.of(file)
    }
}

impl Default for Rendering<'static> {
    fn default() -> Self {
        static NONE: std::sync::LazyLock<crate::tags::Tagged> =
            std::sync::LazyLock::new(crate::tags::Tagged::default);
        Self::new(None, &NONE, &[])
    }
}
