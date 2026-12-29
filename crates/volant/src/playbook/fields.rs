// SPDX-License-Identifier: GPL-3.0-or-later
//! Keyword values read out of a task or a play: tags, timeouts, conditions, module arguments.

use crate::value::{Map, Value};
use anyhow::{Context, anyhow, bail};
use saphyr::{Scalar, Yaml};
use std::sync::Arc;
use volant_protocol::modules::short_name;

use crate::keywords::BLOCK_SECTIONS;
use crate::tags::Tagged;
use crate::yaml::{field, to_json};

use super::deferred::{Deferred, seconds_or_template};
use super::keywords::{is_command_line, is_free_form};
use super::model::{HandlerTask, Throttle};
use super::origin::{Located, Origin, value_origin};
use super::task::parse_task;

/// A `loop_control.label`. Measured on ansible-core 2.22.1: a value Python holds false (`""`,
/// `0`, `false`) is no label and the item is shown, any other scalar is its text, and a list or
/// a mapping is refused at its place.
pub(super) fn loop_label(node: &Yaml) -> anyhow::Result<Option<String>> {
    let kind = match node {
        Yaml::Sequence(_) => "List",
        Yaml::Mapping(_) => "Dict",
        _ => {
            let value = to_json(node)?;
            return Ok(crate::template::truthy(&value).then(|| match &value {
                Value::String(text) => text.to_string(),
                other => super::python_repr(other),
            }));
        }
    };
    let message = format!(
        "The field 'label' is supposed to be a string type, however the incoming data structure \
         is a <class 'ansible.module_utils._internal._datatag._AnsibleTagged{kind}'>"
    );
    Err(match value_origin(node) {
        Some(origin) => anyhow::Error::new(Located {
            message,
            origin,
            help: None,
        }),
        None => anyhow!(message),
    })
}

/// `tags`, wherever they are written: on a play, on a block, on a role entry or on a task.
///
/// Read the way the reference reads them, measured on ansible-core 2.19.12: a string is split
/// on commas and each piece trimmed, so `tags: a, b` is two tags; a list is taken entry by
/// entry, and a nested list is flattened. Anything else is refused in the reference's own
/// words. The result is sorted and deduplicated, because every use of it is a set: the two
/// listings sort what they print, and the selection asks whether a name is in the list.
pub(super) fn tags(yaml: &Yaml, context: &str) -> anyhow::Result<Vec<String>> {
    let mut out = Vec::new();
    let node = field(yaml, "tags");
    collect_tags(node, context, &mut out)?;
    if let Some(node) = node {
        warn_reserved_tags(node, &out);
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

/// The warning ansible-core 2.22.1 prints at load for `tags` that name `tagged`, `all` or
/// `untagged`, at the value. The reference lists the names in set order; this lists them in the
/// order they are written.
fn warn_reserved_tags(node: &Yaml, tags: &[String]) {
    let mut found: Vec<&str> = Vec::new();
    for tag in tags {
        if ["tagged", "all", "untagged"].contains(&tag.as_str()) && !found.contains(&tag.as_str()) {
            found.push(tag);
        }
    }
    if found.is_empty() {
        return;
    }
    let names: Vec<String> = found
        .iter()
        .map(|t| crate::playbook::python_str_repr(t))
        .collect();
    let place = value_origin(node)
        .map(|o| format!("{}\n\n", crate::render::source_context(&o)))
        .unwrap_or_default();
    crate::render::warn_once(&format!(
        "[WARNING]: Found reserved tagnames in tags: [{}], we do not recommend doing this as it might give unexpected results\n{place}",
        names.join(", ")
    ));
}

fn collect_tags(node: Option<&Yaml>, context: &str, out: &mut Vec<String>) -> anyhow::Result<()> {
    match node {
        None | Some(Yaml::Value(Scalar::Null)) => Ok(()),
        Some(Yaml::Value(Scalar::String(s))) => {
            out.extend(
                s.split(',')
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_string),
            );
            Ok(())
        }
        // A bare number or boolean is a tag too: the reference templates the value and keeps
        // whatever comes back, so `tags: 1` names the tag `1` rather than refusing the load.
        Some(Yaml::Value(Scalar::Integer(i))) => {
            out.push(i.to_string());
            Ok(())
        }
        Some(Yaml::Value(Scalar::Boolean(b))) => {
            out.push(if *b { "True" } else { "False" }.to_string());
            Ok(())
        }
        Some(Yaml::Sequence(items)) => {
            for item in items {
                collect_tags(Some(item), context, out)?;
            }
            Ok(())
        }
        Some(_) => bail!("{context}tags must be specified as a list"),
    }
}

/// `timeout`, on a play, on a task or on a block.
pub(super) fn timeout(
    yaml: &Yaml,
    context: &str,
    deferred: &mut Deferred,
) -> anyhow::Result<Option<u64>> {
    seconds_or_template(yaml, "timeout", context, &mut deferred.timeout)
}

/// `throttle`, wherever it is written, kept as written: the reference renders and converts it
/// when the task runs, so a word, a template or a float is no error of the file.
pub(super) fn throttle(yaml: &Yaml) -> anyhow::Result<Option<Throttle>> {
    match field(yaml, "throttle") {
        None | Some(Yaml::Value(Scalar::Null)) => Ok(None),
        Some(node) => Ok(Some(Throttle {
            value: to_json(node)?,
            origin: value_origin(node),
        })),
    }
}

/// What a `debugger` keyword says, which is when a result opens the debugger prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Debugger {
    Always,
    Never,
    OnFailed,
    OnUnreachable,
    OnSkipped,
    /// A name the reference does not know, kept with where it was written: like the reference,
    /// the task it ends up on fails when it runs, and the playbook still loads.
    Invalid(String, Option<Origin>),
}

