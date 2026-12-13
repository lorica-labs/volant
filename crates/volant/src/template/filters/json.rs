// SPDX-License-Identifier: GPL-3.0-or-later
//! JSON and YAML filters: `to_json`, `to_nice_json`, `from_json`, `from_yaml`, and the
//! Python-compatible serializer under them.

use std::fmt::Write;

use minijinja::value::Kwargs;
use minijinja::{Error, Value};

use super::{data, from_json_value, invalid};

/// `to_json(a, profile=None, vault_to_text=..., preprocess_unsafe=..., **kwargs)`: Python's
/// `json.dumps(a, **kwargs)`, keys in the order the mapping was written in unless `sort_keys`.
/// Measured against ansible-core 2.19.12, every keyword `json.dumps` takes reaches it, and any
/// other one fails in `JSONEncoder.__init__`.
pub(super) fn to_json(value: Value, kwargs: Kwargs) -> Result<Value, Error> {
    let options = Dumps::read(&kwargs, None)?;
    not_bytes(&value)?;
    let data = data(&value)?;
    no_undecryptable(&data)?;
    dumps(&data, &options, 0).map(Value::from).map_err(invalid)
}

/// `to_nice_json(a, indent=4, sort_keys=True, **kwargs)`: `to_json` with `(',', ': ')` as the
/// separators, whatever the caller asked for.
pub(super) fn to_nice_json(value: Value, kwargs: Kwargs) -> Result<Value, Error> {
    let options = Dumps::read(&kwargs, Some(4))?;
    not_bytes(&value)?;
    let data = data(&value)?;
    no_undecryptable(&data)?;
    dumps(&data, &options, 0).map(Value::from).map_err(invalid)
}

/// A `!vault` inside a container that the run could not decrypt stays as the loader wrote it, to
/// fail when something reads it; writing the container out as JSON reads it.
fn no_undecryptable(data: &serde_json::Value) -> Result<(), Error> {
    match data {
        serde_json::Value::String(text) => match crate::yaml::vault_text(text) {
            Some(ciphertext) => crate::vault::reveal(&ciphertext)
                .map(drop)
                .map_err(|reason| {
                    crate::template::bridged::raise(crate::vault::undecryptable(
                        &ciphertext,
                        &reason,
                    ))
                }),
            None => Ok(()),
        },
        serde_json::Value::Array(items) => items.iter().try_for_each(no_undecryptable),
        serde_json::Value::Object(map) => map.values().try_for_each(no_undecryptable),
        _ => Ok(()),
    }
}

/// `json.dumps` has no way to write bytes, nor `omit`.
fn not_bytes(value: &Value) -> Result<(), Error> {
    let kind = if super::super::pymethods::bytes::holds(value) {
        "bytes"
    } else if super::super::omit::holds(value) {
        "_OmitType"
    } else {
        return Ok(());
    };
    Err(invalid(format!(
        "Object of type '{kind}' is not JSON serializable by the 'tagless' profile."
    )))
}

/// The profiles ansible-core 2.19.12 names for `to_json`. They differ only on tagged values, such
/// as a vaulted one, which a template hands this filter as their text.
const PROFILES: &[&str] = &[
    "tagless",
    "legacy",
    "inventory_legacy",
    "cache_persistence",
    "module_legacy_c2m",
    "module_legacy_m2c",
    "module_modern_c2m",
    "module_modern_m2c",
    "fallback_to_str",
];

/// How `json.dumps` writes: what `indent` puts before each level, the two separators, the order
/// of the keys, and whether it escapes non-ASCII text and accepts a NaN or an infinity.
struct Dumps {
    indent: Option<String>,
    item_sep: String,
    key_sep: String,
    sort_keys: bool,
    ensure_ascii: bool,
    allow_nan: bool,
}

impl Dumps {
    /// The keywords of `to_json`, or of `to_nice_json` when `nice` gives its default indent.
    fn read(kwargs: &Kwargs, nice: Option<i64>) -> Result<Self, Error> {
        const TAKEN: &[&str] = &[
            "profile",
            "vault_to_text",
            "preprocess_unsafe",
            "skipkeys",
            "ensure_ascii",
            "check_circular",
            "allow_nan",
            "indent",
            "separators",
            "default",
            "sort_keys",
        ];
        for name in kwargs.args() {
            if name == "cls" {
                return Err(invalid(
                    "json.dumps() got multiple values for keyword argument 'cls'",
                ));
            }
            if !TAKEN.contains(&name) {
                return Err(invalid(format!(
                    "JSONEncoder.__init__() got an unexpected keyword argument '{name}'"
                )));
            }
        }
        let given = |name: &str| kwargs.get::<Option<Value>>(name);
        let profile = given("profile")?.filter(Value::is_true);
        for other in ["vault_to_text", "preprocess_unsafe"] {
            if profile.is_some() && given(other)?.is_some() {
                return Err(invalid(format!(
                    "Only one of `{other}` or `profile` can be specified."
                )));
            }
        }
        if let Some(name) = profile
            && !name.as_str().is_some_and(|n| PROFILES.contains(&n))
        {
            return Err(invalid(format!("Unknown profile name '{name}'.")));
        }
        for ignored in ["skipkeys", "check_circular", "default"] {
            given(ignored)?;
        }
        let truth =
            |name: &str, default: bool| given(name).map(|v| v.map_or(default, |v| v.is_true()));
        // `indent=None` is compact even for `to_nice_json`: only a missing `indent` takes its 4.
        let written = kwargs.has("indent");
        let indent = match given("indent")? {
            None if nice.is_none() || written => None,
            None => Some(" ".repeat(usize::try_from(nice.unwrap_or(0)).unwrap_or(0))),
            Some(v) if v.is_none() => None,
            Some(v) => Some(indent_text(&v)?),
        };
        let (item_sep, key_sep) = match given("separators")? {
            Some(pair) if nice.is_none() && !pair.is_none() => separators(&pair)?,
            _ if indent.is_some() => (",".to_string(), ": ".to_string()),
            _ => (", ".to_string(), ": ".to_string()),
        };
        Ok(Self {
            indent,
            item_sep,
            key_sep,
            sort_keys: truth("sort_keys", nice.is_some())?,
            ensure_ascii: truth("ensure_ascii", true)?,
            allow_nan: truth("allow_nan", true)?,
        })
    }
}

