// SPDX-License-Identifier: GPL-3.0-or-later
//! The arguments of `dnf`, inside what the native answers: plain package names, installed.

use serde_json::{Map, Value};

/// The package names asked, or why the task is not the native's. A reason names an argument,
/// never its value.
pub(super) fn names(args: &Map<String, Value>) -> Result<Vec<String>, String> {
    if let Some(key) = args
        .keys()
        .find(|key| !matches!(key.as_str(), "name" | "pkg" | "state"))
    {
        return Err(format!("the argument {key} is not read by the native dnf"));
    }
    match args.get("state") {
        None | Some(Value::Null) => {}
        Some(Value::String(state)) if state == "present" || state == "installed" => {}
        Some(_) => return Err("the native dnf answers state present or installed only".into()),
    }
    let given = match (args.get("name"), args.get("pkg")) {
        (Some(_), Some(_)) => return Err("both name and pkg are given".into()),
        (Some(value), None) | (None, Some(value)) => value,
        (None, None) => return Err("no name is given".into()),
    };
    let items: Vec<&str> = match given {
        Value::String(text) => text.split(',').collect(),
        Value::Array(list) => list
            .iter()
            .map(|item| {
                item.as_str()
                    .ok_or("name holds an item that is not a string")
            })
            .collect::<Result<_, _>>()?,
        _ => return Err("name is neither a string nor a list".into()),
    };
    if items.is_empty() {
        return Err("name is empty".into());
    }
    if !items.iter().all(|item| plain(item)) {
        return Err("name holds something other than an exact package name".into());
    }
    Ok(items.into_iter().map(str::to_string).collect())
}

/// `^[A-Za-z0-9][A-Za-z0-9+_.-]*$`, and a dot is followed by a digit at its last place: that
/// leaves out globs, groups, paths, URLs, versions, epochs, `name.arch` and spaces.
fn plain(item: &str) -> bool {
    let mut chars = item.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || "+_.-".contains(c))
        && item
            .rsplit_once('.')
            .is_none_or(|(_, tail)| tail.starts_with(|c: char| c.is_ascii_digit()))
}
