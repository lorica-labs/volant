// SPDX-License-Identifier: GPL-3.0-or-later
//! What `unmask` gives back: the objects of ansible-core 2.19.12's `_messages` a registered result
//! holds, which a template otherwise reads as plain strings and mappings.

use std::sync::Arc;

use minijinja::value::{Object, ObjectRepr, ValueKind};
use minijinja::{State, Value};

use super::PluginInfo;
use crate::template::tagged::tags_of;

/// One of those objects: its class and its fields, in the dataclass's order.
#[derive(Debug)]
pub(super) struct Masked {
    pub(super) class: &'static str,
    fields: Vec<(&'static str, Value)>,
}

impl Object for Masked {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn get_value(self: &Arc<Self>, key: &Value) -> Option<Value> {
        let key = key.as_str()?;
        self.fields
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value.clone())
    }

    /// Python's `repr` of the dataclass.
    fn render(self: &Arc<Self>, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}(", self.class)?;
        for (i, (name, value)) in self.fields.iter().enumerate() {
            let sep = if i == 0 { "" } else { ", " };
            write!(f, "{sep}{name}={}", python_repr(value))?;
        }
        f.write_str(")")
    }
}

/// A field as Python's `repr` writes it.
pub(super) fn python_repr(value: &Value) -> String {
    match value.as_str() {
        _ if value.is_none() || value.is_undefined() => "None".into(),
        Some(text) if value.kind() == ValueKind::String => {
            format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
        }
        _ if value.kind() == ValueKind::Bool => {
            if value.is_true() { "True" } else { "False" }.into()
        }
        _ => value.to_string(),
    }
}

fn event(msg: Value) -> Value {
    let none = Value::from(());
    Value::from_object(Masked {
        class: "Event",
        fields: vec![
            ("msg", msg),
            ("formatted_source_context", none.clone()),
            ("formatted_traceback", none.clone()),
            ("help_text", none.clone()),
            ("chain", none.clone()),
            ("events", none),
            ("redact_source_context", Value::from(false)),
        ],
    })
}

/// The object `class` a registered result holds as `value`.
fn object(class: &str, value: &Value) -> Option<Value> {
    let field = |name: &str| value.get_attr(name).unwrap_or_default();
    let plugin = |value: Value| Value::from_object(PluginInfo(value));
    Some(match class {
        "WarningSummary" => Value::from_object(Masked {
            class: "WarningSummary",
            fields: vec![("event", event(value.clone()))],
        }),
        "DeprecationSummary" => Value::from_object(Masked {
            class: "DeprecationSummary",
            fields: vec![
                ("event", event(field("msg"))),
                ("deprecator", plugin(field("deprecator"))),
                ("date", field("date")),
                ("version", field("version")),
            ],
        }),
        "PluginInfo" => plugin(value.clone()),
        _ => return None,
    })
}

/// `value` with each part masked as one of `names` given back as its object, and the rest as it
/// was: a container is built again only when a part of it changed.
pub(super) fn unmask(state: &State, value: &Value, names: &[String]) -> Value {
    unmasked(state, value, names).unwrap_or_else(|| value.clone())
}

/// [`unmask`], `None` when nothing in `value` changed.
fn unmasked(state: &State, value: &Value, names: &[String]) -> Option<Value> {
    let set = crate::tags::get(tags_of(state, value));
    if let Some(class) = set.masked.filter(|class| names.iter().any(|n| n == class))
        && let Some(object) = object(class, value)
    {
        return Some(object);
    }
    match value.kind() {
        ValueKind::Seq => {
            let items: Vec<Value> = value.try_iter().ok()?.collect();
            let fresh: Vec<Option<Value>> =
                items.iter().map(|v| unmasked(state, v, names)).collect();
            fresh.iter().any(Option::is_some).then(|| {
                let out: Vec<Value> = fresh
                    .into_iter()
                    .zip(items)
                    .map(|(fresh, item)| fresh.unwrap_or(item))
                    .collect();
                Value::from(out)
            })
        }
        ValueKind::Map => {
            let mut changed = false;
            let mut out = indexmap::IndexMap::new();
            for key in value.try_iter().ok()? {
                let item = value.get_item(&key).unwrap_or_default();
                let fresh = unmasked(state, &item, names);
                changed |= fresh.is_some();
                out.insert(key, fresh.unwrap_or(item));
            }
            changed.then(|| Value::from_object(out))
        }
        _ => None,
    }
}
