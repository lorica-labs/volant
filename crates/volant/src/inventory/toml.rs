// SPDX-License-Identifier: GPL-3.0-or-later
//! The `toml` inventory plugin: the same groups as the `yaml` one, written as tables, read with
//! the TOML 1.0 grammar `tomllib` takes.

use crate::value::{Map, Value};
use toml_edit::{DocumentMut, Item};

use super::yaml::{Dialect, falsy, read_groups};
use super::{Inventory, InventoryPlugin, ParseCx, PluginError, Source};

pub(super) struct Toml;

impl InventoryPlugin for Toml {
    fn name(&self) -> &'static str {
        "toml"
    }

    fn verify(&self, source: &Source) -> bool {
        super::verify::file_with_extension(source, &[Some("toml")])
    }

    fn parse(
        &self,
        source: &Source,
        into: &mut Inventory,
        cx: &ParseCx,
    ) -> Result<(), PluginError> {
        let failed = |message: String| PluginError {
            message,
            origin: None,
            cause: None,
        };
        let bytes = std::fs::read(source.path()).map_err(|e| {
            failed(format!(
                "An error occurred while trying to read the file '{}': {e}",
                source.text()
            ))
        })?;
        let text = String::from_utf8(bytes).map_err(|e| failed(e.to_string()))?;
        read_text(&text, into, cx, source.text()).map_err(failed)
    }
}

/// TOML text read into `inv`; `path` is how an error names the file.
pub(super) fn read_text(
    text: &str,
    inv: &mut Inventory,
    cx: &ParseCx,
    path: &str,
) -> Result<(), String> {
    let doc: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| {
        let at = e.span().map_or(0, |s| s.start).min(text.len());
        let before = &text[..text.floor_char_boundary(at)];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
        format!(
            "TOML file '{path}' is invalid: {} (at line {line}, column {column})",
            e.message()
        )
    })?;
    let data = table(doc.iter());
    if data.as_object().is_some_and(Map::is_empty) {
        return Err("Parsed empty TOML file".to_string());
    }
    if data.get("plugin").is_some_and(|p| !falsy(p)) {
        return Err("Plugin configuration TOML file, not TOML inventory".to_string());
    }
    read_groups(&data, None, Dialect::Toml, inv, None, cx)
}

fn table<'a>(entries: impl Iterator<Item = (&'a str, &'a Item)>) -> Value {
    Value::from(
        entries
            .map(|(key, item)| (key.to_string(), item_value(item)))
            .collect::<Map<_, _>>(),
    )
}

fn item_value(item: &Item) -> Value {
    match item {
        Item::None => Value::Null,
        Item::Value(v) => value(v),
        Item::Table(t) => table(t.iter()),
        Item::ArrayOfTables(a) => {
            Value::Array(a.iter().map(|t| table(t.iter())).collect::<Vec<_>>().into())
        }
    }
}

/// `at` as Python's `isoformat` writes the value `tomllib` makes of it: a `datetime`, aware when
/// it has an offset, a `date` or a `time`, to the microsecond.
fn iso(at: &toml_edit::Datetime) -> String {
    use std::fmt::Write as _;
    let mut text = at.date.map(|day| day.to_string()).unwrap_or_default();
    if let Some(time) = at.time {
        if !text.is_empty() {
            text.push('T');
        }
        _ = write!(
            text,
            "{:02}:{:02}:{:02}",
            time.hour,
            time.minute,
            time.second.unwrap_or(0)
        );
        let micros = time.nanosecond.unwrap_or(0) / 1000;
        if micros != 0 {
            _ = write!(text, ".{micros:06}");
        }
    }
    match at.offset {
        None => {}
        Some(toml_edit::Offset::Z) => text.push_str("+00:00"),
        Some(toml_edit::Offset::Custom { minutes }) => {
            let (sign, of) = (if minutes < 0 { '-' } else { '+' }, minutes.abs());
            _ = write!(text, "{sign}{:02}:{:02}", of / 60, of % 60);
        }
    }
    text
}

fn value(v: &toml_edit::Value) -> Value {
    use toml_edit::Value as T;
    match v {
        T::String(s) => Value::from(crate::yaml::literal_escapes(s.value())),
        T::Integer(i) => Value::from(*i.value()),
        T::Float(f) => {
            crate::value::Number::from_f64(*f.value()).map_or(Value::Null, Value::Number)
        }
        T::Boolean(b) => Value::Bool(*b.value()),
        T::Datetime(d) => Value::from(crate::yaml::date_data(&iso(d.value()))),
        T::Array(a) => Value::Array(a.iter().map(value).collect::<Vec<_>>().into()),
        T::InlineTable(t) => Value::Object(
            t.iter()
                .map(|(key, v)| (key.to_string(), value(v)))
                .collect::<Map>()
                .into(),
        ),
    }
}
