// SPDX-License-Identifier: GPL-3.0-or-later
//! The YAML and TOML texts `ansible-inventory` prints, and the values each cannot hold.

use crate::inventory::toml_dumps;
use crate::template::{inventory_yaml, time_in};
use crate::value::Value;

/// A TOML document as text. The reference prints nothing and exits 1 for an empty one, and
/// exits 250 for a value TOML cannot hold.
pub(super) fn toml(table: &crate::value::Map<String, Value>) -> Result<String, i32> {
    match toml_dumps(table) {
        Ok(text) if text.is_empty() => Err(1),
        Ok(text) => Ok(text),
        Err(message) => {
            eprintln!("[ERROR]: {message}");
            Err(250)
        }
    }
}

/// A YAML document as text. The reference crashes with exit 250 on a `time`, which TOML has and
/// YAML does not.
pub(super) fn yaml(document: &minijinja::Value) -> Result<String, i32> {
    if let Some(time) = time_in(document) {
        eprintln!(
            "[ERROR]: Unexpected Exception, this is probably a bug: ('cannot represent an object', {time})"
        );
        return Err(250);
    }
    Ok(inventory_yaml(document))
}
