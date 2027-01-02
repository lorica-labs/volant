// SPDX-License-Identifier: GPL-3.0-or-later
//! Loop items: `loop`, `with_*` and their options.

use crate::value::{Map, Value};
use std::sync::Arc;

use crate::playbook::PlayTask;
use crate::tags::TagTree;
use crate::template::{Templar, TemplateError, UNDEFINED};
use crate::vars::HostVars;

use super::item::KEYWORD_ERROR;
use crate::executor::as_bool_value;

/// What `loop_control`'s `extended`, `extended_allitems` and `pause` come to once rendered.
pub(super) struct LoopOptions {
    pub(in crate::executor) extended: bool,
    pub(in crate::executor) allitems: bool,
    pub(in crate::executor) pause: Option<std::time::Duration>,
    /// `loop_var`, rendered: measured on ansible-core 2.19.12, `loop_var: "{{ name }}"` binds
    /// the item to the name it renders to.
    pub(in crate::executor) loop_var: String,
}

/// The three `loop_control` fields the reference templates per task, rendered against `vars` and
/// converted. Measured on ansible-core 2.19.12: a value that does not convert fails the task
/// with `Error processing keyword 'pause': The value 'nope' could not be converted to 'float'.`,
/// and an undefined name with `Error processing keyword 'pause': 'x' is undefined`; a negative
/// `pause` is accepted and waits for nothing.
pub(super) fn loop_options(
    task: &PlayTask,
    vars: &HostVars,
    templar: &Templar,
) -> Result<LoopOptions, TemplateError> {
    let rendered = |key: &str, raw: &Option<Value>| -> Result<Option<Value>, TemplateError> {
        raw.as_ref()
            .map(|raw| {
                templar
                    .render_value(raw, vars)
                    .map_err(|e| TemplateError(format!("{KEYWORD_ERROR}'{key}': {}", e.0)))
            })
            .transpose()
    };
    let unconverted = |key: &str, value: &Value, to: &str| {
        let shown = match value {
            Value::String(s) => s.clone(),
            other => other.to_string().into(),
        };
        TemplateError(format!(
            "{KEYWORD_ERROR}'{key}': The value '{shown}' could not be converted to '{to}'."
        ))
    };
    let flag = |key: &str, raw: &Option<Value>, default: bool| -> Result<bool, TemplateError> {
        match rendered(key, raw)? {
            None => Ok(default),
            Some(Value::Number(n)) if n.as_i64() == Some(0) => Ok(false),
            Some(Value::Number(n)) if n.as_i64() == Some(1) => Ok(true),
            Some(value) => as_bool_value(&value).ok_or_else(|| unconverted(key, &value, "bool")),
        }
    };
    let pause = match rendered("pause", &task.loop_pause)? {
        None => None,
        Some(value) => {
            let seconds = match &value {
                Value::Number(n) => n.as_f64(),
                Value::Bool(b) => Some(f64::from(u8::from(*b))),
                Value::String(s) => s.trim().parse::<f64>().ok(),
                _ => None,
            }
            .ok_or_else(|| unconverted("pause", &value, "float"))?;
            if seconds > 0.0 {
                Some(
                    std::time::Duration::try_from_secs_f64(seconds)
                        .map_err(|_| unconverted("pause", &value, "float"))?,
                )
            } else {
                None
            }
        }
    };
    let loop_var = match rendered("loop_var", &Some(Value::from(task.loop_var.clone())))? {
        Some(Value::String(name)) => name,
        _ => Arc::new(task.loop_var.clone()),
    };
    // Measured on ansible-core 2.22.1: `loop_var: "0"` fails the task with `Invalid 'loop_var':
    // Invalid variable name '0'.`, and `index_var` the same way.
    let names = [
        ("loop_var", Some(loop_var.as_str())),
        ("index_var", task.index_var.as_deref()),
    ];
    for (key, name) in names {
        if let Some(why) = name.and_then(|n| crate::playbook::invalid_variable_name(&n.into())) {
            return Err(TemplateError(format!("Invalid '{key}': {why}")));
        }
    }
    Ok(LoopOptions {
        extended: flag("extended", &task.loop_extended, false)?,
        allitems: flag("extended_allitems", &task.loop_allitems, true)?,
        pause,
        loop_var: loop_var.to_string(),
    })
}

