// SPDX-License-Identifier: GPL-3.0-or-later
//! The inventory plugins ansible-core runs for the controller.

use super::{Bridge, BridgeError, PluginKind};
use crate::value::{Value, json};

impl Bridge {
    /// A collection inventory plugin run on `path` by ansible-core, with the run's `-e` and
    /// `earlier`, the inventory of the sources before it: the groups, hosts and variables it made
    /// or changed, the warnings it said, or the `error` it ended with.
    /// `plugin` is run itself when `enabled` says it was, which answers `declined` when its
    /// `verify_file` refuses `path`, else through `auto`.
    ///
    /// # Errors
    /// [`BridgeError`] when the helper cannot start or breaks the protocol.
    pub fn inventory(
        &self,
        plugin: &str,
        path: &str,
        enabled: bool,
        extra: &crate::tags::Tagged,
        earlier: &Value,
    ) -> Result<Value, BridgeError> {
        self.request(
            PluginKind::Lookup,
            plugin,
            json!({
                "kind": "inventory",
                "name": plugin,
                "args": [crate::python::crossing::path_in(path)],
                "kwargs": {
                    "plugin": enabled.then_some(plugin),
                    "extra": crate::python::crossing::extra_in(extra),
                    "earlier": earlier,
                },
            }),
        )
    }

    /// Whether the controller's ansible-core loads an inventory plugin of that name.
    pub fn inventory_plugin_exists(&self, plugin: &str) -> bool {
        self.request(
            PluginKind::Lookup,
            plugin,
            json!({"kind": "inventory_plugin", "name": plugin, "args": [], "kwargs": {}}),
        )
        .is_ok_and(|found| found.as_bool() == Some(true))
    }
}
