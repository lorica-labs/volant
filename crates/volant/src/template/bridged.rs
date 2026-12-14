// SPDX-License-Identifier: GPL-3.0-or-later
//! The filters, tests and lookups the engine has no native implementation of, run by
//! ansible-core in the controller's Python helper ([`Bridge`]).
//!
//! What crosses is data the engine has already rendered: the helper never templates it again.

use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, OnceLock};

use crate::value::Map;
use minijinja::value::{Kwargs, Rest, ValueKind, ValueOrKwargs};
use minijinja::{Environment, Error, ErrorKind, State, Value};

use crate::bridge::{Bridge, BridgeError, PluginKind};

/// Names never sent to the helper, with why. `inventory_hostnames` and `varnames` read the run's inventory and variables, which the helper
/// does not have.
const NOT_SENT: &[(PluginKind, &str, &str)] = &[
    (PluginKind::Lookup, "inventory_hostnames", RUN_DATA),
    (PluginKind::Lookup, "varnames", RUN_DATA),
];
const RUN_DATA: &str =
    "reads the run's inventory and variables, which the Python helper does not have";

/// Why `name` is never sent to the helper, when it is not.
pub fn not_sent_reason(kind: PluginKind, name: &str) -> Option<&'static str> {
    NOT_SENT
        .iter()
        .find(|(k, n, _)| *k == kind && *n == short(name))
        .map(|(_, _, why)| *why)
}

/// Whether a template's `kind` named `name` runs in the Python helper: the engine has no native
/// implementation of it, and it is not one of the names the helper is never sent.
pub fn bridged_name(kind: PluginKind, name: &str) -> bool {
    static NATIVE: LazyLock<Environment<'static>> =
        LazyLock::new(|| super::environment(PathBuf::from("."), None));
    sendable_name(kind, name)
        && match kind {
            PluginKind::Lookup => !super::lookups::supported(short(name)),
            PluginKind::Filter | PluginKind::Test => !knows(&NATIVE, kind, name),
        }
}

/// Whether `name` may be sent to the helper at all.
pub(super) fn sendable_name(kind: PluginKind, name: &str) -> bool {
    not_sent_reason(kind, name).is_none()
}

/// `name` without the `ansible.builtin.` or `ansible.legacy.` the reference accepts on its own.
pub(super) fn short(name: &str) -> &str {
    name.strip_prefix("ansible.builtin.")
        .or_else(|| name.strip_prefix("ansible.legacy."))
        .unwrap_or(name)
}