/// The variables built from a name `task`'s loop binds again, as written: those of an include whose
/// own loop bound that name. Measured on ansible-core 2.22.1: `vars: {pkg: "{{ item }}"}` of a
/// looped include reads the items of a loop in the file it brings in.
pub(super) fn built_from_rebound(task: &PlayTask, merged: &HostVars) -> crate::tags::Tagged {
    if task.loop_items.is_none() {
        return crate::tags::Tagged::default();
    }
    let bound: Vec<&str> = [Some(&task.loop_var), task.index_var.as_ref()]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .chain(task.loop_extended.is_some().then_some("ansible_loop"))
        .filter(|name| merged.map.get(*name).is_some())
        .collect();
    if bound.is_empty() {
        return crate::tags::Tagged::default();
    }
    super::carry::Carry::built_from(&bound, merged)
}

/// Whether the task's loop is `extended`, rendered against `vars`.
pub(in crate::executor) fn extended(task: &PlayTask, vars: &HostVars, templar: &Templar) -> bool {
    loop_options(task, vars, templar).is_ok_and(|options| options.extended)
}

/// A loop that is `omit` as a whole. Measured on ansible-core 2.19.12: no `Task failed: ` in
/// front, and the error points at the loop's value.
pub(in crate::executor) const OMIT_SCALAR: &str = "A template was resolved to an Omit scalar.";

/// The start of the error of a `loop` that renders to something other than a list, which the
/// value's type ends. Measured on ansible-core 2.19.12, with the help line that follows it.
pub(in crate::executor) const NOT_A_LIST: &str = "The `loop` value must resolve to a 'list', not '";
pub(in crate::executor) const NOT_A_LIST_HELP: &str =
    "Provide a list of items/templates, or a template resolving to a list.";

/// The items of a loop, each with its tags.
pub(super) type LoopItems = Vec<(Value, Option<TagTree>)>;

/// The items a `loop:` or `with_items:` walks with their tags, and whether they came from a
/// managed host.
pub(super) fn loop_list(
    templar: &Templar,
    task: &PlayTask,
    raw: &Value,
    vars: &HostVars,
) -> Result<(LoopItems, bool), TemplateError> {
    crate::profile::count(crate::profile::Counter::RenderLoop, 1);
    crate::template::forget_path();
    // A bytes item stays bytes, as the reference's loop item does.
    let (rendered, tainted, tree) = crate::template::keeping_bytes(|| {
        let origin_of = |path: &str| task.value_origins.get(&format!("loop{path}")).cloned();
        crate::template::placing(raw.as_str(), &origin_of, || {
            templar.render_value_tagged(raw, vars)
        })
    })?;
    // A loop over an unknown value goes over the items the recording looped over.
    let recorded = rendered
        .as_str()
        .and_then(crate::template::unknown::reason_in)
        .and_then(|_| crate::shadow::replay::recorded_items(task));
    if rendered.as_str() == Some(crate::vars::omit_token()) {
        return Err(TemplateError(OMIT_SCALAR.into()));
    }
    let list = match (recorded, rendered) {
        (Some(items), _) => items.into_iter().map(|item| (item, None)).collect(),
        (None, Value::Array(items)) => without_omit(Arc::unwrap_or_clone(items), tree.as_ref()),
        // `with_items` takes anything that is not a list as a list of one.
        (None, other) if task.with_items => vec![(other, tree)],
        (None, other) => {
            return Err(TemplateError(format!(
                "{NOT_A_LIST}{}'.",
                crate::executor::python_type(&other)
            )));
        }
    };
    // `with_items` flattens one level; `loop` does not.
    let list = if task.with_items {
        flatten_once(list)
    } else {
        list
    };
    Ok((list, tainted))
}

/// `items` without those that are `omit`, each kept one without the `omit` inside it at any
/// depth, as the reference finalizes the loop's template: `[1, '{{ omit }}']` loops once, and
/// `{k: '{{ omit }}'}` is `{}`. An item that lost a value inside it has tags that no longer line up
/// with its elements, so it is bound as data.
fn without_omit(items: Vec<Value>, tree: Option<&TagTree>) -> LoopItems {
    let omit = crate::vars::omit_token();
    let tree_of = |i| tree.and_then(|tree| tree.index(i)).cloned();
    let items = items.into_iter().enumerate();
    items
        .filter(|(_, item)| item.as_str() != Some(omit))
        .map(|(i, mut item)| {
            if !holds_omit(&item) {
                return (item, tree_of(i));
            }
            super::escalation::remove_omit(&mut item);
            (item, Some(crate::tags::from_host(None)))
        })
        .collect()
}

