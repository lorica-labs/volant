// SPDX-License-Identifier: GPL-3.0-or-later
//! The inventory the sources before a Python plugin made, as the helper rebuilds it: a plugin
//! reads the hosts, the groups and the variables that are there when it runs.

use crate::tags::{TagTree, Tagged};
use crate::value::{Map, Value, json};
use crate::yaml::{binary_text, date_text, vault_text};

use super::Inventory;

/// The groups and hosts of `inventory` with their variables, `null` when it holds no host and no
/// group yet.
pub(super) fn earlier(inventory: &Inventory) -> Value {
    if inventory.hosts.is_empty() && inventory.groups.is_empty() {
        return Value::Null;
    }
    let groups: Vec<Value> = inventory
        .groups
        .iter()
        .map(|group| {
            json!({
                "name": group.name,
                "hosts": group.hosts,
                "children": group.children,
                "priority": group.priority,
                "vars": variables(&group.vars),
            })
        })
        .collect();
    let hosts: Vec<Value> = inventory
        .hosts
        .iter()
        .map(|host| {
            let source = inventory.source_of(&host.name);
            let source = source.map(|s| crate::python::crossing::path_in(&s.to_string_lossy()));
            json!({
                "name": host.name,
                "source": source,
                "vars": variables(&host.vars),
            })
        })
        .collect();
    json!({ "groups": groups, "hosts": hosts })
}

fn variables(vars: &Tagged) -> Value {
    let sent: Map<String, Value> = vars
        .as_map()
        .iter()
        .map(|(name, value)| (name.clone(), sent(value, vars.tree(name))))
        .collect();
    Value::from(sent)
}

/// `value` as `earlier_value` of the helper reads it. Text that is no more than data stays text;
/// what the helper has to build is a mapping of one key that says what it is, and a mapping of
/// the variable itself goes under `map`, so that no value can pass for another.
fn sent(value: &Value, tree: Option<&TagTree>) -> Value {
    match value {
        Value::String(text) => {
            let trusted = tree.is_some_and(|t| crate::tags::is_trusted(t.own()));
            if let Some(cipher) = vault_text(text).filter(|_| trusted) {
                let plain = crate::vault::reveal(&cipher).ok();
                json!({ "vault": [cipher, plain] })
            } else if let Some(iso) = date_text(text) {
                json!({ "date": iso })
            } else if let Some(base64) = binary_text(text) {
                json!({ "bytes": base64 })
            } else if trusted {
                json!({ "trusted": value })
            } else {
                value.clone()
            }
        }
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, item)| sent(item, tree.and_then(|t| t.index(i))))
            .collect::<Vec<_>>()
            .into(),
        Value::Object(map) => {
            let map: Map<String, Value> = map
                .iter()
                .enumerate()
                .map(|(at, (key, item))| {
                    (
                        key.clone(),
                        sent(item, tree.and_then(|t| t.at_nth(at, key))),
                    )
                })
                .collect();
            json!({ "map": Value::from(map) })
        }
        other => other.clone(),
    }
}
