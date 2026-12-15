// SPDX-License-Identifier: GPL-3.0-or-later
//! Parsing one play and its roles, vars prompts and play-level lists.

use std::path::Path;
use std::sync::Arc;

use crate::value::{Map, Value};
use anyhow::{Context, anyhow, bail};
use saphyr::{Scalar, Yaml};

use crate::keywords::{block_keyword, play_keyword};
use crate::roles::{RoleEntry, RoleFrom};
use crate::yaml::{field, to_json};

use super::deferred::{Deferred, boolean_or_template};
use super::fields::{
    conditions, debugger, mapping, names, parse_handlers, tags, throttle, timeout,
};
use super::keywords::{connect_keywords, delegation, escalation, flag, shown};
use super::load::task_list;
use super::model::{Play, PlayTask};
use super::origin::{Origin, keyword_refusal, located, located_at_key, task_origin, value_origin};
#[expect(clippy::too_many_lines)]
pub(super) fn parse_play(yaml: &Yaml, dir: &Path) -> anyhow::Result<Play> {
    let map = yaml
        .as_mapping()
        .ok_or_else(|| anyhow!("a play must be a mapping"))?;
    // `user` is the deprecated spelling of `remote_user`, which the reference renames as it
    // loads the play, and refuses beside the other, measured on ansible-core 2.19.12.
    let has = |name: &str| map.iter().any(|(k, _)| k.as_str() == Some(name));
    if has("user") {
        if has("remote_user") {
            bail!(
                "both 'user' and 'remote_user' are set for this play. The use of 'user' is \
                 deprecated, and should be removed"
            );
        }
        let renamed = map
            .iter()
            .map(|(k, v)| match k.as_str() {
                Some("user") => (Yaml::Value(Scalar::String("remote_user".into())), v.clone()),
                _ => (k.clone(), v.clone()),
            })
            .collect();
        return parse_play(&Yaml::Mapping(renamed), dir);
    }
    for (key, value) in map {
        let key = key.as_str().unwrap_or_default();
        // The reference's own words, measured: an attribute it does not have refuses the load
        // with exit 4.
        if play_keyword(key).is_none() {
            return Err(located_at_key(
                format!("'{key}' is not a valid attribute for a Play"),
                value,
            ));
        }
        // Refused rather than ignored: the play would run with arguments nobody validated.
        let off = match value {
            Yaml::Value(Scalar::Null | Scalar::Boolean(false)) => true,
            Yaml::Value(Scalar::String(text)) => text.is_empty(),
            _ => false,
        };
        if key == "validate_argspec" && !off {
            return Err(located_at_key(
                "the play keyword 'validate_argspec' is not supported yet".into(),
                value,
            ));
        }
    }
    let host_list = matches!(field(yaml, "hosts"), Some(Yaml::Sequence(_)));
    let host_patterns = match field(yaml, "hosts") {
        // Measured on ansible-core 2.19.12, for `hosts: []`.
        Some(Yaml::Sequence(items)) if items.is_empty() => {
            bail!("Hosts list cannot be empty. Please check your playbook")
        }
        Some(Yaml::Value(Scalar::String(s))) => vec![s.to_string()],
        // Every entry, or none: `filter_map` here dropped a non-string entry and ran the play
        // against the rest, which is a host list quietly shorter than the one written. The
        // reference refuses it instead, measured: `Hosts list contains an invalid host value:
        // '3'`, exit 4.
        Some(Yaml::Sequence(items)) => items
            .iter()
            .map(|i| {
                i.as_str().map(str::to_string).ok_or_else(|| {
                    anyhow!("Hosts list contains an invalid host value: '{}'", shown(i))
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?,
        None => {
            let message = "The field 'hosts' is required but was not set.".to_string();
            return Err(located(message, map));
        }
        Some(other) => bail!("'hosts' must be a string or a list, found {other:?}"),
    };
    let hosts = host_patterns.join(",");
    let name = field(yaml, "name")
        .and_then(|name| name.as_str().filter(|name| !name.is_empty()))
        .unwrap_or(&hosts)
        .to_string();
    let mut deferred = Deferred::default();
    // A template is rendered when the play starts. Until then the play gathers, so the step that
    // does it is in the list for the start to leave out.
    let refused = |err| keyword_refusal(yaml, err);
    let gather_written =
        boolean_or_template(yaml, "gather_facts", &mut deferred).map_err(refused)?;
    let gather_facts = gather_written.unwrap_or(true);
    let gather_written = gather_written.is_some() || deferred.gather_facts.is_some();
    super::origin::warn_reserved_keys(field(yaml, "vars"));
    let vars = match field(yaml, "vars") {
        None | Some(Yaml::Value(Scalar::Null)) => crate::tags::Tagged::default(),
        Some(v) => match crate::yaml::to_tagged_json(v).context("'vars'")? {
            Value::Object(map) => super::origin::tagged_vars(v, Arc::unwrap_or_clone(map)),
            _ => bail!("'vars' must be a mapping"),
        },
    };
    let vars_files = match field(yaml, "vars_files") {
        None | Some(Yaml::Value(Scalar::Null)) => Vec::new(),
        // An entry may be a list of alternatives, of which the first file that exists is read:
        // the reference's "conditional includes", which mimic `with_first_found`.
        Some(Yaml::Sequence(items)) => items
            .iter()
            .map(|i| match i {
                Yaml::Sequence(alternatives) => alternatives
                    .iter()
                    .map(|a| {
                        a.as_str().map(str::to_string).ok_or_else(|| {
                            anyhow!("'vars_files' entries must be strings or lists of strings")
                        })
                    })
                    .collect(),
                _ => i.as_str().map(|s| vec![s.to_string()]).ok_or_else(|| {
                    anyhow!("'vars_files' entries must be strings or lists of strings")
                }),
            })
            .collect::<anyhow::Result<_>>()?,
        Some(Yaml::Value(Scalar::String(s))) => vec![vec![s.to_string()]],
        _ => bail!("'vars_files' must be a list of paths"),
    };
    let tasks = task_list(field(yaml, "tasks"), "tasks")?;
    let pre_tasks = task_list(field(yaml, "pre_tasks"), "pre_tasks")?;
    let post_tasks = task_list(field(yaml, "post_tasks"), "post_tasks")?;
    let roles = match field(yaml, "roles") {
        None | Some(Yaml::Value(Scalar::Null)) => Vec::new(),
        Some(node) => parse_role_entries(node).context("'roles'")?,
    };
    let strategy = match field(yaml, "strategy") {
        None | Some(Yaml::Value(Scalar::Null)) => None,
        Some(Yaml::Value(Scalar::String(s))) => Some(s.to_string()),
        Some(other) => bail!("'strategy' must be a name, found {other:?}"),
    };
    let order = match field(yaml, "order") {
        None | Some(Yaml::Value(Scalar::Null)) => None,
        Some(Yaml::Value(Scalar::String(s))) => Some(s.to_string()),
        Some(Yaml::Value(Scalar::Integer(i))) => Some(i.to_string()),
        Some(other) => bail!("'order' must be a name, found {other:?}"),
    };
    // Kept as it was written, template included: the reference renders it when the play starts,
    // against the play's own variables and the run's extra variables.
    let serial = match field(yaml, "serial") {
        None | Some(Yaml::Value(Scalar::Null)) => None,
        Some(v) => Some(to_json(v).context("'serial'")?),
    };
    let (r#become, become_user) = escalation(yaml, "", &mut deferred).map_err(refused)?;
    let force_handlers =
        boolean_or_template(yaml, "force_handlers", &mut deferred).map_err(refused)?;
    let timeout = timeout(yaml, "", &mut deferred)?;
    let no_log = boolean_or_template(yaml, "no_log", &mut deferred).map_err(refused)?;
    let run_once = boolean_or_template(yaml, "run_once", &mut deferred).map_err(refused)?;
    let any_errors_fatal =
        boolean_or_template(yaml, "any_errors_fatal", &mut deferred).map_err(refused)?;
    let ignore_unreachable =
        boolean_or_template(yaml, "ignore_unreachable", &mut deferred).map_err(refused)?;
    Ok(Play {
        origin: task_origin(map),
        name,
        hosts,
        host_patterns,
        host_list,
        nameless: false,
        tags: tags(yaml, "")?,
        gather_facts,
        gather_written,
        vars,
        vars_files,
        import_when: Vec::new(),
        gather_when: Vec::new(),
        tasks,
        pre_tasks,
        post_tasks,
        roles,
        handlers: parse_handlers(field(yaml, "handlers"))?,
        force_handlers,
        dir: dir.to_path_buf(),
        r#become,
        become_user,
        connect: connect_keywords(yaml, "")?,
        strategy,
        order,
        timeout,
        throttle: throttle(yaml)?,
        debugger: debugger(yaml, "")?,
        serial,
        no_log,
        environment: environment(yaml, "")?,
        module_defaults: module_defaults(yaml, "")?,
        collections: collections(yaml, "")?,
        check_mode: flag(yaml, "check_mode").map_err(refused)?,
        diff: flag(yaml, "diff").map_err(refused)?,
        run_once,
        any_errors_fatal,
        ignore_errors: flag(yaml, "ignore_errors").map_err(refused)?,
        ignore_unreachable,
        deferred,
        max_fail_percentage: match field(yaml, "max_fail_percentage") {
            None | Some(Yaml::Value(Scalar::Null)) => None,
            Some(v) => Some(to_json(v).context("'max_fail_percentage'")?),
        },
        gather_subset: raw_keyword(yaml, "gather_subset")?,
        gather_timeout: raw_keyword(yaml, "gather_timeout")?,
        fact_path: raw_keyword(yaml, "fact_path")?,
        vars_prompt: vars_prompt(yaml)?,
        prompt_origins: prompt_origins(yaml),
    })
}

/// A keyword kept as written, `None` when it is absent or null.
fn raw_keyword(yaml: &Yaml, key: &str) -> anyhow::Result<Option<Value>> {
    match field(yaml, key) {
        None | Some(Yaml::Value(Scalar::Null)) => Ok(None),
        Some(v) => Ok(Some(to_json(v).with_context(|| format!("'{key}'"))?)),
    }
}

/// The keys of a `vars_prompt` entry, as the reference's loader lists them.
const PROMPT_KEYS: &[&str] = &[
    "name",
    "prompt",
    "default",
    "private",
    "confirm",
    "encrypt",
    "salt_size",
    "salt",
    "unsafe",
];

/// Where each entry of the play's `vars_prompt` wrote its `prompt`.
fn prompt_origins(yaml: &Yaml) -> Vec<Option<Origin>> {
    let at = |entry: &Yaml| field(entry, "prompt").and_then(value_origin);
    match field(yaml, "vars_prompt") {
        Some(Yaml::Sequence(entries)) => entries.iter().map(at).collect(),
        Some(one) => vec![at(one)],
        None => Vec::new(),
    }
}

/// The play's `vars_prompt`: a list of mappings, or one mapping, each with a `name` and no key
/// the reference does not know.
fn vars_prompt(yaml: &Yaml) -> anyhow::Result<Vec<Map<String, Value>>> {
    let entries = match raw_keyword(yaml, "vars_prompt")? {
        None => return Ok(Vec::new()),
        Some(Value::Array(items)) => Arc::unwrap_or_clone(items),
        Some(one) => vec![one],
    };
    entries
        .into_iter()
        .map(|entry| {
            let Value::Object(map) = entry else {
                bail!("Invalid vars_prompt data structure, expected a mapping per entry");
            };
            if !map.contains_key("name") {
                bail!("Invalid vars_prompt data structure, missing 'name' key");
            }
            if let Some(key) = map.keys().find(|k| !PROMPT_KEYS.contains(&k.as_str())) {
                bail!("Invalid vars_prompt data structure, found unsupported key '{key}'");
            }
            Ok(Arc::unwrap_or_clone(map))
        })
        .collect()
}

/// `environment`, wherever it is written: at most one layer per level, kept raw because its
/// values are templates the task renders against its own variables.
///
/// The value is not required to be a mapping here. Measured on ansible-core 2.19.12: a value
/// that is not one warns and is skipped while the task still runs, so refusing the load would
/// refuse a playbook the reference accepts.
pub(super) fn environment(yaml: &Yaml, context: &str) -> anyhow::Result<Vec<Value>> {
    match field(yaml, "environment") {
        None | Some(Yaml::Value(Scalar::Null)) => Ok(Vec::new()),
        Some(v) => Ok(vec![
            to_json(v).with_context(|| format!("{context}'environment'"))?,
        ]),
    }
}

/// `module_defaults`, wherever it is written: one layer per level, a mapping or a list of
/// mappings. The keys are action or group names and are read as they are; the values are
/// templates, rendered when a task runs.
pub(super) fn module_defaults(yaml: &Yaml, context: &str) -> anyhow::Result<Vec<Value>> {
    let layers = match field(yaml, "module_defaults") {
        None | Some(Yaml::Value(Scalar::Null)) => return Ok(Vec::new()),
        Some(Yaml::Sequence(items)) => items.iter().collect(),
        Some(node) => vec![node],
    };
    layers
        .into_iter()
        .map(|node| match to_json(node).with_context(|| format!("{context}'module_defaults'"))? {
            layer @ Value::Object(_) => Ok(layer),
            _ => bail!(
                "{context}The field 'module_defaults' is supposed to be a dictionary or list of dictionaries, the keys of which must be static action, module, or group names. Only the values may contain templates. For example: {{'ping': \"{{{{ ping_defaults }}}}\"}}"
            ),
        })
        .collect()
}

/// `collections`, wherever it is written: a name or a list of names, searched in order. Absent
/// is `None`, so the layer above is not hidden; a null or an empty list says none.
pub(super) fn collections(yaml: &Yaml, context: &str) -> anyhow::Result<Option<Vec<String>>> {
    match field(yaml, "collections") {
        None => Ok(None),
        Some(_) => names(yaml, "collections", context).map(Some),
    }
}

/// A play's `roles:` list, or the `dependencies:` of a `meta/main.yml`. The two are the same
/// grammar, read by the same code so they cannot drift: measured, a dependency carries its own
/// parameters and runs before the role that depends on it.
pub(crate) fn parse_role_entries(node: &Yaml) -> anyhow::Result<Vec<RoleEntry>> {
    let Yaml::Sequence(items) = node else {
        bail!(
            "A malformed role declaration was encountered: ds ({}) should be a list but was a {}",
            shown(node),
            super::load::tagged_class(node)
        );
    };
    items
        .iter()
        .enumerate()
        .map(|(i, item)| parse_role_entry(item).with_context(|| format!("role {}", i + 1)))
        .collect()
}

/// One role entry: a bare name, or a mapping naming the role and carrying keywords, the four
/// `*_from` selectors, and parameters.
///
/// The split between a keyword and a parameter is measured, not guessed: a free key on the entry
/// is a role parameter and beats a `set_fact` on the same name, while `vars:` on the entry does
/// not - so `vars:` is read as the block keyword it is and only the leftovers are parameters.
fn parse_role_entry(yaml: &Yaml) -> anyhow::Result<RoleEntry> {
    if let Some(name) = yaml.as_str() {
        // The `src,version,name` requirement of an old `requirements.yml`, refused in a play.
        if name.contains(',') {
            bail!("Invalid old style role requirement: {name}");
        }
        let mut entry = RoleEntry::named(name, RoleFrom::default());
        entry.keywords.origin = value_origin(yaml);
        return Ok(entry);
    }
    let map = yaml
        .as_mapping()
        .ok_or_else(|| anyhow!("a role must be a name or a mapping"))?;
    let name = match field(yaml, "role").or_else(|| field(yaml, "name")) {
        Some(Yaml::Value(Scalar::String(s))) => s.to_string(),
        Some(other) => bail!("'role' must be a name, found {other:?}"),
        None => bail!("a role entry needs 'role'"),
    };
    let mut from = RoleFrom::default();
    let mut params = crate::tags::Tagged::default();
    for (key, value) in map {
        let key = key
            .as_str()
            .ok_or_else(|| anyhow!("role '{name}': keys must be strings"))?;
        let selector = match key {
            "tasks_from" => Some(&mut from.tasks),
            "vars_from" => Some(&mut from.vars),
            "defaults_from" => Some(&mut from.defaults),
            "handlers_from" => Some(&mut from.handlers),
            _ => None,
        };
        if let Some(slot) = selector {
            *slot = value
                .as_str()
                .ok_or_else(|| anyhow!("role '{name}': '{key}' must be a file name"))?
                .to_string();
            continue;
        }
        if key == "role" || key == "name" {
            continue;
        }
        // A role entry takes the keywords a block takes, which is the list the reference checks
        // one against; anything else is a parameter for the role itself.
        if block_keyword(key).is_none() {
            let tree = super::origin::tree_of(value);
            params.insert(key.to_string(), crate::yaml::to_tagged_json(value)?, tree);
        }
    }
    let context = format!("role '{name}': ");
    let mut deferred = Deferred::default();
    let (r#become, become_user) = escalation(yaml, &context, &mut deferred)?;
    let (delegate_facts, delegate_to) = delegation(yaml, &context, &mut deferred)?;
    let timeout = timeout(yaml, &context, &mut deferred)?;
    let no_log = boolean_or_template(yaml, "no_log", &mut deferred)?;
    let run_once = boolean_or_template(yaml, "run_once", &mut deferred)?;
    let any_errors_fatal = boolean_or_template(yaml, "any_errors_fatal", &mut deferred)?;
    let ignore_unreachable = boolean_or_template(yaml, "ignore_unreachable", &mut deferred)?;
    Ok(RoleEntry {
        public: true,
        validate: true,
        unique: false,
        name,
        from,
        params,
        keywords: PlayTask {
            name: String::new(),
            tags: tags(yaml, &context)?,
            ignore_errors: flag(yaml, "ignore_errors")?,
            timeout,
            throttle: throttle(yaml)?,
            debugger: debugger(yaml, &context)?,
            vars: mapping(yaml, "vars", &context)?,
            when: conditions(yaml, "when", &context)?,
            r#become,
            become_user,
            connect: connect_keywords(yaml, &context)?,
            notify: names(yaml, "notify", &context)?,
            no_log,
            environment: environment(yaml, &context)?,
            module_defaults: module_defaults(yaml, &context)?,
            collections: collections(yaml, &context)?,
            check_mode: flag(yaml, "check_mode")?,
            diff: flag(yaml, "diff")?,
            run_once,
            any_errors_fatal,
            ignore_unreachable,
            delegate_facts,
            delegate_to,
            deferred,
            origin: task_origin(map),
            ..PlayTask::empty()
        },
    })
}