fn holds_omit(value: &Value) -> bool {
    match value {
        Value::String(s) => s.as_str() == crate::vars::omit_token(),
        Value::Array(items) => items.iter().any(holds_omit),
        Value::Object(map) => map.values().any(holds_omit),
        _ => false,
    }
}

/// `items`, the elements of a list whose tags are `tree`, each with its own.
fn with_their_tags(items: Vec<Value>, tree: Option<&TagTree>) -> LoopItems {
    let tree_of = |i| tree.and_then(|tree| tree.index(i)).cloned();
    let items = items.into_iter().enumerate();
    items.map(|(i, item)| (item, tree_of(i))).collect()
}

/// The items of a `with_<lookup>` loop: the terms, rendered, handed to the lookup as its
/// arguments, and what it returns taken as a list. Read from ansible-core 2.19.12's
/// `TaskExecutor._get_loop_items`: a string term is resolved and anything that is not a list
/// becomes a list of one, and the lookup runs with `wantlist=True`.
///
/// `with_first_found` alone drops a term inside the list that renders undefined: its plugin does
/// that when it is invoked as `with_` (`_recurse_terms(terms, omit_undefined=True)`). This is what
/// lets the `raspberrypi` role's task, which names `detected_distribution` before any host has
/// set it, reach its `when` on a host that is not a Pi.
///
/// The second half of the answer is whether the terms read a managed host. A path the lookup
/// found is controller content, but one built from a fact is not the playbook's own choice, so
/// the items of such a loop are bound as data, like those of a `loop:` over a registered list.
pub(super) fn with_lookup_items(
    templar: &Templar,
    lookup: &str,
    raw: &Value,
    vars: &HostVars,
) -> Result<(LoopItems, bool), TemplateError> {
    let mut tainted = false;
    // A term written as one string is resolved before the lookup sees it (`resolve_to_container`
    // in `_get_loop_items`), so an undefined variable there is an error even for `first_found`;
    // one inside the list it resolves to is left out.
    let omit_undefined = lookup == "first_found" && !raw.is_string();
    crate::profile::count(crate::profile::Counter::RenderLoop, 1);
    let terms = if lookup == "first_found" && raw.is_string() {
        let (terms, from_host) = templar.render_omitting_undefined(raw, vars)?;
        tainted |= from_host;
        Some(terms)
    } else {
        render_terms(templar, raw, vars, omit_undefined, &mut tainted)?
    };
    let terms = match terms {
        Some(Value::Array(terms)) => Arc::unwrap_or_clone(terms),
        Some(term) => vec![term],
        None => Vec::new(),
    };
    // Bound in a copy only this call reads, under a name no playbook writes: the terms reach the
    // lookup as values, never as text to compile. A read of the name gives them as bound.
    const TERMS: &str = "__volant_with_terms";
    let mut scope = vars.clone();
    scope.insert(TERMS.into(), Value::from(terms));
    let (found, from_lookup) = templar.evaluate_tainted(
        &format!("lookup({lookup:?}, *{TERMS}, wantlist=True)"),
        &scope,
    )?;
    // What a lookup read at run time is data, as a host's answer is: its items are never rendered.
    tainted |= from_lookup;
    let list = match found {
        Value::Array(list) => Arc::unwrap_or_clone(list),
        one => vec![one],
    };
    Ok((list.into_iter().map(|item| (item, None)).collect(), tainted))
}

/// `err`, a loop whose value, or an item of it, is a template that read a missing name, worded as the reference
/// words it: `Task failed: 'name' is undefined`. An error that does not name what was missing
/// keeps the engine's sentence.
pub(super) fn named_undefined(raw: &Value, err: TemplateError) -> TemplateError {
    if (raw.is_string() || raw.is_array()) && is_named(&err.0) {
        TemplateError(format!("Task failed: {}", err.0))
    } else {
        err
    }
}

