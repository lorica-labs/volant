// SPDX-License-Identifier: GPL-3.0-or-later
//! The secrets of the run and their masking, as ansible-core 2.22.1's `SecretMasker`
//! (`module_utils/_internal/_secrets.py`) keeps and applies them.
//!
//! A registered value is stripped of the spaces, tabs and line ends around it, and one that
//! strips to nothing is ignored. Every occurrence of it is then replaced by [`PLACEHOLDER`] in
//! what the run displays, whatever its length and wherever it stands, inside a word included:
//! measured, `ab` registered turns `xyabcabz` into `xy$REDACTED$c$REDACTED$z`. Its JSON-escaped
//! forms (Python's `encode_basestring_ascii` and `encode_basestring`, without quotes) are found
//! too. Occurrences that overlap or touch become one placeholder. Nothing is ever unregistered.

pub(crate) mod input;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
#[cfg(not(test))]
use std::sync::LazyLock;
use std::sync::RwLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use aho_corasick::AhoCorasick;

use crate::value::{Map, Value};

/// What a secret is replaced by.
pub const PLACEHOLDER: &str = "$REDACTED$";

/// Stripped from both ends of a value before it is registered: `_STRIP_CHARS`.
const STRIP: [char; 4] = [' ', '\t', '\r', '\n'];

#[derive(Default)]
struct Registry {
    /// The secrets, in the order they were registered.
    secrets: Vec<String>,
    known: HashSet<String>,
    /// Every text the matcher looks for, its pattern number its index.
    patterns: Vec<String>,
    /// For each pattern, the number of the secret it was first registered for.
    owners: Vec<usize>,
    /// The secret a JSON-escaped form stands for, for forms that differ from it.
    json_forms: HashMap<String, String>,
    /// Built on the first search after a registration: they come in bursts.
    matcher: Option<AhoCorasick>,
}

#[cfg(not(test))]
static REGISTRY: LazyLock<RwLock<Registry>> = LazyLock::new(RwLock::default);

/// How many secrets are registered, read before any lock: masking with none registered is
/// this one load.
#[cfg(not(test))]
static COUNT: AtomicUsize = AtomicUsize::new(0);

#[cfg(not(test))]
fn registry() -> &'static RwLock<Registry> {
    &REGISTRY
}

#[cfg(not(test))]
fn count() -> &'static AtomicUsize {
    &COUNT
}

// A test registers on its own thread, so tests running side by side never mask each other.
#[cfg(test)]
thread_local! {
    static LOCAL: (&'static RwLock<Registry>, &'static AtomicUsize) =
        (Box::leak(Box::default()), Box::leak(Box::default()));
}

#[cfg(test)]
fn registry() -> &'static RwLock<Registry> {
    LOCAL.with(|local| local.0)
}

#[cfg(test)]
fn count() -> &'static AtomicUsize {
    LOCAL.with(|local| local.1)
}

/// Registers `secret` for masking.
pub fn register(secret: &str) {
    register_all([secret]);
}

/// Registers every secret of `secrets` for masking.
pub fn register_all<'a>(secrets: impl IntoIterator<Item = &'a str>) {
    let mut registry = registry()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for secret in secrets {
        let secret = secret.trim_matches(STRIP);
        if secret.is_empty() || !registry.known.insert(secret.to_string()) {
            continue;
        }
        registry.secrets.push(secret.to_string());
        let ascii = json_form(secret, true);
        let mut forms = vec![secret.to_string()];
        if ascii != secret {
            forms.push(json_form(secret, false));
            forms.push(ascii);
        }
        for form in forms {
            if form != secret {
                registry.json_forms.insert(form.clone(), secret.to_string());
            }
            if !registry.patterns.contains(&form) {
                let owner = registry.secrets.len() - 1;
                registry.patterns.push(form);
                registry.owners.push(owner);
            }
        }
        registry.matcher = None;
    }
    count().store(registry.secrets.len(), Ordering::Release);
}

/// Registers every text and number `value` holds as a mapping's value or a list's item, at any
/// depth, but no key and no boolean: what ansible-core's loader registers of a document read from
/// a vaulted file (`sensitive_source_data`).
pub fn register_scalars(value: &Value) {
    fn walk<'a>(value: &'a Value, out: &mut Vec<Cow<'a, str>>) {
        let items: Box<dyn Iterator<Item = &Value>> = match value {
            Value::Object(map) => Box::new(map.values()),
            Value::Array(items) => Box::new(items.iter()),
            _ => return,
        };
        for item in items {
            match item {
                Value::String(text) => out.push(text.as_str().into()),
                Value::Number(number) => out.push(number.to_string().into()),
                _ => walk(item, out),
            }
        }
    }
    let mut found = Vec::new();
    walk(value, &mut found);
    if !found.is_empty() {
        register_all(found.iter().map(AsRef::as_ref));
    }
}

