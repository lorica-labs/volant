// SPDX-License-Identifier: GPL-3.0-or-later
//! An inventory plugin of a collection, named by an `auto` file: ansible-core runs it in the
//! Python helper, which starts only then, and its answer is read here.

use crate::value::Value;

use super::{Inventory, ParseCx, PluginError, Source, ini};
use crate::yaml;

fn failure(message: String) -> PluginError {
    PluginError {
        message,
        origin: None,
        cause: None,
    }
}

fn bad() -> PluginError {
    failure("the Python helper answered the inventory in a shape it should not".into())
}

fn list(value: Option<&Value>) -> Result<&Vec<Value>, PluginError> {
    value.and_then(Value::as_array).ok_or_else(bad)
}

/// The helper's answer into the inventory: the warnings the plugin said, then, unless it
/// failed, its groups and hosts. Every value is data from a plugin and is never templated.
pub(super) fn read(
    answer: &Value,
    source: &Source,
    into: &mut Inventory,
    cx: &ParseCx,
) -> Result<(), PluginError> {
    for line in list(answer.get("verbose"))? {
        cx.verbose(1, line.as_str().ok_or_else(bad)?.to_string());
    }
    for warning in list(answer.get("warnings"))? {
        cx.warn(warning.as_str().ok_or_else(bad)?.to_string());
    }
    if let Some(error) = answer.get("error") {
        return Err(failure(error.as_str().ok_or_else(bad)?.to_string()));
    }
    let origin = Some(source.path());
    let origin_id = crate::tags::origin_at(&source.path().display().to_string(), 0, 0);
    let vars_of = |value: &Value| -> Result<crate::tags::Tagged, PluginError> {
        let vars = value
            .get("vars")
            .and_then(Value::as_object)
            .ok_or_else(bad)?;
        let mut out = crate::tags::Tagged::default();
        for (k, v) in vars {
            let (v, tree) = yaml::unsafe_markers(v, origin_id);
            out.insert(k.clone(), v, tree);
        }
        Ok(out)
    };
    let named = |value: &Value| {
        value
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    for host in list(answer.get("hosts"))? {
        let host_name = named(host).ok_or_else(bad)?;
        into.add_source_host(&host_name, None, vars_of(host)?, origin);
    }
    for group in list(answer.get("groups"))? {
        let group_name = named(group).ok_or_else(bad)?;
        let members = |key| -> Result<Vec<String>, PluginError> {
            Ok(list(group.get(key))?
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect())
        };
        into.group_mut(&group_name);
        let vars = vars_of(group)?;
        for (key, value) in &vars {
            if key == "ansible_group_priority" {
                if let Some(p) = ini::priority(value).map_err(failure)? {
                    into.group_mut(&group_name).priority = Some(p);
                }
            } else {
                let tree = vars.tree(key).cloned();
                into.group_mut(&group_name)
                    .vars
                    .insert(key.clone(), value.clone(), tree);
            }
        }
        if group_name == "all" || group_name == "ungrouped" {
            continue;
        }
        for host in members("hosts")? {
            into.add_member(&host, &group_name);
        }
        for child in members("children")? {
            into.add_child(&group_name, &child);
        }
    }
    Ok(())
}
