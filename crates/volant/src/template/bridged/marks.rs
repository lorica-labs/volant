// SPDX-License-Identifier: GPL-3.0-or-later
//! The values JSON has no form for, as they travel between a template and the Python helper.

use minijinja::value::ValueKind;
use minijinja::{Error, Value};

use super::raise;
use crate::bridge::PluginKind;
use crate::value::Map;

/// What an undefined value travels to the helper and back as: `{UNDEFINED_MARK: hint}`.
const UNDEFINED_MARK: &str = "__volant_undefined__";
/// What a `date`, a `datetime` or a `time` travels to the helper as: `{DATE_MARK: ISO text}`.
const DATE_MARK: &str = "__volant_date__";
/// What a `PluginInfo` a lookup answers comes back as: `{PLUGIN_INFO_MARK: {fields}}`.
const PLUGIN_INFO_MARK: &str = "__volant_plugin_info__";

pub(super) fn to_json(
    kind: PluginKind,
    name: &str,
    value: &Value,
) -> Result<crate::value::Value, Error> {
    if value.is_undefined() {
        return Ok(crate::value::json!({ UNDEFINED_MARK: crate::template::UNDEFINED }));
    }
    if crate::template::holds_undefined(value) {
        if value.kind() == ValueKind::Map {
            let mut out = Map::new();
            for key in value.try_iter()? {
                out.insert(
                    key.to_string(),
                    to_json(kind, name, &value.get_item(&key)?)?,
                );
            }
            return Ok(crate::value::Value::from(out));
        }
        return value
            .try_iter()?
            .map(|item| to_json(kind, name, &item))
            .collect::<Result<Vec<_>, _>>()
            .map(crate::value::Value::from);
    }
    let json = if crate::template::clock::holds_date(value) {
        crate::template::pymethods::bytes::keeping(|| crate::template::bigint::to_json(value))
            .map(dated)
    } else {
        crate::template::bigint::to_json(value)
    };
    json.map_err(|err| {
        raise(format!(
            "{} '{name}' was given a value that cannot be sent to the Python helper: {err}",
            kind.as_str()
        ))
    })
}

/// `value` with each date the loader's wrapper holds under [`DATE_MARK`].
fn dated(value: crate::value::Value) -> crate::value::Value {
    use crate::value::Value as Json;
    match value {
        Json::String(ref text) => match crate::yaml::date_text(text) {
            Some(iso) => crate::value::json!({ DATE_MARK: iso }),
            None => value,
        },
        Json::Array(items) => items.iter().cloned().map(dated).collect::<Vec<_>>().into(),
        Json::Object(map) => (map.iter())
            .map(|(key, item)| (key.clone(), dated(item.clone())))
            .collect::<Map<_, _>>()
            .into(),
        other => other,
    }
}

/// A lookup's answer as the template holds it: a mark the helper sent back is undefined again,
/// where it stands, so it fails only where it is used, and a plugin object is one again.
pub(super) fn revived(value: &crate::value::Value) -> Value {
    fn mark(value: &crate::value::Value) -> Option<(&str, &crate::value::Value)> {
        match value {
            crate::value::Value::Object(map) if map.len() == 1 => map
                .iter()
                .find(|(k, _)| *k == UNDEFINED_MARK || *k == PLUGIN_INFO_MARK)
                .map(|(k, v)| (k.as_str(), v)),
            _ => None,
        }
    }
    fn holds_mark(value: &crate::value::Value) -> bool {
        match value {
            crate::value::Value::Array(items) => items.iter().any(holds_mark),
            crate::value::Value::Object(map) => {
                mark(value).is_some() || map.values().any(holds_mark)
            }
            _ => false,
        }
    }
    match value {
        _ if let Some((UNDEFINED_MARK, _)) = mark(value) => Value::UNDEFINED,
        _ if let Some((_, fields)) = mark(value) => Value::from_object(
            crate::template::protomatter::PluginInfo(crate::template::bigint::to_template(fields)),
        ),
        crate::value::Value::Array(items) if holds_mark(value) => {
            Value::from(items.iter().map(revived).collect::<Vec<_>>())
        }
        crate::value::Value::Object(map) if holds_mark(value) => Value::from_object(
            map.iter()
                .map(|(k, v)| (Value::from(k.as_str()), revived(v)))
                .collect::<indexmap::IndexMap<_, _>>(),
        ),
        other => crate::template::bigint::to_template(other),
    }
}