/// Whether `text` reads as a plugin name, `word` or `word.word...`. Only such a string is ever
/// put into a probe expression ([`knows`]).
pub(super) fn is_name(text: &str) -> bool {
    text.split('.').all(|part| {
        part.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// A filter or test name as minijinja looks it up: `a | b . c` calls `b.c`.
pub(super) fn normalized(name: &str) -> String {
    name.chars().filter(|c| !c.is_ascii_whitespace()).collect()
}

/// Whether `env` has a filter or test of that name. minijinja has no public getter, so this
/// asks what it answers when a template calls it on an undefined value.
pub(super) fn knows(env: &Environment<'_>, kind: PluginKind, name: &str) -> bool {
    let probe = match kind {
        PluginKind::Test => format!("x is {name}"),
        PluginKind::Filter | PluginKind::Lookup => format!("x | {name}"),
    };
    let failure = match env.compile_expression(&probe) {
        Ok(expr) => expr.eval(()).err(),
        Err(err) => Some(err),
    };
    !failure.is_some_and(|e| matches!(e.kind(), ErrorKind::UnknownFilter | ErrorKind::UnknownTest))
}

/// Whether `env` answers `name` itself: it knows it, and no plugin directory of the playbook's
/// own defines it over the engine's.
pub(super) fn native(env: &Environment<'_>, bridge: &Bridge, kind: PluginKind, name: &str) -> bool {
    knows(env, kind, name) && !bridge.overrides(kind, name)
}

/// Registers `name` in `env` as a call to the helper.
///
/// An undefined argument is not sent, as `_invoke_plugin` sends none to a plugin: once the name
/// is not known to be missing, a filter's result is undefined, a test fails as an undefined read.
pub(super) fn register(
    env: &mut Environment<'static>,
    bridge: &Arc<Bridge>,
    kind: PluginKind,
    name: &str,
) {
    let bridge = Arc::clone(bridge);
    let owned = name.to_string();
    let resolved = Arc::new(OnceLock::new());
    let call = move |state: &State, args: Rest<ValueOrKwargs>| -> Result<Value, Error> {
        let args = args.into_values();
        if super::any_undefined(&args) {
            // The name is resolved first, as ansible-core resolves it: a filter it does not
            // know fails even on an undefined value.
            // Only an answer that it does not exist fails here: with no helper to ask, the value
            // stays undefined, so `nope | x | default(...)` still answers.
            if let Err(err @ BridgeError::NotFound(_)) =
                resolved.get_or_init(|| bridge.resolve(kind, &owned))
            {
                return Err(failed(kind, &owned, err.clone()));
            }
            return match kind {
                PluginKind::Filter => Ok(Value::UNDEFINED),
                PluginKind::Test | PluginKind::Lookup => {
                    Err(Error::from(ErrorKind::UndefinedError))
                }
            };
        }
        let (positional, keywords) = match args.split_last() {
            Some((last, rest)) if last.is_kwargs() => (rest, keyword_values(last)?),
            _ => (&args[..], Vec::new()),
        };
        let (args, kwargs) = sendable(kind, &owned, positional, keywords)?;
        match bridge.call(kind, &owned, &args, &kwargs, None) {
            Ok(value) => Ok(super::bigint::to_template(&value)),
            Err(err) => super::context::capture(
                state,
                super::context::PLUGIN_FAILED,
                failed(kind, &owned, err),
            ),
        }
    };
    match kind {
        PluginKind::Filter => env.add_filter(name.to_string(), call),
        PluginKind::Test => env.add_test(name.to_string(), call),
        PluginKind::Lookup => unreachable!("a lookup is a call to `lookup`, never registered"),
    }
}

/// What every lookup is sent, whatever it reads.
const BASE_VARS: [&str; 6] = [
    "ansible_search_path",
    "role_path",
    "playbook_dir",
    "inventory_hostname",
    "group_names",
    "omit",
];

/// `lookup(name, terms..., kwargs)` in the helper, with the variables ansible-core's own lookups
/// read off their templar. `wantlist` and `errors` travel with the call and the plugin shapes
/// its own answer. What a lookup returns is data, as `lookup('file')`'s is.
pub(super) fn lookup(
    state: &State,
    bridge: &Bridge,
    name: &str,
    terms: &[Value],
    kwargs: &Kwargs,
) -> Result<Value, Error> {
    let kind = PluginKind::Lookup;
    let mut keywords = Vec::new();
    for key in kwargs.args() {
        keywords.push((key.to_string(), kwargs.get::<Value>(key)?));
    }
    let (args, kwargs) = sendable(kind, name, terms, keywords)?;
    let needs = bridge
        .lookup_needs(name)
        .map_err(|err| failed(kind, name, err))?;
    let mut vars = Map::new();
    let read = |vars: &mut Map<String, crate::value::Value>, key: &str| -> Result<(), Error> {
        if let Some(value) = state.lookup(key).filter(|v| !v.is_undefined()) {
            vars.insert(key.to_string(), to_json(kind, name, &value)?);
        }
        Ok(())
    };
    for key in BASE_VARS
        .iter()
        .copied()
        .chain(needs.names.iter().map(String::as_str))
    {
        read(&mut vars, key)?;
    }
    if needs.all {
        // A plugin that lists the variables gets every one the host has. One that cannot be
        // sent (an object only Jinja holds) is left out; one that does not render, the variable
        // that calls this plugin among them, goes as its template, which the plugin renders when
        // it reads it and fails on as the reference does.
        let root = state.lookup(super::CONTEXT_KEY).unwrap_or_default();
        let names: Vec<String> = root
            .try_iter()
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|n| n.as_str().map(str::to_string))
            .filter(|n| !n.starts_with("__volant_") && n != "volant_version" && n != "hostvars")
            .collect();
        for key in &names {
            let sent = super::context::forgiving(&root, || read(&mut vars, key));
            if sent.is_ok() && vars.contains_key(key) {
                continue;
            }
            if let Some(raw) = unrendered(state, key) {
                vars.insert(key.clone(), crate::value::json!({ UNRENDERED: raw }));
            }
        }
    }
    if (needs.all || needs.names.iter().any(|n| n == "hostvars"))
        && let Some(hosts) = hostvars(state)
    {
        vars.insert("hostvars".into(), crate::value::json!({ HOSTVARS: hosts }));
    }
    super::lookups::taint(state);
    bridge
        .call(kind, name, &args, &kwargs, Some(&vars))
        .map(|value| revived(&value))
        .map_err(|err| failed(kind, name, err))
}

/// What `hostvars` is sent as: `{HOSTVARS: {host: {"vars", "trusted"}}}`.
const HOSTVARS: &str = "__volant_hostvars__";

/// Every host's variables as an action plugin's `hostvar` ask answers them: the helper renders a
/// variable when the plugin reads it, in that host's context, and a host holding a managed
/// host's value is data. Measured on ansible-core 2.19.12 with `merge_variables` and `groups=`.
fn hostvars(state: &State) -> Option<Map<String, crate::value::Value>> {
    let root = state.lookup(super::CONTEXT_KEY)?;
    let context = root.downcast_object_ref::<super::context::Context>()?;
    let hosts = context.hostvars.as_ref()?;
    let groups = context
        .shared
        .as_ref()
        .and_then(|shared| shared.get("groups"))
        .and_then(crate::value::Value::as_object);
    Some(
        hosts
            .iter()
            .map(|(host, entry)| {
                let mut vars =
                    crate::value::Value::Object(crate::vars::settled(entry).into_owned());
                // `group_names` is a magic variable the entry does not carry: the groups that
                // hold the host, `all` aside, sorted, as `hostvars[host]` answers it.
                if let (crate::value::Value::Object(map), Some(groups)) = (&mut vars, groups)
                    && !map.contains_key("group_names")
                {
                    let mut names: Vec<&String> = groups
                        .iter()
                        .filter(|(name, members)| {
                            *name != "all"
                                && members
                                    .as_array()
                                    .is_some_and(|m| m.iter().any(|h| h.as_str() == Some(host)))
                        })
                        .map(|(name, _)| name)
                        .collect();
                    names.sort();
                    map.insert("group_names".into(), crate::value::json!(names));
                }
                (
                    host.clone(),
                    crate::value::json!({
                        "vars": vars,
                        "trusted": entry.all_templates_trusted(),
                    }),
                )
            })
            .collect(),
    )
}

/// What a variable the helper renders itself is sent as: `{UNRENDERED: template}`.
pub(crate) const UNRENDERED: &str = "__volant_template__";

/// The template a variable of the playbook holds, as written, when it is one: what a read that
/// does not render leaves. A managed host's text is never one.
fn unrendered(state: &State, key: &str) -> Option<String> {
    let root = state.lookup(super::CONTEXT_KEY)?;
    let context = root.downcast_object_ref::<super::context::Context>()?;
    let tree = context.tags.as_ref()?.get(key)?;
    let raw = context.vars.get(key)?;
    super::holds_trusted_template(raw, Some(tree)).then(|| raw.as_str().map(str::to_string))?
}

/// The keyword arguments of a call, by name.
fn keyword_values(kwargs: &Value) -> Result<Vec<(String, Value)>, Error> {
    let mut out = Vec::new();
    for key in kwargs.try_iter()? {
        let value = kwargs.get_item(&key)?;
        out.push((key.to_string(), value));
    }
    Ok(out)
}

/// The arguments as JSON. An undefined value inside a filter's or a test's is an undefined read
/// here, where the reference raises once the plugin reads it; a lookup's goes as a mark, which
/// the helper hands the plugin as ansible-core's marker. A macro, `loop`, `caller` or function is
/// refused by name, as nothing in JSON carries it.
fn sendable(
    kind: PluginKind,
    name: &str,
    positional: &[Value],
    keywords: Vec<(String, Value)>,
) -> Result<(Vec<crate::value::Value>, Map<String, crate::value::Value>), Error> {
    let all = || positional.iter().chain(keywords.iter().map(|(_, v)| v));
    if !matches!(kind, PluginKind::Lookup) && all().any(super::holds_undefined) {
        return Err(Error::from(ErrorKind::UndefinedError));
    }
    if all().any(jinja_object) {
        return Err(raise(format!(
            "{} '{name}' was given a Jinja object, which cannot be sent to the Python helper",
            kind.as_str()
        )));
    }
    if all().any(super::pymethods::bytes::holds) {
        return Err(raise(format!(
            "{} '{name}' was given bytes, which cannot be sent to the Python helper",
            kind.as_str()
        )));
    }
    let args = positional
        .iter()
        .map(|v| to_json(kind, name, v))
        .collect::<Result<_, _>>()?;
    let mut kwargs = Map::new();
    for (key, value) in keywords {
        kwargs.insert(key, to_json(kind, name, &value)?);
    }
    Ok((args, kwargs))
}

/// What an undefined value travels to the helper and back as: `{UNDEFINED_MARK: hint}`.
const UNDEFINED_MARK: &str = "__volant_undefined__";
/// What a `PluginInfo` a lookup answers comes back as: `{PLUGIN_INFO_MARK: {fields}}`.
const PLUGIN_INFO_MARK: &str = "__volant_plugin_info__";

fn to_json(kind: PluginKind, name: &str, value: &Value) -> Result<crate::value::Value, Error> {
    if value.is_undefined() {
        return Ok(crate::value::json!({ UNDEFINED_MARK: super::UNDEFINED }));
    }
    if super::holds_undefined(value) {
        if value.kind() == ValueKind::Map {
            let mut out = Map::new();
            for key in value.try_iter()? {
                out.insert(
                    key.to_string(),
                    to_json(kind, name, &value.get_item(&key)?)?,
                );
            }
            return Ok(crate::value::Value::Object(out));
        }
        return value
            .try_iter()?
            .map(|item| to_json(kind, name, &item))
            .collect::<Result<_, _>>()
            .map(crate::value::Value::Array);
    }
    super::bigint::to_json(value).map_err(|err| {
        raise(format!(
            "{} '{name}' was given a value that cannot be sent to the Python helper: {err}",
            kind.as_str()
        ))
    })
}

/// A lookup's answer as the template holds it: a mark the helper sent back is undefined again,
/// where it stands, so it fails only where it is used, and a plugin object is one again.
fn revived(value: &crate::value::Value) -> Value {
    fn mark(value: &crate::value::Value) -> Option<(&str, &crate::value::Value)> {
        match value {
            crate::value::Value::Object(map) if map.len() == 1 => map
                .iter()
                .find(|(k, _)| *k == UNDEFINED_MARK || *k == PLUGIN_INFO_MARK)
                .map(|(k, v)| (k.as_str(), v)),
            _ => None,
        }
    }
    fn holds_mark(value: &crate::value::Value) -> bool {
        match value {
            crate::value::Value::Array(items) => items.iter().any(holds_mark),
            crate::value::Value::Object(map) => {
                mark(value).is_some() || map.values().any(holds_mark)
            }
            _ => false,
        }
    }
    match value {
        _ if let Some((UNDEFINED_MARK, _)) = mark(value) => Value::UNDEFINED,
        _ if let Some((_, fields)) = mark(value) => Value::from_object(
            super::protomatter::PluginInfo(super::bigint::to_template(fields)),
        ),
        crate::value::Value::Array(items) if holds_mark(value) => {
            Value::from(items.iter().map(revived).collect::<Vec<_>>())
        }
        crate::value::Value::Object(map) if holds_mark(value) => Value::from_object(
            map.iter()
                .map(|(k, v)| (Value::from(k.as_str()), revived(v)))
                .collect::<indexmap::IndexMap<_, _>>(),
        ),
        other => super::bigint::to_template(other),
    }
}

/// Whether `value` is, or holds, something only Jinja has: a macro or `caller`, `loop`, a
/// function.
fn jinja_object(value: &Value) -> bool {
    if matches!(value.kind(), ValueKind::Plain | ValueKind::Invalid) {
        return !super::bigint::is_big(value) && !super::omit::is(value);
    }
    // Both are maps to minijinja, and would be sent as their attributes.
    if let Some(object) = value.as_object() {
        let type_name = object.type_name();
        if type_name.ends_with("::Macro") || type_name.ends_with("::Loop") {
            return true;
        }
    }
    match value.kind() {
        ValueKind::Seq | ValueKind::Iterable => value
            .try_iter()
            .is_ok_and(|mut items| items.any(|item| jinja_object(&item))),
        ValueKind::Map => value.try_iter().is_ok_and(|mut keys| {
            keys.any(|key| value.get_item(&key).is_ok_and(|item| jinja_object(&item)))
        }),
        _ => false,
    }
}

/// A bridged call's failure as the template error says it. A plugin's own failure is
/// ansible-core's sentence; a filter or test ansible-core does not know either fails as an
/// unknown name does here.
fn failed(kind: PluginKind, name: &str, err: BridgeError) -> Error {
    let what = kind.as_str();
    match (err, kind) {
        // Measured on ansible-core 2.19.12: `'x' | nope` fails with this sentence.
        (BridgeError::NotFound(_), PluginKind::Filter) => {
            raise(format!("{}'{name}'.", super::NO_FILTER))
        }
        // Measured on ansible-core 2.19.12: `1 is nope` fails with this sentence.
        (BridgeError::NotFound(_), PluginKind::Test) => {
            raise(format!("Syntax error in template: No test named '{name}'."))
        }
        (BridgeError::Plugin(text) | BridgeError::NotFound(text), _) => raise(text),
        (BridgeError::Start(why), _) => raise(format!(
            "{what} '{name}' needs the Python helper, which could not start: {why}"
        )),
        (BridgeError::Helper(why), _) => raise(format!(
            "{what} '{name}' needs the Python helper, which failed: {why}"
        )),
    }
}

/// A message that is the whole of what the template error says, see [`said`].
#[derive(Debug)]
struct Said(String);

impl fmt::Display for Said {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Said {}

pub(super) fn raise(text: String) -> Error {
    Error::new(ErrorKind::InvalidOperation, text.clone()).with_source(Said(text))
}

/// The message a bridged call raised, without minijinja's kind and location around it.
pub(super) fn said(err: &Error) -> Option<&str> {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(err) = source {
        if let Some(Said(text)) = err.downcast_ref::<Said>() {
            return Some(text);
        }
        source = err.source();
    }
    None
}

/// Whether a template error is a plugin's own failure, `The <kind> plugin '<name>' failed: …`
/// or `The lookup plugin '<name>' was not found.`, or the `vars` lookup's `No variable named
/// '<name>' was found.`, which the reference chains behind the value it was resolving.
pub(crate) fn is_plugin_failure(message: &str) -> bool {
    [
        "No variable named '",
        "The filter plugin '",
        "The test plugin '",
        "The lookup plugin '",
    ]
    .iter()
    .any(|head| message.starts_with(head))
}