/// Whether `text` is a sentence that names what was missing, not the engine's own.
fn is_named(text: &str) -> bool {
    !text.starts_with(UNDEFINED) && TemplateError(text.to_string()).is_undefined()
}

/// The names `C.COMMON_CONNECTION_VARS` and the loop itself keep.
const KEPT_NAMES: [&str; 14] = [
    "ansible_index_var",
    "ansible_loop",
    "ansible_loop_var",
    "ansible_connection",
    "ansible_host",
    "ansible_user",
    "ansible_shell_executable",
    "ansible_port",
    "ansible_pipelining",
    "ansible_password",
    "ansible_timeout",
    "ansible_shell_type",
    "ansible_module_compression",
    "ansible_private_key_file",
];

/// Warns when `loop_var` or the task's `index_var` names a variable the host has already, a name
/// of [`KEPT_NAMES`], or the same name twice. Measured on ansible-core 2.22.1
/// (`TaskExecutor._check_loop_control`): at the name, once per place, and never for a loop over
/// nothing.
pub(super) fn warn_of_taken_names(task: &PlayTask, loop_var: &str, vars: &HostVars) {
    let index_var = task.index_var.as_deref();
    for (key, name) in [("loop_var", Some(loop_var)), ("index_var", index_var)] {
        let Some(name) = name else { continue };
        let known = ["vars", "hostvars"].contains(&name) || vars.get(name).is_some();
        let conflict = if known && name != "omit" {
            "already in use"
        } else if KEPT_NAMES.contains(&name) {
            "reserved"
        } else if index_var == Some(loop_var) {
            "used more than once"
        } else {
            continue;
        };
        let at = task.value_origins.get(&format!("loop_control.{key}"));
        let place = at.map_or_else(
            || format!("Origin: <unknown>\n\n{name}"),
            crate::render::source_context,
        );
        crate::render::warn_once(&format!(
            "[WARNING]: The variable {} is {conflict}.\n{place}\n\nYou should set the `{key}` value in the `loop_control` option for the task to something else to avoid variable collisions and unexpected behavior.\n\n",
            crate::playbook::python_str_repr(name)
        ));
    }
}

/// The chain of a failed loop whose value was named undefined by [`named_undefined`]: the task,
/// then the value at where it was written.
pub(in crate::executor) fn undefined_causes(task: &PlayTask, message: &str) -> Option<Value> {
    let sentence = message.strip_prefix("Task failed: ")?;
    let at = match task.loop_items.as_ref()? {
        Value::String(_) => "loop".to_string(),
        _ => format!("loop{}", crate::template::nested_path(sentence)?),
    };
    is_named(sentence).then(|| {
        let at = task.value_origins.get(&at);
        crate::value::json!([crate::render::cause(sentence, at, None)])
    })
}

/// Every string of `raw` rendered on its own, so an undefined one can be left out rather than
/// fail the whole list when `omit_undefined` says so. `None` is a value left out.
pub(super) fn render_terms(
    templar: &Templar,
    raw: &Value,
    vars: &HostVars,
    omit_undefined: bool,
    tainted: &mut bool,
) -> Result<Option<Value>, TemplateError> {
    Ok(Some(match raw {
        Value::String(_) => match templar.render_value_tainted(raw, vars) {
            Ok((value, from_host)) => {
                *tainted |= from_host;
                value
            }
            Err(e) if omit_undefined && e.is_undefined() => return Ok(None),
            Err(e) => return Err(e),
        },
        Value::Array(items) => {
            let mut out = Vec::new();
            for item in items.iter() {
                out.extend(render_terms(templar, item, vars, omit_undefined, tainted)?);
            }
            Value::from(out)
        }
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, value) in map.iter() {
                if let Some(value) = render_terms(templar, value, vars, omit_undefined, tainted)? {
                    out.insert(key.clone(), value);
                }
            }
            Value::from(out)
        }
        other => other.clone(),
    }))
}

pub(super) fn flatten_once(list: Vec<(Value, Option<TagTree>)>) -> Vec<(Value, Option<TagTree>)> {
    list.into_iter()
        .flat_map(|(item, tree)| match item {
            Value::Array(inner) => with_their_tags(Arc::unwrap_or_clone(inner), tree.as_ref()),
            other => vec![(other, tree)],
        })
        .collect()
}
