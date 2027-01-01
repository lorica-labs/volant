// SPDX-License-Identifier: GPL-3.0-or-later
//! Naming what an undefined read could not find, as ansible-core words it: the variable
//! (`'nope' is undefined`), or the attribute with the type it was read from (`object of type
//! 'dict' has no attribute 'b'`). The engine raises one sentence for both and does not say which
//! name it was, so the source is read back against the variables the render saw.

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::LazyLock;

use minijinja::value::ValueKind;
use regex::Regex;

use super::{TemplateError, UNDEFINED, take_failure};

pub(super) mod attrs;
mod marking;
pub(super) use marking::{MARKED, marked, marking, undefined_count};

/// The words that look like a name in an expression and are not one.
const WORDS: [&str; 17] = [
    "and",
    "or",
    "not",
    "in",
    "is",
    "if",
    "else",
    "true",
    "false",
    "none",
    "for",
    "set",
    "elif",
    "endif",
    "endfor",
    "loop",
    "namespace",
];

/// A string literal, or a name with the attribute reads chained on it, then what follows it: a
/// call, or `=` for a keyword argument. A name behind `.`, `|` or `is` is an attribute, a filter or
/// a test, not a variable.
static NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"'[^']*'|"[^"]*"|(\.\s*|\|\s*|\bis\s+(?:not\s+)?)?\b([A-Za-z_]\w*)((?:\s*\.\s*(?:[A-Za-z_]\w*|\d+)|\s*\[\s*(?:'[^']*'|"[^"]*"|-?\d+)\s*\])*)\s*(\(|==|=)?"#,
    )
    .expect("a fixed pattern")
});

static SEGMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"\.\s*([A-Za-z_]\w*)|\[\s*(?:'([^']*)'|"([^"]*)")\s*\]|\.\s*(\d+)|\[\s*(-?\d+)\s*\]"#,
    )
    .expect("a fixed pattern")
});

/// A read that cannot fail: it is the subject of `default` or of `is defined`.
static GUARDED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^\s*(?:\|\s*(?:ansible\.builtin\.)?(?:default|d)\b|is\s+(?:not\s+)?(?:un)?defined\b)",
    )
    .expect("a fixed pattern")
});

static BLOCK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)\{\{(.*?)\}\}|\{%(.*?)%\}").expect("a fixed pattern"));

static BOUND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\{%-?\s*(?:for\s+(.+?)\s+in\b|set\s+(\w+))").expect("a fixed pattern")
});

/// One read chained on a name: an attribute or key, or a number.
enum Segment {
    Key(String),
    Index(i64),
}

/// The Python name of the type a value has.
fn py_type(value: &minijinja::Value) -> &'static str {
    if let Some(date) = value.downcast_object_ref::<super::clock::DateTime>() {
        return date.type_name();
    }
    match value.kind() {
        ValueKind::Undefined => "Undefined",
        ValueKind::None => "NoneType",
        ValueKind::Bool => "bool",
        ValueKind::Number if value.is_integer() => "int",
        ValueKind::Number => "float",
        ValueKind::String => "str",
        ValueKind::Seq | ValueKind::Iterable => "list",
        _ => "dict",
    }
}

/// What reading the attribute `key` that `value` does not have says.
fn no_attribute(value: &minijinja::Value, key: &str) -> String {
    match value.downcast_object_ref::<super::context::CurrentTask>() {
        Some(task) => {
            let said = task.no_attribute(key);
            super::sayings::remember(said.clone());
            said
        }
        None => format!(
            "object of type '{}' has no attribute '{key}'",
            py_type(value)
        ),
    }
}

/// The item at `i` of a list or a string, a negative `i` counted from the end, or what
/// ansible-core 2.19.12 says when there is none: an empty list is one of its lazy lists, and any
/// other list or string answers as an attribute read. A mapping read by a number is not worded
/// here, its sentence depending on where the mapping came from.
fn element(value: &minijinja::Value, i: i64) -> Result<minijinja::Value, Option<String>> {
    let lazy = "ansible._internal._templating._lazy_containers._AnsibleLazyTemplateList";
    if !matches!(value.kind(), ValueKind::Seq | ValueKind::String) {
        let next = value
            .get_item(&minijinja::Value::from(i))
            .unwrap_or(minijinja::Value::UNDEFINED);
        return if next.is_undefined() {
            Err(None)
        } else {
            Ok(next)
        };
    }
    let len = value.len().and_then(|n| i64::try_from(n).ok()).unwrap_or(0);
    let at = if i < 0 { i + len } else { i };
    if (0..len).contains(&at) {
        return value
            .get_item(&minijinja::Value::from(at))
            .map_err(|_| None);
    }
    if len == 0 && value.kind() == ValueKind::Seq {
        return Err(Some(format!("{lazy} object has no element {i}")));
    }
    Err(Some(format!(
        "object of type '{}' has no attribute {i}",
        py_type(value)
    )))
}