thread_local! {
    /// How many of the secrets, first registered first, masking on this thread looks for.
    static HORIZON: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}

/// How many secrets are registered now: a mark to show something later as it would show now,
/// with [`as_of`].
pub fn generation() -> usize {
    count().load(Ordering::Acquire)
}

/// `f`, with masking on this thread looking only for the first `known` secrets: a line produced
/// before a later task registered a value is shown in clear, as the reference shows it before
/// that task runs.
pub fn as_of<T>(known: usize, f: impl FnOnce() -> T) -> T {
    let outer = HORIZON.replace(known);
    let out = f();
    HORIZON.set(outer);
    out
}

/// Whether any secret is registered.
pub fn any() -> bool {
    count().load(Ordering::Acquire) > 0
}

/// The secrets registered after the first `seen`, and how many there are now: what a helper
/// process that has heard of `seen` of them is told next.
pub fn since(seen: usize) -> (usize, Vec<String>) {
    if count().load(Ordering::Acquire) <= seen {
        return (seen, Vec::new());
    }
    let registry = registry()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let all = &registry.secrets;
    (all.len(), all.get(seen..).unwrap_or_default().to_vec())
}

/// `request`, a JSON object for a Python helper, with the secrets registered since that helper
/// last heard of them in front: it registers them before it reads the rest, so what it masks is
/// what the run masks. `seen` is how many it has heard of.
pub fn told<'a>(request: &'a [u8], seen: &mut usize) -> Cow<'a, [u8]> {
    let (now, new) = since(*seen);
    *seen = now;
    let (false, Some(rest)) = (new.is_empty(), request.strip_prefix(b"{")) else {
        return Cow::Borrowed(request);
    };
    let list = serde_json::to_string(&new).unwrap_or_else(|_| "[]".into());
    let mut out = Vec::with_capacity(request.len() + list.len() + 12);
    out.extend_from_slice(b"{\"secrets\":");
    out.extend_from_slice(list.as_bytes());
    out.push(b',');
    out.extend_from_slice(rest);
    Cow::Owned(out)
}

/// `text` with every registered secret replaced by [`PLACEHOLDER`].
pub fn mask(text: &str) -> Cow<'_, str> {
    mask_with(text, PLACEHOLDER)
}

/// `text` with every registered secret replaced by `placeholder`: `mask_string`.
pub fn mask_with<'a>(text: &'a str, placeholder: &str) -> Cow<'a, str> {
    if text.is_empty() || !any() {
        return Cow::Borrowed(text);
    }
    let spans = merged(search(text, |_, start, end| (start, end)));
    if spans.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (start, end) in spans {
        out.push_str(&text[at..start]);
        out.push_str(placeholder);
        at = end;
    }
    out.push_str(&text[at..]);
    Cow::Owned(out)
}

/// The registered secrets found in a JSON document, as the values they are rather than as the
/// document escapes them: `secrets_in_json`, what a module is given to register before it runs.
pub fn in_json(text: &str) -> Vec<String> {
    if text.is_empty() || !any() {
        return Vec::new();
    }
    let mut found: Vec<String> = search(text, |registry, start, end| {
        let form = &text[start..end];
        registry
            .json_forms
            .get(form)
            .cloned()
            .unwrap_or_else(|| form.to_string())
    });
    found.sort();
    found.dedup();
    found
}

/// Every occurrence of every pattern in `text`, overlaps included, through `each`.
fn search<T>(text: &str, each: impl Fn(&Registry, usize, usize) -> T) -> Vec<T> {
    let horizon = HORIZON.get();
    let scan = |registry: &Registry, matcher: &AhoCorasick| {
        matcher
            .find_overlapping_iter(text)
            .filter(|m| registry.owners[m.pattern().as_usize()] < horizon)
            .map(|m| each(registry, m.start(), m.end()))
            .collect()
    };
    {
        let registry = registry()
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(matcher) = &registry.matcher {
            return scan(&registry, matcher);
        }
    }
    let mut registry = registry()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if registry.matcher.is_none() {
        // The patterns are plain text, and an automaton over them always builds.
        registry.matcher = AhoCorasick::new(&registry.patterns).ok();
    }
    let Some(matcher) = registry.matcher.clone() else {
        return Vec::new();
    };
    scan(&registry, &matcher)
}

/// Spans sorted, and those that overlap or touch made one: `_merge_spans`.
fn merged(mut spans: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    spans.sort_unstable();
    let mut out: Vec<(usize, usize)> = Vec::with_capacity(spans.len());
    for (start, end) in spans {
        match out.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => out.push((start, end)),
        }
    }
    out
}

