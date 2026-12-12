// SPDX-License-Identifier: GPL-3.0-or-later
//! `precedence` and `yaml_valid_extensions`: the settings that change which variable files are
//! read and which of two group variables wins.

use std::sync::LazyLock;

/// A list setting as the reference reads one: the variable, else the `[defaults]` key, split at
/// commas. A variable set to nothing is a list of one empty entry.
fn list(env: &str, key: &str) -> Option<Vec<String>> {
    let text = std::env::var(env)
        .ok()
        .or_else(|| crate::config::defaults_value(key))?;
    Some(
        text.split(',')
            .map(|item| item.trim().to_string())
            .collect(),
    )
}

/// The extensions of a variable file, in the order a name is looked up with them.
pub(crate) fn yaml_extensions() -> &'static [String] {
    static SET: LazyLock<Vec<String>> = LazyLock::new(|| {
        list("ANSIBLE_YAML_FILENAME_EXT", "yaml_valid_extensions")
            .unwrap_or_else(|| [".yml", ".yaml", ".json"].map(String::from).to_vec())
    });
    &SET
}

/// One entry of `precedence`: a source of group variables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Source {
    pub(super) all: bool,
    pub(super) from: From,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum From {
    Inventory,
    /// `group_vars` beside an inventory source.
    InventoryFiles,
    /// `group_vars` beside the playbook.
    PlayFiles,
}

pub(super) fn source(entry: &str) -> Option<Source> {
    let (all, from) = match entry {
        "all_inventory" => (true, From::Inventory),
        "groups_inventory" => (false, From::Inventory),
        "all_plugins_inventory" => (true, From::InventoryFiles),
        "groups_plugins_inventory" => (false, From::InventoryFiles),
        "all_plugins_play" => (true, From::PlayFiles),
        "groups_plugins_play" => (false, From::PlayFiles),
        _ => return None,
    };
    Some(Source { all, from })
}

/// The sources `precedence` names, in merge order, or `None` when it is not set. A source it does
/// not name is not read.
pub(super) fn precedence() -> Option<&'static [Source]> {
    static SET: LazyLock<Option<Vec<Source>>> = LazyLock::new(|| {
        let entries = list("ANSIBLE_PRECEDENCE", "precedence")?;
        let known = entries.iter().filter_map(|entry| {
            let found = source(entry);
            if found.is_none() {
                let text =
                    format!("[WARNING]: Ignoring unknown variable precedence entry: {entry}");
                crate::render::warn_once(&format!("{}\n", text.trim_end()));
            }
            found
        });
        Some(known.collect())
    });
    SET.as_deref()
}
