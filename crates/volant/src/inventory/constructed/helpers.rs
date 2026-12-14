// SPDX-License-Identifier: GPL-3.0-or-later
//! What the `constructed` plugin's expressions read and how it names what they make: the host's
//! variables, group names and the messages of a failed expression.

use std::collections::HashSet;
use std::sync::LazyLock;

use crate::value::{Map, Value};
use regex::Regex;

use super::Failure;
use crate::inventory::Inventory;
use crate::playbook::python_repr;

/// The variables a host's expressions see: its groups' and its own, and the magic ones.
pub(super) fn host_vars(inv: &Inventory, host: &str) -> crate::tags::Tagged {
    let mut vars = inv.host_with_vars(host).vars;
    vars.insert("inventory_hostname".into(), host.into(), None);
    vars.insert(
        "inventory_hostname_short".into(),
        host.split('.').next().unwrap_or(host).into(),
        None,
    );
    vars.insert("group_names".into(), inv.group_names_of(host).into(), None);
    vars
}

/// Sets a composed variable. The strings of it that no other variable of the host holds were
/// computed, and are marked: a run treats the variable as data, `--list` wraps those strings.
// A computed string equal to an original one (`os | lower` on a lowercase value) stays
// plain here and is wrapped in the reference; tracking the tags would need a tagged value type.
pub(super) fn set_var(
    inv: &mut Inventory,
    host: &str,
    name: &str,
    value: Value,
    vars: &crate::tags::Tagged,
) {
    let mut originals = HashSet::new();
    for (key, v) in vars.iter().filter(|(k, _)| !MAGIC.contains(&k.as_str())) {
        if key != name {
            trusted_leaves(v, vars.tree(key), &mut originals);
        }
    }
    // An empty string is too often a literal to count as a copy, unless the whole value is one.
    originals.remove("");
    // A variable passed through keeps its tags, which a string a vars plugin answered lacks.
    let trusted = |key: &str, v: &Value| {
        let (mut kept, mut every) = (HashSet::new(), HashSet::new());
        trusted_leaves(v, vars.tree(key), &mut kept);
        leaves(v, &mut every);
        kept == every
    };
    let original = vars
        .iter()
        .filter(|(k, _)| !MAGIC.contains(&k.as_str()))
        .any(|(k, v)| v == &value && trusted(k, v));
    let mut all = HashSet::new();
    if !original {
        leaves(&value, &mut all);
    }
    let computed: HashSet<String> = all.difference(&originals).cloned().collect();
    let key = (host.to_string(), name.to_string());
    if computed.is_empty() {
        inv.unsafe_vars.remove(&key);
    } else {
        inv.unsafe_vars.insert(key, computed);
    }
    if let Some(h) = inv.hosts.iter_mut().find(|h| h.name == host) {
        h.vars.insert(name.to_string(), value, None);
    }
}

const MAGIC: [&str; 3] = [
    "inventory_hostname",
    "inventory_hostname_short",
    "group_names",
];

/// Every string in a value but those its tags do not trust, mapping keys left out: a copy of a
/// string a vars plugin answered stays as untrusted as that string.
fn trusted_leaves(value: &Value, tree: Option<&crate::tags::TagTree>, out: &mut HashSet<String>) {
    match value {
        Value::String(s) => {
            let untrusted = tree.is_some_and(|tree| {
                crate::tags::is_known(tree.own()) && !crate::tags::is_trusted(tree.own())
            });
            if !untrusted {
                out.insert(s.to_string());
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                trusted_leaves(item, tree.and_then(|t| t.index(i)), out);
            }
        }
        Value::Object(map) => {
            for (key, item) in map.iter() {
                trusted_leaves(item, tree.and_then(|t| t.at(key)), out);
            }
        }
        _ => {}
    }
}

