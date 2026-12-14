// SPDX-License-Identifier: GPL-3.0-or-later
//! Ansible's JSON text, as the callback prints a result body.
//!
//! Every level writes into the one buffer: built level by level, a large result such as a
//! command's `stdout_lines` was copied once per level it sits under.

use crate::value::{Map, Value};

/// Ansible dumps results as JSON with sorted keys and `": "` and `", "` separators.
pub(crate) fn ansible_json(value: &Value) -> String {
    let mut out = String::with_capacity(room(value, 0, 0));
    write_flat(value, &mut out);
    out
}

fn write_flat(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            out.push('{');
            for (i, key) in sorted_keys(map).into_iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_key(key, out);
                write_flat(&map[key], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_flat(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&crate::template::json_text(other)),
    }
}

/// `json.dumps(value, indent=4, sort_keys=True, ensure_ascii=False)`: one key or item per line,
/// `,` at the end of each but the last, an empty mapping or list kept as `{}` or `[]`.
pub(crate) fn ansible_json_indented(value: &Value, depth: usize) -> String {
    dumps_indented(value, depth, 4)
}

/// [`ansible_json_indented`] with `step` spaces per level.
pub(super) fn dumps_indented(value: &Value, depth: usize, step: usize) -> String {
    let mut out = String::with_capacity(room(value, depth, step));
    write_indented(value, depth, step, &mut out);
    out
}

fn write_indented(value: &Value, depth: usize, step: usize, out: &mut String) {
    let pad = |depth: usize, out: &mut String| out.extend(std::iter::repeat_n(' ', step * depth));
    match value {
        Value::Object(map) if !map.is_empty() => {
            out.push_str("{\n");
            for (i, key) in sorted_keys(map).into_iter().enumerate() {
                if i > 0 {
                    out.push_str(",\n");
                }
                pad(depth + 1, out);
                write_key(key, out);
                write_indented(&map[key], depth + 1, step, out);
            }
            out.push('\n');
            pad(depth, out);
            out.push('}');
        }
        Value::Array(items) if !items.is_empty() => {
            out.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(",\n");
                }
                pad(depth + 1, out);
                write_indented(item, depth + 1, step, out);
            }
            out.push('\n');
            pad(depth, out);
            out.push(']');
        }
        other => write_flat(other, out),
    }
}

fn sorted_keys(map: &Map<String, Value>) -> Vec<&String> {
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort();
    keys
}

/// `"key": `, the key quoted as JSON.
fn write_key(key: &str, out: &mut String) {
    out.push_str(&serde_json::to_string(key).unwrap_or_default());
    out.push_str(": ");
}

/// About the length of the text of `value`, a little over: grown by doubling, a buffer for a
/// result of megabytes would take twice its text.
fn room(value: &Value, depth: usize, step: usize) -> usize {
    let pad = step * (depth + 1) + 3;
    match value {
        Value::Object(map) => {
            let fields = map
                .iter()
                .map(|(k, v)| k.len() + 4 + pad + room(v, depth + 1, step));
            fields.sum::<usize>() + pad + 2
        }
        Value::Array(items) => {
            let items = items.iter().map(|v| pad + room(v, depth + 1, step));
            items.sum::<usize>() + pad + 2
        }
        Value::String(text) => text.len() + text.len() / 8 + 2,
        _ => 24,
    }
}