/// `text` as `json.dumps` writes it, without the quotes: with `ensure_ascii`, Python's
/// `encode_basestring_ascii`, else `encode_basestring`.
fn json_form(text: &str, ascii: bool) -> String {
    let quoted = crate::template::python_json(&Value::from(text), None, false, ascii, 0);
    quoted[1..quoted.len() - 1].to_string()
}

/// A result with every registered secret masked in its keys and values, borrowed when it holds
/// none: `mask_object` with `stdout_lines` and `stderr_lines` rebuilt from the masked
/// `stdout` and `stderr` they split. A number holding a secret becomes the masked text; a masked
/// key that collides with another is suffixed ` (2)`, ` (3)`... What the callbacks are handed
/// (`CallbackTaskResult.result`); the recap and the Python callbacks, which mask in their own
/// process, read the real one.
pub fn mask_result(result: &crate::value::TaskResult) -> Cow<'_, crate::value::TaskResult> {
    mask_map(&result.0).map_or(Cow::Borrowed(result), |map| {
        Cow::Owned(crate::value::TaskResult(map))
    })
}

/// `map` with the run's secrets masked, as [`mask_result`] masks a result, or `None` when it
/// holds none.
pub fn mask_map(map: &Map) -> Option<Map> {
    if !any() {
        return None;
    }
    walk_map(map)
}

fn walk(value: &Value) -> Option<Value> {
    match value {
        Value::Null | Value::Bool(_) => None,
        Value::String(text) => match mask(text) {
            Cow::Owned(masked) => Some(Value::from(masked)),
            Cow::Borrowed(_) => None,
        },
        Value::Number(number) => {
            let text = number.to_string();
            match mask(&text) {
                Cow::Owned(masked) => Some(Value::from(masked)),
                Cow::Borrowed(_) => None,
            }
        }
        Value::Array(items) => {
            let masked: Vec<Option<Value>> = items.iter().map(walk).collect();
            masked.iter().any(Option::is_some).then(|| {
                let out: Vec<Value> = masked
                    .into_iter()
                    .zip(items.iter())
                    .map(|(new, old)| new.unwrap_or_else(|| old.clone()))
                    .collect();
                Value::Array(std::sync::Arc::new(out))
            })
        }
        Value::Object(map) => walk_map(map).map(Value::from),
    }
}

const LINES_KEYS: [(&str, &str); 2] = [("stdout", "stdout_lines"), ("stderr", "stderr_lines")];

fn walk_map(map: &Map) -> Option<Map> {
    // The lines keys that are their text's `splitlines()`: rebuilt from the masked text.
    let derived: Vec<(&str, &str)> = LINES_KEYS
        .into_iter()
        .filter(|(text, lines)| {
            let Some(Value::String(text)) = map.get(*text) else {
                return false;
            };
            let split = crate::executor::splitlines(text, usize::MAX);
            match (map.get(*lines), split) {
                (Some(Value::Array(got)), Some(split)) => {
                    got.len() == split.len()
                        && got.iter().zip(split).all(|(g, s)| g.as_str() == Some(s))
                }
                _ => false,
            }
        })
        .collect();
    let mut out = Map::with_capacity(map.len());
    let mut changed = false;
    let mut renamed: HashMap<&str, String> = HashMap::new();
    for (key, item) in map {
        let mut new_key = mask(key).into_owned();
        let new_item = if derived.iter().any(|(_, lines)| lines == key) {
            None
        } else {
            walk(item)
        };
        changed |= new_key != *key || new_item.is_some();
        if out.contains_key(&new_key) {
            let mut suffix = 2;
            while out.contains_key(&format!("{new_key} ({suffix})")) {
                suffix += 1;
            }
            new_key = format!("{new_key} ({suffix})");
        }
        if LINES_KEYS.iter().any(|(t, l)| t == key || l == key) {
            renamed.insert(key.as_str(), new_key.clone());
        }
        out.insert(new_key, new_item.unwrap_or_else(|| item.clone()));
    }
    for (text, lines) in derived {
        let (Some(text_key), Some(lines_key)) = (renamed.get(text), renamed.get(lines)) else {
            continue;
        };
        if map.get(text) == out.get(text_key) {
            continue;
        }
        let Some(Value::String(masked)) = out.get(text_key) else {
            continue;
        };
        let split: Vec<Value> = crate::executor::splitlines(masked, usize::MAX)
            .unwrap_or_default()
            .into_iter()
            .map(Value::from)
            .collect();
        out.insert(lines_key.clone(), Value::Array(std::sync::Arc::new(split)));
    }
    changed.then_some(out)
}

#[cfg(test)]
mod tests;