/// `debugger`, wherever it is written. A name the reference does not know is kept for the run
/// to fail on: measured, the reference loads the playbook and fails the task after its banner.
pub(super) fn debugger(yaml: &Yaml, context: &str) -> anyhow::Result<Option<Debugger>> {
    match field(yaml, "debugger") {
        None | Some(Yaml::Value(Scalar::Null)) => Ok(None),
        Some(node @ Yaml::Value(Scalar::String(s))) => Ok(Some(match &**s {
            "always" => Debugger::Always,
            "never" => Debugger::Never,
            "on_failed" => Debugger::OnFailed,
            "on_unreachable" => Debugger::OnUnreachable,
            "on_skipped" => Debugger::OnSkipped,
            other => Debugger::Invalid(other.to_string(), value_origin(node)),
        })),
        Some(other) => bail!("{context}'debugger' must be a name, found {other:?}"),
    }
}

/// A keyword whose value has to be a mapping, kept raw: `vars`, on a task or on a block.
pub(super) fn mapping(yaml: &Yaml, key: &str, context: &str) -> anyhow::Result<Tagged> {
    if key == "vars" {
        super::origin::warn_reserved_keys(field(yaml, key));
    }
    match field(yaml, key) {
        None | Some(Yaml::Value(Scalar::Null)) => Ok(Tagged::default()),
        Some(v) => {
            match crate::yaml::to_tagged_json(v).with_context(|| format!("{context}'{key}'"))? {
                Value::Object(map) => Ok(super::origin::tagged_vars(v, Arc::unwrap_or_clone(map))),
                _ => bail!("{context}'{key}' must be a mapping"),
            }
        }
    }
}

/// `notify` and `listen`: one name or a list of them, kept in the order they were written - the
/// order a `notify` is written in decides nothing (handlers run in definition order, measured),
/// but keeping it is what lets a refusal name the first one the playbook wrote.
pub(super) fn names(yaml: &Yaml, key: &str, context: &str) -> anyhow::Result<Vec<String>> {
    one_or_many(yaml, key, |node| {
        node.as_str()
            .map(str::to_string)
            .ok_or_else(|| anyhow!("{context}'{key}' must be a name or a list of names"))
    })
}

/// One value or a list of them, kept in the order they were written. An absent or null field is
/// an empty list, which is what the reference does with `notify:` written with nothing under it.
fn one_or_many<T>(
    yaml: &Yaml,
    key: &str,
    one: impl Fn(&Yaml) -> anyhow::Result<T>,
) -> anyhow::Result<Vec<T>> {
    match field(yaml, key) {
        None | Some(Yaml::Value(Scalar::Null)) => Ok(Vec::new()),
        Some(Yaml::Sequence(items)) => items.iter().map(one).collect(),
        Some(node) => Ok(vec![one(node)?]),
    }
}