/// What the first read in `source` that finds nothing in `ctx` says, if there is one. The check
/// is on the playbook's own expression, in order; a read guarded by `default` or `is defined`
/// is not a candidate. An expression that fails on a later read after an earlier one was guarded
/// and still missing is worded by the earlier one only when that one is not guarded, so the
/// reading can miss, and then the engine's sentence stands.
fn reason(source: &str, ctx: &minijinja::Value) -> Option<String> {
    reasons(source, ctx, false).pop()
}

/// What every read in `source` that finds nothing in `ctx` says, in order: one sentence per
/// undefined item of a `debug: var` list or mapping.
pub(super) fn all_reasons(source: &str, ctx: &minijinja::Value) -> Vec<String> {
    reasons(source, ctx, true)
}

/// The code of `source`: each `{{ }}` and `{% %}` of a template, or all of an expression.
fn code_blocks(source: &str) -> Vec<&str> {
    if source.contains("{{") || source.contains("{%") {
        BLOCK
            .captures_iter(source)
            .filter_map(|c| c.get(1).or_else(|| c.get(2)))
            .map(|m| m.as_str())
            .collect()
    } else {
        vec![source]
    }
}

/// The names `source` binds itself: `for` loop variables and `set` targets.
fn bound_names(source: &str) -> HashSet<String> {
    let mut bound = HashSet::new();
    for c in BOUND.captures_iter(source) {
        for m in [c.get(1), c.get(2)].into_iter().flatten() {
            bound.extend(
                m.as_str()
                    .split(|ch: char| ch == ',' || ch.is_whitespace())
                    .filter(|n| !n.is_empty())
                    .map(str::to_string),
            );
        }
    }
    bound
}

/// The reads of [`reason`]: the first, or with `all` every one.
fn reasons(source: &str, ctx: &minijinja::Value, all: bool) -> Vec<String> {
    let mut found = Vec::new();
    let bound = bound_names(source);
    for code in code_blocks(source) {
        'names: for c in NAME.captures_iter(code) {
            if c.get(1).is_some() {
                continue;
            }
            let Some(root) = c.get(2).map(|m| m.as_str()) else {
                continue;
            };
            let after = c.get(4).map(|m| m.as_str());
            if after == Some("=")
                || WORDS.contains(&root.to_lowercase().as_str())
                || bound.contains(root)
            {
                continue;
            }
            let mut segments: Vec<Segment> = SEGMENT
                .captures_iter(c.get(3).map_or("", |m| m.as_str()))
                .filter_map(
                    |s| match s.get(1).or_else(|| s.get(2)).or_else(|| s.get(3)) {
                        Some(key) => Some(Segment::Key(key.as_str().to_string())),
                        None => s
                            .get(4)
                            .or_else(|| s.get(5))?
                            .as_str()
                            .parse()
                            .ok()
                            .map(Segment::Index),
                    },
                )
                .collect();
            if after == Some("(") {
                // A call: of a function when nothing is chained on it, else of a method, whose
                // name is not an attribute to look for.
                if segments.pop().is_none() {
                    continue;
                }
            } else if GUARDED.is_match(&code[c.get(0).map_or(0, |m| m.end())..]) {
                continue;
            }
            let mut value = ctx.get_attr(root).unwrap_or(minijinja::Value::UNDEFINED);
            if value.is_undefined() {
                // A variable whose template handed back an undefined value that says why, an
                // `undef(hint)`: measured on ansible-core 2.19.12, the hint is the failure.
                if let Some(said) = HANDED.with(|h| h.borrow_mut().take()) {
                    let inner = ctx
                        .downcast_object_ref::<super::Context>()
                        .and_then(|c| c.undefined_in(root));
                    super::written::set_inner(inner.filter(|(why, _)| *why == said));
                    found.push(said);
                    if !all {
                        return found;
                    }
                    continue 'names;
                }
                // A variable whose own template read a name with no value: that read is named.
                let inner = ctx
                    .downcast_object_ref::<super::Context>()
                    .and_then(|c| c.undefined_in(root));
                let said = inner.as_ref().map(|(said, _)| said.clone());
                super::written::set_inner(inner);
                found.push(said.unwrap_or_else(|| format!("'{root}' is undefined")));
                if !all {
                    return found;
                }
                continue 'names;
            }
            for segment in segments {
                value = match segment {
                    Segment::Key(key) => {
                        let next = value.get_attr(&key).unwrap_or(minijinja::Value::UNDEFINED);
                        if next.is_undefined() {
                            found.push(no_attribute(&value, &key));
                            if !all {
                                return found;
                            }
                            continue 'names;
                        }
                        next
                    }
                    Segment::Index(i) => match element(&value, i) {
                        Ok(next) => next,
                        Err(said) => {
                            found.extend(said);
                            if !all {
                                return found;
                            }
                            continue 'names;
                        }
                    },
                };
            }
        }
    }
    found
}

