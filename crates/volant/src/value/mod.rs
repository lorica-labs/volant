// SPDX-License-Identifier: GPL-3.0-or-later
//! The values the variables hold: the controller imports them from here.

mod shared;

pub(crate) use shared::macros;
pub(crate) use shared::macros::json;
pub use shared::{Index, Map, Number, Value, from_value, to_value};
mod result;

pub use result::{TaskResult, failed_when_decides};

/// A message of the agent, its results held as the controller's values: decoded into them, not
/// converted.
pub type FromAgent = volant_protocol::FromAgent<TaskResult>;

/// A mapping as the protocol carries it to the agent.
pub(crate) fn to_wire(map: &Map) -> serde_json::Map<String, serde_json::Value> {
    map.iter()
        .map(|(k, v)| (k.clone(), serde_json::Value::from(v)))
        .collect()
}