/// What Python's `json` puts per level for `indent`: that many spaces for an integer, a string as
/// it is.
fn indent_text(value: &Value) -> Result<String, Error> {
    if let Some(text) = value.as_str() {
        return Ok(text.to_string());
    }
    let count = i64::try_from(value.clone()).map_err(|_| {
        invalid(format!(
            "can't multiply sequence by non-int of type '{}'",
            super::super::pymethods::type_of(value)
        ))
    })?;
    Ok(" ".repeat(usize::try_from(count).unwrap_or(0)))
}

/// `separators=(item, key)`, unpacked as Python unpacks a pair.
fn separators(pair: &Value) -> Result<(String, String), Error> {
    let items: Vec<Value> = pair
        .try_iter()
        .map_err(|_| invalid("cannot unpack non-iterable object"))?
        .collect();
    match items.as_slice() {
        [item, key] => Ok((item.to_string(), key.to_string())),
        [] | [_] => Err(invalid(format!(
            "not enough values to unpack (expected 2, got {})",
            items.len()
        ))),
        _ => Err(invalid("too many values to unpack (expected 2)")),
    }
}

/// Python's `json.dumps` with its defaults: `", "` between items and `": "` after a key, `","`
/// between items once there is an indent, keys in their order unless `sort_keys`, non-ASCII text
/// escaped.
pub(crate) fn python_json(
    v: &serde_json::Value,
    indent: Option<usize>,
    sort_keys: bool,
    ensure_ascii: bool,
    depth: usize,
) -> String {
    let options = Dumps {
        indent: indent.map(|n| " ".repeat(n)),
        item_sep: if indent.is_some() { "," } else { ", " }.to_string(),
        key_sep: ": ".to_string(),
        sort_keys,
        ensure_ascii,
        allow_nan: true,
    };
    dumps(v, &options, depth).unwrap_or_default()
}

/// `v` as `json.dumps` writes it under `options`. With `ensure_ascii` every character past ASCII
/// is escaped as `\uXXXX`, a UTF-16 surrogate pair for one outside the basic plane, and a float is
/// written as Python's `repr` writes it.
fn dumps(v: &serde_json::Value, options: &Dumps, depth: usize) -> Result<String, String> {
    let pad = |d: usize| {
        options
            .indent
            .as_ref()
            .map(|i| format!("\n{}", i.repeat(d)))
            .unwrap_or_default()
    };
    let string = |s: &str| {
        let quoted = serde_json::to_string(s).unwrap_or_default();
        if !options.ensure_ascii {
            return quoted;
        }
        let mut out = String::new();
        for c in quoted.chars() {
            // Python escapes everything outside space to `~`, so DEL too; serde_json has
            // already escaped the control characters below space.
            if c.is_ascii() && c != '\u{7f}' {
                out.push(c);
            } else {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
        }
        out
    };
    let sep = &options.item_sep;
    Ok(match v {
        serde_json::Value::Object(map) if map.is_empty() => "{}".to_string(),
        serde_json::Value::Array(items) if items.is_empty() => "[]".to_string(),
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            if options.sort_keys {
                keys.sort();
            }
            let mut fields = Vec::with_capacity(keys.len());
            for k in keys {
                let name = if crate::template::typed_keys::is_none(map, k) {
                    "null"
                } else {
                    k
                };
                let value = dumps(&map[k], options, depth + 1)?;
                fields.push(format!(
                    "{}{}{}{value}",
                    pad(depth + 1),
                    string(name),
                    options.key_sep
                ));
            }
            format!("{{{}{}}}", fields.join(sep), pad(depth))
        }
        serde_json::Value::Array(items) => {
            let mut fields = Vec::with_capacity(items.len());
            for item in items {
                fields.push(format!(
                    "{}{}",
                    pad(depth + 1),
                    dumps(item, options, depth + 1)?
                ));
            }
            format!("[{}{}]", fields.join(sep), pad(depth))
        }
        serde_json::Value::String(_) if let Some(word) = crate::template::json_non_finite(v) => {
            if !options.allow_nan {
                let python = match word {
                    "NaN" => "nan",
                    "Infinity" => "inf",
                    _ => "-inf",
                };
                return Err(format!(
                    "Out of range float values are not JSON compliant: {python}"
                ));
            }
            word.to_string()
        }
        serde_json::Value::String(s) => string(s),
        // A float, as opposed to an integer of any width, is written with a point or an exponent.
        serde_json::Value::Number(n) if n.to_string().contains(['.', 'e', 'E']) => n
            .as_f64()
            .map_or_else(|| n.to_string(), crate::template::python_float_repr),
        other => serde_json::to_string(other).unwrap_or_default(),
    })
}