thread_local! {
    /// What the last value a plugin handed back undefined on purpose says when it is read, as
    /// `lookup('env', 'X', default=undef())` does for a variable that is not set.
    static HANDED: RefCell<Option<String>> = const { RefCell::new(None) };
}

thread_local! {
    /// Set for the next expression this thread evaluates: see
    /// [`super::Templar::render_omitting_undefined`].
    static OMIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl super::Templar {
    /// `render_value_tainted` of `raw`, the undefined values inside the list or mapping it renders
    /// to left out, at any depth: what `first_found` does to its terms when a `with_first_found`
    /// loop runs it (`_recurse_terms(terms, omit_undefined=True)`). A value that is undefined
    /// itself still fails.
    pub fn render_omitting_undefined<'a>(
        &self,
        raw: &crate::value::Value,
        vars: impl Into<super::Vars<'a>>,
    ) -> Result<(crate::value::Value, bool), TemplateError> {
        OMIT.set(true);
        let out = self.render_value_tainted(raw, vars);
        OMIT.set(false);
        out
    }
}

/// Whether the expression that starts now leaves the undefined values of its result out. Asked
/// once, by the outermost one: a variable it reads on the way renders as it always does.
pub(super) fn omitting() -> bool {
    OMIT.replace(false)
}

/// `value` without the undefined values inside it, at any depth.
pub(super) fn without_undefined(value: &minijinja::Value) -> minijinja::Value {
    let kept = |item: &minijinja::Value| !item.is_undefined();
    let Ok(items) = value.try_iter() else {
        return value.clone();
    };
    match value.kind() {
        ValueKind::Seq | ValueKind::Iterable => {
            minijinja::Value::from_iter(items.filter(kept).map(|i| without_undefined(&i)))
        }
        ValueKind::Map => minijinja::Value::from_object(
            items
                .filter_map(|key| {
                    let item = value.get_item(&key).ok().filter(kept)?;
                    Some((key, without_undefined(&item)))
                })
                .collect::<indexmap::IndexMap<_, _>>(),
        ),
        _ => value.clone(),
    }
}