/// A play's `handlers:` list, in the order it was written, which is the order they run in.
///
/// A block written in a handlers list is refused rather than flattened: the reference runs one,
/// and this release has nowhere to put a block's `rescue` in a flush. Refusing it by name beats
/// reading the block and running its tasks under rules nobody wrote.
pub(super) fn parse_handlers(node: Option<&Yaml>) -> anyhow::Result<Vec<HandlerTask>> {
    let Some(node) = node else {
        return Ok(Vec::new());
    };
    let items = match node {
        Yaml::Sequence(items) => items,
        Yaml::Value(Scalar::Null) => return Ok(Vec::new()),
        _ => bail!("'handlers' must be a list"),
    };
    let mut handlers = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let context = format!("handler {}: ", i + 1);
        let map = item
            .as_mapping()
            .ok_or_else(|| anyhow!("{context}a handler must be a mapping"))?;
        if map
            .keys()
            .any(|k| k.as_str().is_some_and(|k| BLOCK_SECTIONS.contains(&k)))
        {
            bail!("{context}a block in a handlers list is not supported yet");
        }
        let listen = names(item, "listen", &context)?;
        handlers.push(HandlerTask {
            task: parse_task(item, true).context(context)?,
            listen,
        });
    }
    Ok(handlers)
}

/// `when`, `changed_when`, `failed_when`: one expression or a list of them. A YAML boolean is
/// spelled back as Python would (`True`/`False`) so the expression evaluator reads it.
pub(super) fn conditions(yaml: &Yaml, key: &str, context: &str) -> anyhow::Result<Vec<String>> {
    one_or_many(yaml, key, |node| condition(node, key, context))
}

/// What a `when`, `until`, `changed_when` or `failed_when` that is no expression holds: measured on
/// ansible-core 2.19.12, `when: 1` fails the task when it runs and `changed_when: 1` when it is
/// judged, with `changed_when_result` set to [`MUST_BE_STRINGS`], rather than the load.
/// The value as written follows it, as JSON with where it was written, for `ansible_failed_task`
/// and the error block: see [`broken_condition`].
pub(crate) const NOT_A_CONDITION: &str = "\u{1}volant: not a condition ";
pub(crate) const MUST_BE_STRINGS: &str = "Conditional expressions must be strings.";
/// The help the reference prints under [`MUST_BE_STRINGS`].
pub(crate) const MUST_BE_STRINGS_HELP: &str = "Broken conditionals can be temporarily allowed \
     with the `ALLOW_BROKEN_CONDITIONALS` configuration option.";

pub(super) fn condition(node: &Yaml, key: &str, context: &str) -> anyhow::Result<String> {
    if let Some(data) = unsafe_expression(node) {
        return Ok(data);
    }
    match node {
        Yaml::Value(Scalar::String(s)) => Ok(s.to_string()),
        Yaml::Value(Scalar::Boolean(b)) => Ok(if *b { "True" } else { "False" }.to_string()),
        other
            if matches!(
                key,
                "when" | "until" | "changed_when" | "failed_when" | "break_when"
            ) =>
        {
            let at = value_origin(other).map(|o| crate::value::json!([&*o.path, o.line, o.col]));
            let held = crate::value::json!({"value": to_json(other)?, "at": at});
            Ok(format!("{NOT_A_CONDITION}{held}"))
        }
        other => bail!(
            "{context}'{key}' must be an expression or a list of expressions, found {other:?}"
        ),
    }
}

/// A condition that is no expression: the value as written, and where it was written.
pub(crate) fn broken_condition(condition: &str) -> Option<(Value, Option<Origin>)> {
    let held: Value = serde_json::from_str(condition.strip_prefix(NOT_A_CONDITION)?).ok()?;
    let at = held["at"].as_array().and_then(|at| {
        let number = |i: usize| at.get(i)?.as_u64().and_then(|n| usize::try_from(n).ok());
        Some(Origin {
            path: at.first()?.as_str()?.into(),
            line: number(1)?,
            col: number(2)?,
        })
    });
    Some((held["value"].clone(), at))
}