/// Every string in a value, mapping keys left out.
fn leaves(value: &Value, out: &mut HashSet<String>) {
    match value {
        Value::String(s) => {
            out.insert(s.to_string());
        }
        Value::Array(items) => items.iter().for_each(|v| leaves(v, out)),
        Value::Object(map) => map.values().for_each(|v| leaves(v, out)),
        _ => {}
    }
}

/// Whether a non-string value is a variable passed through, which the reference keeps tagged.
pub(super) fn is_original(value: &Value, vars: &Map<String, Value>) -> bool {
    vars.iter()
        .filter(|(k, _)| !MAGIC.contains(&k.as_str()))
        .any(|(_, v)| v == value)
}

/// `add_group`: the group exists afterwards, and a name with nothing in it is refused.
pub(super) fn add_group(inv: &mut Inventory, name: &str) -> Result<(), Failure> {
    if name.is_empty() {
        return Err(Failure::Chained(
            "Invalid empty/false group name provided: ".to_string(),
        ));
    }
    inv.group_mut(name);
    Ok(())
}

static INVALID_CHARS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\d\W]|[^\w]").expect("a fixed pattern"));

/// The set of invalid characters of a group name as Python prints it, `{'.', '-'}`, or `None`
/// when the name has none. Python's set order changes from one run to the next; this one is the
/// order the characters first appear in.
pub(in crate::inventory) fn invalid_chars_report(name: &str) -> Option<String> {
    let mut seen: Vec<&str> = Vec::new();
    for found in INVALID_CHARS.find_iter(name) {
        if !seen.contains(&found.as_str()) {
            seen.push(found.as_str());
        }
    }
    if seen.is_empty() {
        return None;
    }
    let items: Vec<String> = seen
        .into_iter()
        .map(|c| python_repr(&Value::from(c.to_string())))
        .collect();
    Some(format!("{{{}}}", items.join(", ")))
}

/// `to_safe_group_name(name, force=True, silent=True)`.
pub(super) fn safe_group_name(name: &str) -> String {
    INVALID_CHARS.replace_all(name, "_").into_owned()
}

/// Python's `str()` of a value.
pub(in crate::inventory) fn py_str(value: &Value) -> String {
    match value {
        Value::String(s) => s.to_string(),
        other => python_repr(other),
    }
}

pub(super) fn is_blank(value: &Value) -> bool {
    value.is_null() || value.as_str() == Some("")
}

/// A template failure as the reference words it in a plugin's message: the reason alone. An
/// undefined read names the first name of the expression the host has no value for.
// The engine does not say which name was undefined; the first one not in `vars` is
// right for a plain expression, and a nested attribute keeps the engine's wording.
pub(in crate::inventory) fn reason(error: &str, expr: &str, vars: &Map<String, Value>) -> String {
    let reason = error
        .split_once("The error was: ")
        .map_or(error, |(_, rest)| rest);
    // A call such as `range(nope)` fails in the engine before it says which name was undefined.
    if !reason.starts_with("undefined value") && !reason.contains("cannot convert undefined") {
        return reason.to_string();
    }
    static NAME: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"'[^']*'|"[^"]*"|([.|]\s*|\bis\s+(?:not\s+)?)?\b([A-Za-z_]\w*)"#)
            .expect("a fixed pattern")
    });
    const WORDS: [&str; 10] = [
        "and", "or", "not", "in", "is", "if", "else", "true", "false", "none",
    ];
    NAME.captures_iter(expr)
        .filter(|c| c.get(1).is_none())
        .filter_map(|c| c.get(2))
        // A name followed by `(` is a call (`range(nope)`): the name to report is in its arguments.
        .filter(|m| !expr[m.end()..].trim_start().starts_with('('))
        .map(|m| m.as_str())
        .find(|n| !vars.contains_key(*n) && !WORDS.contains(&n.to_lowercase().as_str()))
        .map_or_else(
            || reason.to_string(),
            |name| format!("'{name}' is undefined"),
        )
}
