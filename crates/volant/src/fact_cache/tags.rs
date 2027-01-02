// SPDX-License-Identifier: GPL-3.0-or-later
//! The tagged form ansible-core caches a fact in, and the tags read back from it: `Origin` and
//! `TrustedAsTemplate`, the two a `set_fact` value carries.

use crate::value::{Map, Value, json};
use std::sync::Arc;

use crate::tags::{Children, TagSet, TagSetId, TagTree};

/// A value as the reference caches it when `set_fact` says `cacheable`: each part with the
/// tags `tree` gives it, and the type the tagging wrapper reads it back by. Booleans, `null` and
/// floats are not taggable there.
pub fn tag(value: &Value, tree: Option<&TagTree>) -> Value {
    if let Some(date) = value.as_str().and_then(crate::yaml::date_text) {
        return dated(&date, tree);
    }
    let (kind, inner) = match value {
        Value::String(_) => ("_AnsibleTaggedStr", value.clone()),
        Value::Number(n) if !n.is_f64() => ("_AnsibleTaggedInt", value.clone()),
        Value::Array(items) => (
            "_AnsibleTaggedList",
            Value::Array(
                items
                    .iter()
                    .enumerate()
                    .map(|(i, v)| tag(v, tree.and_then(|t| t.index(i))))
                    .collect::<Vec<_>>()
                    .into(),
            ),
        ),
        Value::Object(map) => (
            "_AnsibleTaggedDict",
            Value::Object(
                map.iter()
                    .map(|(k, v)| (k.clone(), tag(v, tree.and_then(|t| t.at(k)))))
                    .collect::<Map>()
                    .into(),
            ),
        ),
        other => return other.clone(),
    };
    let tags = tree.map_or_else(Vec::new, |t| wire(t.own()));
    json!({"value": inner, "tags": tags, "__ansible_type": kind})
}

/// What ansible-core writes a `date`, a `datetime` and a `time` as, by the type it reads them back
/// with: the class of the value, and that of the same value with tags.
const DATES: [(&str, &str); 3] = [
    ("AnsibleSerializableDate", "_AnsibleTaggedDate"),
    ("AnsibleSerializableDateTime", "_AnsibleTaggedDateTime"),
    ("AnsibleSerializableTime", "_AnsibleTaggedTime"),
];

/// The cached form of the date `iso` stands for. Only a value with a clock has a `fold`.
fn dated(iso: &str, tree: Option<&TagTree>) -> Value {
    let (plain, tagged) = DATES[match (iso.contains('T'), iso.contains(':')) {
        (true, _) => 1,
        (false, true) => 2,
        (false, false) => 0,
    }];
    let mut inner = Map::new();
    inner.insert("iso8601".into(), iso.into());
    if iso.contains(':') {
        inner.insert("fold".into(), json!(0));
    }
    inner.insert("__ansible_type".into(), plain.into());
    let tags = tree.map_or_else(Vec::new, |t| wire(t.own()));
    json!({"value": Value::from(inner), "tags": tags, "__ansible_type": tagged})
}

/// The wrapper of the date a cached value holds.
fn read_date(value: &Value) -> Option<Value> {
    let kind = value.get("__ansible_type")?.as_str()?;
    let iso = value.get("iso8601")?.as_str()?;
    let known = DATES.iter().any(|(plain, _)| *plain == kind);
    let digits = |b: u8| b.is_ascii_digit() || b"+-T:.".contains(&b);
    (known && iso.bytes().all(digits)).then(|| crate::yaml::date_data(iso).into())
}

/// The tags of a set as the cache writes them, `Origin` first.
fn wire(id: TagSetId) -> Vec<Value> {
    let set = crate::tags::get(id);
    let mut out = Vec::new();
    if let Some(origin) = set.origin {
        let mut tag = Map::new();
        match crate::tags::origin_place(origin) {
            Some((path, line, col)) => {
                tag.insert("path".into(), Value::from(&*path));
                if line > 0 {
                    tag.insert("line_num".into(), line.into());
                }
                if col > 0 {
                    tag.insert("col_num".into(), col.into());
                }
            }
            None => {
                tag.insert(
                    "description".into(),
                    crate::tags::origin_text(origin).into(),
                );
            }
        }
        tag.insert("__ansible_type".into(), "Origin".into());
        out.push(Value::from(tag));
    }
    if set.trusted {
        out.push(json!({"__ansible_type": "TrustedAsTemplate"}));
    }
    out
}

/// The plain value under whatever tagging the writer put on it, and the tree of the `Origin` and
/// `TrustedAsTemplate` tags it held.
pub fn split(value: Value) -> (Value, Option<TagTree>) {
    let (own, value) = match value {
        Value::Object(mut map)
            if map
                .get("__ansible_type")
                .and_then(Value::as_str)
                .is_some_and(|kind| kind.starts_with("_AnsibleTagged"))
                && map.contains_key("value") =>
        {
            let own = map
                .get("tags")
                .and_then(Value::as_array)
                .map_or(TagSetId::NONE, |tags| read(tags));
            (
                own,
                Arc::make_mut(&mut map)
                    .swap_remove("value")
                    .unwrap_or(Value::Null),
            )
        }
        other => (TagSetId::NONE, other),
    };
    let value = read_date(&value).unwrap_or(value);
    match value {
        Value::Object(map) => {
            let mut kids = Vec::new();
            let plain = Arc::unwrap_or_clone(map)
                .into_iter()
                .map(|(k, v)| {
                    let (v, tree) = split(v);
                    if let Some(tree) = tree {
                        kids.push((k.clone(), tree));
                    }
                    (k, v)
                })
                .collect::<Map>()
                .into();
            (
                Value::Object(plain),
                TagTree::node(own, Children::Map(kids.into())),
            )
        }
        Value::Array(items) => {
            let mut kids = Vec::new();
            let plain = Arc::unwrap_or_clone(items)
                .into_iter()
                .enumerate()
                .map(|(i, v)| {
                    let (v, tree) = split(v);
                    if let Some(tree) = tree {
                        kids.push((i, tree));
                    }
                    v
                })
                .collect::<Vec<_>>()
                .into();
            (Value::Array(plain), TagTree::node(own, Children::Seq(kids)))
        }
        other => (other, (!own.is_none()).then_some(TagTree::Leaf(own))),
    }
}

/// The set of the tags of the wire form this process knows.
fn read(tags: &[Value]) -> TagSetId {
    let mut set = TagSet::default();
    for tag in tags {
        let text = |key: &str| tag.get(key).and_then(Value::as_str);
        let number = |key: &str| {
            tag.get(key)
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0)
        };
        match text("__ansible_type") {
            Some("Origin") => {
                set.origin = match (text("path"), text("description")) {
                    (Some(path), _) => Some(crate::tags::origin_at(
                        path,
                        number("line_num"),
                        number("col_num"),
                    )),
                    (None, Some(description)) => Some(crate::tags::origin_described(description)),
                    (None, None) => None,
                };
            }
            Some("TrustedAsTemplate") => set.trusted = true,
            _ => {}
        }
    }
    crate::tags::intern(set)
}
