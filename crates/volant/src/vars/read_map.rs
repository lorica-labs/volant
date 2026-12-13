// SPDX-License-Identifier: GPL-3.0-or-later
//! A map of variables every render of the play reads, with each value converted for the template
//! engine at its first read and kept for the renders after it. `groups`, the play's host lists
//! and a host's gathered facts are shared by every task of every host until they change, and
//! converting them again at each read cost a walk of every host name per host per task.

use std::ops::{Deref, DerefMut};
use std::sync::PoisonError;

use serde_json::{Map, Value};

use super::Converted;

#[derive(Debug, Default)]
pub struct ReadMap {
    values: Map<String, Value>,
    converted: Converted,
}

impl ReadMap {
    /// The template value of `name`, which this map holds as `value`.
    pub fn template_value(&self, name: &str, value: &Value) -> minijinja::Value {
        // Converted under the lock: renders that read the name at once wait for one conversion
        // instead of each making its own.
        let mut known = self
            .converted
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(out) = known.get(name) {
            return out.clone();
        }
        let out = crate::template::json_to_template(value);
        known.insert(name.to_string(), out.clone());
        out
    }
}

impl From<Map<String, Value>> for ReadMap {
    fn from(values: Map<String, Value>) -> Self {
        Self {
            values,
            converted: Converted::default(),
        }
    }
}

impl Clone for ReadMap {
    fn clone(&self) -> Self {
        Self::from(self.values.clone())
    }
}

impl PartialEq for ReadMap {
    fn eq(&self, other: &Self) -> bool {
        self.values == other.values
    }
}

impl Deref for ReadMap {
    type Target = Map<String, Value>;

    fn deref(&self) -> &Self::Target {
        &self.values
    }
}

/// A write drops what was converted: the values it was converted from may change.
impl DerefMut for ReadMap {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.converted
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        &mut self.values
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every read after the first takes the kept conversion, and a write drops it.
    #[test]
    fn a_name_is_converted_once_until_the_map_is_written() {
        let mut map = ReadMap::from(Map::from_iter([(
            "groups".into(),
            serde_json::json!({"all": ["h1"]}),
        )]));
        let value = map["groups"].clone();
        let first = map.template_value("groups", &value);
        assert_eq!(map.template_value("groups", &value), first);
        assert_eq!(map.converted.lock().unwrap().len(), 1);
        map.insert("x".into(), Value::Null);
        assert!(map.converted.lock().unwrap().is_empty());
    }
}