thread_local! {
    /// What the last attribute or item read that found nothing says, as ansible-core words it.
    static MISSED_READ: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Notes that reading `key` of `parent` found nothing, for [`named`] to word the failure by when
/// the expression's text does not say which read it was: `{'a': 1}['b']`, `(1.5).x`.
pub(super) fn note_missed_read(parent: &minijinja::Value, key: &minijinja::Value) {
    if parent.is_undefined() {
        return;
    }
    let said = match (key.as_str(), key.as_i64()) {
        (Some(name), _) => Some(no_attribute(parent, name)),
        (None, Some(i)) => element(parent, i).err().flatten(),
        _ => None,
    };
    if said.is_some() {
        MISSED_READ.with(|m| *m.borrow_mut() = said);
    }
}

/// What reading `key` of `parent` that found nothing says, as ansible-core words it; a key that
/// is no name and no index is Jinja2's own `... object has no element ...`.
pub(super) fn missed_saying(parent: &minijinja::Value, key: &minijinja::Value) -> String {
    let named = match (key.as_str(), key.as_i64()) {
        (Some(name), _) => Some(no_attribute(parent, name)),
        (None, Some(i)) => element(parent, i).err().flatten(),
        _ => None,
    };
    named.unwrap_or_else(|| {
        let lazy = "ansible._internal._templating._lazy_containers._AnsibleLazyTemplate";
        let owner = match parent.kind() {
            ValueKind::Seq if !parent.is_tuple() => format!("{lazy}List"),
            ValueKind::Map => format!("{lazy}Dict"),
            _ => py_type(parent).to_string(),
        };
        format!(
            "{owner} object has no element {}",
            super::pymethods::format::repr(key)
        )
    })
}

thread_local! {
    /// How deep the renders running on this thread nest.
    static DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Held while a render runs. The outermost one forgets what the reads of an earlier render
/// said, which only that render's failure could be worded by.
pub(super) struct Rendering;

pub(super) fn rendering() -> Rendering {
    if DEPTH.get() == 0 {
        HANDED.with(|h| h.borrow_mut().take());
        MISSED_READ.with(|m| m.borrow_mut().take());
    }
    DEPTH.set(DEPTH.get() + 1);
    Rendering
}

impl Drop for Rendering {
    fn drop(&mut self) {
        DEPTH.set(DEPTH.get().saturating_sub(1));
    }
}

/// What `undef()` says with no hint of its own.
pub(super) const MANDATORY: &str = "Mandatory variable has not been overridden";

/// Whether the last value handed back undefined on purpose was an `undef()` with no hint.
pub(super) fn handed_mandatory() -> bool {
    HANDED.with(|h| h.borrow().as_deref() == Some(MANDATORY))
}

/// Forgets what an `undef()` said when its value was not the one used, a `default` that did not
/// apply, so that a later failure is not worded by it.
pub(super) fn forget_handed() {
    HANDED.with(|h| h.borrow_mut().take());
}

/// An undefined value that says `why` when it is read: what the reference's `_undef(why)` is.
pub(super) fn undefined_saying(why: String) -> minijinja::Value {
    super::sayings::remember(why.clone());
    HANDED.with(|h| *h.borrow_mut() = Some(why));
    minijinja::Value::UNDEFINED
}

/// `error` with its sentence replaced by the one that names what was missing, when it is the
/// engine's bare one and `source` says which read it was.
pub(super) fn named(error: TemplateError, source: &str, ctx: &minijinja::Value) -> TemplateError {
    let bare = error.0.strip_prefix(UNDEFINED).is_some_and(|rest| {
        rest.trim_start()
            .starts_with("The error was: undefined value")
    });
    if !bare {
        return error;
    }
    super::written::set_inner(None);
    let found = reason(source, ctx)
        .or_else(|| HANDED.with(|h| h.borrow_mut().take()))
        .or_else(|| MISSED_READ.with(|m| m.borrow_mut().take()));
    // Reading a variable can render it, which may leave a failure behind for the next render.
    let _ = take_failure(ctx);
    found.map_or(error, TemplateError)
}

/// minijinja's `map`, with what an item an `attribute=` read found nothing for says when it is
/// read: ansible-core's `object of type 'dict' has no attribute 'name'`, measured. A `default=`
/// leaves no such item.
pub(super) fn map_naming(
    state: &mut minijinja::State,
    value: minijinja::Value,
    args: minijinja::value::Rest<minijinja::value::ValueOrKwargs>,
) -> Result<minijinja::Value, minijinja::Error> {
    let kwarg = |name: &str| {
        args.last()
            .filter(|last| last.is_kwargs())
            .and_then(|kwargs| kwargs.get_attr(name).ok())
            .filter(|found| !found.is_undefined())
    };
    let attribute = kwarg("attribute").filter(|_| kwarg("default").is_none());
    let items = minijinja::filters::map(state, value.clone(), args)?;
    if let Some(attribute) = attribute
        && let Some(i) = items.iter().position(minijinja::Value::is_undefined)
    {
        let from = value.try_iter()?.nth(i).unwrap_or_default();
        undefined_saying(format!(
            "object of type '{}' has no attribute '{attribute}'",
            py_type(&from)
        ));
    }
    Ok(minijinja::Value::from(items))
}