/// An expression written under `!unsafe`, kept as data whatever it holds: evaluating it is
/// refused, as the reference refuses an untrusted expression. A plain `!unsafe` string with no
/// template syntax would otherwise load as the bare text and be compiled.
fn unsafe_expression(node: &Yaml) -> Option<String> {
    match node {
        Yaml::Tagged(tag, inner) if tag.handle == "!" && tag.suffix == "unsafe" => {
            inner.as_str().map(crate::yaml::unsafe_string)
        }
        _ => None,
    }
}

/// The argument a module compiles as an expression: `debug`'s `var`, `assert`'s `that`.
fn mark_unsafe_expression(
    module: &str,
    entries: &saphyr::Mapping<'_>,
    args: &mut Map<String, Value>,
) {
    let key = match short_name(module) {
        "debug" => "var",
        "assert" => "that",
        _ => return,
    };
    let Some(node) = entries
        .iter()
        .find(|(k, _)| k.as_str() == Some(key))
        .map(|(_, v)| v)
    else {
        return;
    };
    if let Some(data) = unsafe_expression(node) {
        args.insert(key.into(), Value::from(data));
    } else if let (Yaml::Sequence(items), Some(Value::Array(out))) = (node, args.get_mut(key)) {
        for (item, slot) in items.iter().zip(Arc::make_mut(out)) {
            if let Some(data) = unsafe_expression(item) {
                *slot = Value::from(data);
            }
        }
    }
}

/// A task's arguments as its action statement says them. Only that statement is checked for the
/// prefix the engine keeps for itself, as `_normalize_parameters` checks it: the `args` keyword
/// and a free-form action go unchecked. The reference raises a plain `AnsibleError`, not a parser
/// error: exit 1 from a playbook, a failed host from a dynamic include.
pub(super) fn task_args(module: &str, value: &Yaml) -> anyhow::Result<Map<String, Value>> {
    let args = module_args(module, value)?;
    if !is_command_line(module)
        && let Some(arg) = args.keys().find(|arg| arg.starts_with("_ansible_"))
    {
        return Err(crate::stats::Refusal::plain(
            1,
            format!(
                "Invalid parameter specified beginning with keyword '_ansible_' for action \
                 '{module}': '{arg}'. The prefix '_ansible_' is reserved for internal use only."
            ),
        ));
    }
    Ok(args)
}