pub(super) fn from_json(value: Value) -> Result<Value, Error> {
    parsed_json(&value).map(from_json_value)
}

/// `from_json` as a playbook calls it, where `profile` may name how to read the tags.
pub(super) fn from_json_with_profile(
    state: &minijinja::State,
    value: Value,
    kwargs: Kwargs,
) -> Result<Value, Error> {
    let profile = kwargs.get::<Option<Value>>("profile")?;
    kwargs.assert_all_used()?;
    if profile.is_some_and(|p| p.as_str() == Some("inventory_legacy")) {
        return from_json_legacy(state, &value);
    }
    from_json(value)
}

/// `from_json(profile="inventory_legacy")`: `{"__ansible_unsafe": text}` is that text, untrusted,
/// and every other string is trusted when the JSON it came in is.
fn from_json_legacy(state: &minijinja::State, value: &Value) -> Result<Value, Error> {
    let parsed = parsed_json(value)?;
    let set = crate::tags::get(crate::template::tagged::tags_of(state, value));
    let origin = set
        .origin
        .unwrap_or_else(|| crate::tags::origin_described("<from_json>"));
    let (parsed, tree) = crate::yaml::unsafe_markers(&parsed, origin);
    let tree = tree.filter(|_| set.trusted);
    Ok(crate::template::tagged::kept(state, &parsed, tree.as_ref()))
}

fn parsed_json(value: &Value) -> Result<serde_json::Value, Error> {
    let text = value
        .as_str()
        .ok_or_else(|| invalid("from_json requires a string"))?;
    let (text, lone) = super::surrogates::stand_in(text);
    let text = non_finite_words(&text);
    let mut parsed: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| invalid(crate::pyjson::python_json_error(text.as_bytes(), &e)))?;
    if lone {
        super::surrogates::resolve(&mut parsed).map_err(|e| {
            // The reference chains the refusal, with how to turn the check off, behind the
            // plugin's own sentence.
            let plugin = "The filter plugin 'ansible.builtin.from_json' failed";
            let message = format!("{plugin}: {e}");
            crate::bridge::remember_chain(
                &message,
                vec![
                    format!("{plugin}."),
                    format!(
                        "{e} This check can be disabled with the `MODULE_STRICT_UTF8_RESPONSE` setting."
                    ),
                ],
            );
            crate::template::bridged::raise(message)
        })?;
    }
    Ok(parsed)
}

/// One YAML document read by the engine's own reader; anything that is not a string, `None`
/// included, comes back as it is. Its strings are data, never rendered, so the backslashes of
/// their template literals stay as written (see `yaml::written_strings`).
pub(super) fn from_yaml(value: Value) -> Result<Value, Error> {
    let Some(text) = value.as_str() else {
        return Ok(value);
    };
    let docs = crate::yaml::load_plain(text, "from_yaml").map_err(|e| {
        if crate::yaml::is_second_document(&e) {
            invalid("from_yaml: expected a single document in the stream")
        } else {
            invalid(format!("{e:#}"))
        }
    })?;
    // `load` refuses a second document, so there is at most one.
    match docs.first() {
        None => Ok(Value::from(())),
        Some(doc) => crate::yaml::to_json(doc)
            .map(|mut value| {
                crate::yaml::written_strings(&mut value);
                from_json_value(value)
            })
            .map_err(|e| invalid(format!("from_yaml: {e:#}"))),
    }
}

/// `text` with each `NaN`, `Infinity` and `-Infinity` outside a string written as the string the
/// engine holds such a float in, which serde_json reads: Python's `json.loads` reads the bare
/// words, and `'NaN' | from_json` is `nan`.
fn non_finite_words(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains("NaN") && !text.contains("Infinity") {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut in_string = false;
    let mut escaped = false;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if in_string {
            in_string = escaped || c != '"';
            escaped = !escaped && c == '\\';
        } else if c == '"' {
            in_string = true;
        } else if let Some(word) = ["NaN", "Infinity", "-Infinity"]
            .into_iter()
            .find(|word| rest.starts_with(word))
        {
            let _ = write!(out, "\"\\u0000volant:float:{word}\"");
            rest = &rest[word.len()..];
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    std::borrow::Cow::Owned(out)
}