pub(super) fn module_args(module: &str, value: &Yaml) -> anyhow::Result<Map<String, Value>> {
    let mut args = Map::new();
    match value {
        // A `set_fact` key YAML reads as a number, a boolean or null keeps that type into the
        // name check, as the reference's does: `{1: x}` fails with `Invalid variable name '1' of
        // type 'int'.`, `{true: x}` with `'True' of type 'bool'`. Written as the template of
        // that value, the key renders back to it where the keys are rendered.
        Yaml::Mapping(entries) if short_name(module) == "set_fact" => {
            for (key, value) in entries {
                let key = match key {
                    Yaml::Value(Scalar::Integer(i)) => format!("{{{{ {i} }}}}"),
                    Yaml::Value(Scalar::FloatingPoint(f)) => {
                        format!("{{{{ {:?} }}}}", f.into_inner())
                    }
                    Yaml::Value(Scalar::Boolean(true)) => "{{ True }}".to_string(),
                    Yaml::Value(Scalar::Boolean(false)) => "{{ False }}".to_string(),
                    Yaml::Value(Scalar::Null) => "{{ None }}".to_string(),
                    other => other
                        .as_str()
                        .ok_or_else(|| anyhow::anyhow!("mapping keys must be strings"))?
                        .to_string(),
                };
                args.insert(key, to_json(value)?);
            }
        }
        Yaml::Mapping(entries) => {
            if let Value::Object(map) = to_json(value)? {
                args = Arc::unwrap_or_clone(map);
            }
            mark_unsafe_expression(module, entries, &mut args);
        }
        // The line of `command`, `shell`, `raw` and `script` is the reference's `parse_kv` with
        // `check_raw`: the command options come out, the rest is the command or the script and
        // its arguments, and a `key=value` word that is not an option stays in it.
        Yaml::Value(Scalar::String(s)) if is_command_line(module) => {
            let (options, raw) = crate::splitter::parse_kv_raw(s)?;
            for (k, v) in options {
                args.insert(k, Value::from(v));
            }
            if let Some(raw) = raw {
                args.insert("_raw_params".into(), Value::from(raw));
            }
        }
        // Every free-form module keeps its line whole but those that include a file, whose line is
        // `key=value` pairs like a module's, the words without `=` being the file (`parse_kv`).
        Yaml::Value(Scalar::String(s))
            if is_free_form(module)
                && !matches!(
                    short_name(module),
                    "include_vars" | "include_tasks" | "import_tasks"
                ) =>
        {
            args.insert("_raw_params".into(), Value::from(s.to_string()));
        }
        // A collection's module, or a name a `library/` may hold, read as the reference's
        // `parse_kv` reads it: a word without `=` is kept in `_raw_params`, and a string that
        // does not split is kept whole, for the pre-flight to refuse once the name resolved.
        // Refused here instead, a role's file for another platform - read only to build the
        // union - would refuse a run no host of which reaches it.
        Yaml::Value(Scalar::String(s)) if crate::python::is_resolved_name(module) => {
            let (options, raw) =
                crate::splitter::parse_kv(s).unwrap_or((Vec::new(), Some(s.to_string())));
            for (k, v) in options {
                args.insert(k, Value::from(v));
            }
            if let Some(raw) = raw {
                args.insert("_raw_params".into(), Value::from(raw));
            }
        }
        // A builtin's: a word that is not `key=value` is kept the same way and fails the task
        // when it runs, unless the action takes raw parameters. Only a string `parse_kv` cannot
        // split stops the load, as it stops the reference's (`failed at splitting arguments`).
        Yaml::Value(Scalar::String(s)) => {
            let (options, raw) = crate::splitter::parse_kv(s)?;
            for (k, v) in options {
                args.insert(k, Value::from(v));
            }
            if let Some(raw) = raw {
                args.insert("_raw_params".into(), Value::from(raw));
            }
        }
        Yaml::Value(Scalar::Null) => {}
        // The class names are the reference's own words for what a task's argument was.
        Yaml::Value(Scalar::Boolean(_)) => {
            bail!("unexpected parameter type in action: <class 'bool'>")
        }
        Yaml::Value(Scalar::Integer(_)) => bail!(
            "unexpected parameter type in action: <class 'ansible.module_utils._internal._datatag._AnsibleTaggedInt'>"
        ),
        Yaml::Value(Scalar::FloatingPoint(_)) => bail!(
            "unexpected parameter type in action: <class 'ansible.module_utils._internal._datatag._AnsibleTaggedFloat'>"
        ),
        Yaml::Sequence(_) => bail!(
            "unexpected parameter type in action: <class 'ansible.module_utils._internal._datatag._AnsibleTaggedList'>"
        ),
        // A free-form line under `!unsafe` splits the same way, and nothing in it is a template.
        Yaml::Tagged(tag, inner) if tag.handle == "!" && tag.suffix == "unsafe" => {
            args = module_args(module, inner)?;
            for value in args.values_mut() {
                *value = crate::yaml::unsafe_data(std::mem::take(value));
            }
        }
        other => bail!("module arguments must be a mapping or a string, found {other:?}"),
    }
    Ok(args)
}

/// ansible-core's `validate_variable_name`: why this value cannot name a variable, or `None`.
pub(crate) fn invalid_variable_name(name: &Value) -> Option<String> {
    let valid = |s: &str| {
        s.chars()
            .next()
            .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
            && s.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
            && !["true", "false", "none", "True", "False", "None", "not"].contains(&s)
    };
    let (shown, kind) = match name {
        Value::String(s) if valid(s) => return None,
        Value::String(s) => (format!(" '{s}'"), ""),
        Value::Number(n) if n.is_f64() => (format!(" '{n}'"), "float"),
        Value::Number(n) => (format!(" '{n}'"), "int"),
        Value::Bool(b) => (format!(" '{}'", if *b { "True" } else { "False" }), "bool"),
        Value::Null => (" 'None'".to_string(), "NoneType"),
        Value::Array(_) => (String::new(), "list"),
        Value::Object(_) => (String::new(), "dict"),
    };
    let of = if kind.is_empty() {
        String::new()
    } else {
        format!(" of type '{kind}'")
    };
    Some(format!("Invalid variable name{shown}{of}."))
}
