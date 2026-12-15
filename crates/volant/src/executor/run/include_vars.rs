// SPDX-License-Identifier: GPL-3.0-or-later
//! `include_vars`, run where every other controller-side module runs.
//!
//! Measured on ansible-core 2.19.12: a file that is there sets each of its keys as a fact and
//! answers `{"ansible_facts": {...}, "ansible_included_var_files": ["<abs>"], "changed": false}`,
//! a `name:` puts the whole mapping under that one key, and a file that is nowhere fails the task
//! with the paths it looked in spelled out one per line. `dir:` reads every file of a tree, see
//! [`crate::vars::include_dir`].
//!
//! The variables land in their own layer, under `set_fact` and registered values as in the
//! reference, once the task is judged, through [`super::record::record_local_facts`].

use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;

use crate::value::TaskResult;
use crate::value::{Map, Value, json};

use crate::compile::Step;
use crate::executor::prepare::Item;
use crate::executor::python_type;
use crate::playbook::python_repr;
use crate::tags::{TagMap, TagTree};
use crate::vars::{
    Chain, Failure, HostVars, Scan, VarStore, include_dir, include_vars_paths, join_path,
    read_failure, read_vars_document,
};

use super::output::python_falsy;
use super::retry::raised;

/// The key a result names the variables it set that are data under, for
/// [`super::record::record_local_facts`]. Like every `_volant_` key it is taken off before anything
/// shows or registers the result.
pub(super) const DATA_KEY: &str = "_volant_data";

/// The tags of the variables the result sets, by name, as JSON: a `_volant_` key too.
pub(super) const TAGS_KEY: &str = "_volant_tags";

/// Puts `tags`, those of the facts a result sets, under [`TAGS_KEY`] of the result `r`.
pub(super) fn put_tags(r: &mut Map<String, Value>, tags: TagMap) {
    if !tags.is_empty() {
        r.insert(TAGS_KEY.into(), json!(tags.into_iter().collect::<Vec<_>>()));
    }
}

/// The tags [`TAGS_KEY`] holds in `result`. A tree that names a set this process never interned
/// is dropped, so a result can only carry tags the run gave it.
pub(super) fn result_tags(result: &TaskResult) -> TagMap {
    let Some(entries) = result.0.get(TAGS_KEY) else {
        return TagMap::new();
    };
    serde_json::from_value::<Vec<(String, TagTree)>>(serde_json::Value::from(entries.clone()))
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, tree)| tree.is_known())
        .collect()
}

/// The options that only mean something for a directory, and so cannot be given with a file.
const DIR_OPTIONS: [&str; 6] = [
    "dir",
    "depth",
    "files_matching",
    "ignore_files",
    "extensions",
    "ignore_unknown_extensions",
];

/// The other options the action takes. Any name outside the two lists fails the task, the
/// documented `free_form` too.
const FILE_OPTIONS: [&str; 4] = ["file", "_raw_params", "name", "hash_behaviour"];

/// What the reference's `include_vars` does on a failure it caught: a `message` beside the
/// variables read so far, and the generic sentence a task that did not return a `msg` gets.
struct Returned {
    message: String,
    facts: Map<String, Value>,
    files: Vec<String>,
    encrypted: bool,
    warnings: Vec<&'static str>,
}

impl Returned {
    fn of(message: impl Into<String>) -> Self {
        Returned {
            message: message.into(),
            facts: Map::new(),
            files: Vec::new(),
            encrypted: false,
            warnings: Vec::new(),
        }
    }
}

/// An exception the action raised: the task fails with this text and nothing else.
fn raise(text: &str) -> TaskResult {
    raised(&format!("Task failed: {text}"), Vec::new())
}

/// An exception the action raised about one of the task's values: the error block prints the
/// text a second time as the cause, at the value, when the playbook placed it.
fn raise_at(text: &str, at: Option<&crate::playbook::Origin>) -> TaskResult {
    match at {
        Some(at) => raised(
            &format!("Task failed: {text}"),
            vec![crate::render::cause(text, Some(at), None)],
        ),
        None => raise(text),
    }
}

/// An exception the action raised from inside another one: the error block prints the text a
/// second time as the cause, and names the file it is about when there is one.
fn chained(text: &str, file: Option<String>) -> TaskResult {
    let at = file.map(|path| crate::playbook::Origin {
        path: path.into(),
        line: 0,
        col: 0,
    });
    raised(
        &format!("Task failed: {text}"),
        vec![crate::render::cause(text, at.as_ref(), None)],
    )
}

/// Python's `str()` of a value, as the reference formats a pattern it was handed.
fn py_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.to_string(),
        other => python_repr(other),
    }
}

/// The type name a Python comparison or a hash of `value` names in its error: the controller's
/// tagged variants of the builtin types.
fn tagged_type(value: &Value) -> String {
    match value {
        Value::String(_) | Value::Array(_) | Value::Object(_) => {
            format!("_AnsibleTagged{}", {
                let name = python_type(value);
                let mut chars = name.chars();
                chars
                    .next()
                    .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
                    .unwrap_or_default()
            })
        }
        other => python_type(other).to_string(),
    }
}

/// `include_vars`, for one item of the task.
pub(super) fn run_include_vars(item: &Item, step: &Step, store: &Mutex<VarStore>) -> TaskResult {
    let args = &item.args;
    let known = |k: &str| DIR_OPTIONS.contains(&k) || FILE_OPTIONS.contains(&k);
    // The reference names the first bad one in name order, not in the order written.
    let origins = &step.task.value_origins;
    if let Some(key) = args.keys().filter(|k| !known(k)).min() {
        return raise_at(
            &format!("{key} is not a valid option in include_vars"),
            origins.get(&format!("args.{key}:key")),
        );
    }
    let wants_dir = DIR_OPTIONS.iter().any(|k| args.contains_key(*k));
    let wants_file = args.contains_key("file") || args.contains_key("_raw_params");
    if wants_dir && wants_file {
        return raise("You are mixing file only and dir only arguments, these are incompatible");
    }
    if args.get("extensions").is_some_and(|v| !v.is_array()) {
        return raise_at(
            "The 'extensions' option must be a list.",
            origins.get("args.extensions"),
        );
    }
    let truthy = |key: &str| args.get(key).filter(|v| !python_falsy(v));
    let outcome = match truthy("dir") {
        Some(dir) => read_directory(dir, item, step),
        None => read_file(item, step, store),
    };
    let (facts, files, encrypted, tags) = match outcome {
        Ok(read) => read,
        Err(Done::Raised(result)) => return result,
        Err(Done::Returned(failure)) => {
            let failure = *failure;
            let facts = match wrap(truthy("name"), failure.facts) {
                Ok(facts) => facts,
                Err(result) => return result,
            };
            return failed(Returned { facts, ..failure });
        }
    };
    let facts = match wrap(truthy("name"), facts) {
        Ok(facts) => facts,
        Err(result) => return result,
    };
    let mut tags = wrap_tags(truthy("name"), tags);
    let (facts, data) = if args.get("hash_behaviour").and_then(Value::as_str) == Some("merge") {
        merged_over(&item.vars, facts, &mut tags)
    } else {
        (facts, Vec::new())
    };
    let mut r = Map::new();
    r.insert("ansible_facts".into(), Value::from(facts));
    r.insert("ansible_included_var_files".into(), json!(files));
    r.insert("changed".into(), json!(false));
    r.insert("failed".into(), json!(false));
    if encrypted {
        r.insert("_ansible_no_log".into(), json!(true));
    }
    if !data.is_empty() {
        r.insert(DATA_KEY.into(), json!(data));
    }
    put_tags(&mut r, tags);
    TaskResult(r)
}

/// How a read ended when it did not end in variables.
enum Done {
    /// The action raised.
    Raised(TaskResult),
    /// The module answered a failure.
    Returned(Box<Returned>),
}

type Read = (Map<String, Value>, Vec<String>, bool, TagMap);

/// The tags of what [`wrap`] made of the variables `tags` are the tags of.
fn wrap_tags(name: Option<&Value>, tags: TagMap) -> TagMap {
    let Some(name) = name else {
        return tags;
    };
    let key = name
        .as_str()
        .map_or_else(|| name.to_string(), str::to_string);
    let children = crate::tags::Children::Map(tags.into_iter().collect());
    TagTree::node(crate::tags::TagSetId::NONE, children)
        .map(|tree| (key, tree))
        .into_iter()
        .collect()
}

/// The variables under the one name `name:` gave, the reference's `scope[name] = results`, or as
/// they are. A name that is not hashable fails the way Python's dict does.
fn wrap(name: Option<&Value>, facts: Map<String, Value>) -> Result<Map<String, Value>, TaskResult> {
    let Some(name) = name else {
        return Ok(facts);
    };
    let key = match name {
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => {
            return Err(raise(&format!("unhashable type: '{}'", tagged_type(name))));
        }
        other => other.to_string().into(),
    };
    let mut scope = Map::new();
    scope.insert(key.to_string(), Value::from(facts));
    Ok(scope)
}

/// `hash_behaviour: merge`: each name the result sets, merged over the variable of that name the
/// task already sees when both are mappings. Any other `hash_behaviour` replaces, which is what
/// the result already does.
///
/// The second answer names the merged variables that hold what a managed host returned, whichever
/// of their leaves it is: they are data, as a `set_fact` value built from such text is. A value
/// that replaces another takes the status of the new value, which is the file's own text.
fn merged_over(
    vars: &HostVars,
    facts: Map<String, Value>,
    tags: &mut TagMap,
) -> (Map<String, Value>, Vec<String>) {
    let mut data = Vec::new();
    let merged = facts
        .into_iter()
        .map(|(key, value)| {
            let merged = match (vars.get(&key), &value) {
                (Some(old @ Value::Object(old_map)), Value::Object(fresh)) => {
                    if vars.is_from_host(&key) {
                        data.push(key.clone());
                    }
                    let tree = crate::tags::merge(vars.tree(&key), tags.get(&key), old, &value);
                    match tree {
                        Some(tree) => _ = tags.insert(key.clone(), tree),
                        None => _ = tags.shift_remove(&key),
                    }
                    Value::from(crate::vars::merge_hash(old_map, fresh))
                }
                _ => value,
            };
            (key, merged)
        })
        .collect();
    (merged, data)
}

fn failed(failure: Returned) -> TaskResult {
    let mut body = Map::new();
    body.insert("ansible_facts".into(), Value::from(failure.facts));
    body.insert("ansible_included_var_files".into(), json!(failure.files));
    body.insert("changed".into(), json!(false));
    body.insert("message".into(), json!(failure.message));
    // The sentence of a task that died rather than failed, as the reference words it.
    body.insert(
        "msg".into(),
        json!("Task failed: Action failed: Unknown error."),
    );
    body.insert("failed".into(), json!(true));
    if !failure.warnings.is_empty() {
        body.insert("warnings".into(), json!(failure.warnings));
    }
    if failure.encrypted {
        body.insert("_ansible_no_log".into(), json!(true));
    }
    TaskResult(body)
}

/// One file, named by `file:` or by the free-form text, looked for where the reference looks.
fn read_file(item: &Item, step: &Step, store: &Mutex<VarStore>) -> Result<Read, Done> {
    let args = &item.args;
    let named = args
        .get("file")
        .filter(|v| !python_falsy(v))
        .or_else(|| args.get("_raw_params"))
        .and_then(Value::as_str)
        .map(|text| text.trim_end_matches('\n'))
        .filter(|text| !text.is_empty());
    let Some(name) = named else {
        let mut failure = Returned::of(
            "Could not find file on the Ansible Controller.\nIf you are using a module and expect the file to exist on the remote, see the remote_src option",
        );
        failure.warnings = vec!["Invalid request to find a file that matches a \"null\" value"];
        return Err(Done::Returned(Box::new(failure)));
    };
    let playbook_dir = store
        .lock()
        .expect("vars lock")
        .playbook_dir()
        .to_path_buf();
    let searched = include_vars_paths(
        &step.origin.file_dir,
        step.origin.role_dir.as_deref(),
        &playbook_dir,
        name,
    );
    let Some(path) = searched.iter().find(|p| p.exists()) else {
        // The reference's own wording and its own shape, measured: `ansible_facts` and
        // `ansible_included_var_files` are both present and empty, the paths are listed one per
        // tab-indented line, and `msg` carries the sentence a task that died rather than failed
        // gets.
        return Err(Done::Returned(Box::new(Returned::of(format!(
            "Could not find or access '{name}'\nSearched in:\n{} on the Ansible Controller.\nIf you are using a module and expect the file to exist on the remote, see the remote_src option",
            searched
                .iter()
                .map(|p| format!("\t{}", p.display()))
                .collect::<Vec<_>>()
                .join("\n")
        )))));
    };
    let shown = path.display().to_string();
    let document = read_vars_document(path)
        .map_err(|err| Done::Returned(Box::new(Returned::of(read_failure(&shown, &err)))))?;
    let facts = match document.value {
        Value::Object(map) => map,
        Value::Null => Arc::new(Map::new()),
        _ => {
            let mut failure = Returned::of(format!(
                "{} must be stored as a dictionary/hash",
                python_repr(&Value::from(shown.as_str()))
            ));
            failure.encrypted = document.encrypted;
            return Err(Done::Returned(Box::new(failure)));
        }
    };
    // Each reserved name at its line, the file read again only when it holds one.
    if facts.keys().any(|k| crate::vars::reserved::is_reserved(k)) {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        for name in facts.keys() {
            let at = crate::vars::reserved::top_level_key(&shown, &text, name);
            crate::vars::reserved::warn_if_reserved(name, at.as_ref());
        }
    }
    let tags = crate::tags::top_level(document.tags);
    Ok((
        Arc::unwrap_or_clone(facts),
        vec![shown],
        document.encrypted,
        tags,
    ))
}

/// Every file of a directory: the options checked in the order the reference checks them, the
/// directory looked for where the reference looks, then the tree read.
fn read_directory(dir: &Value, item: &Item, step: &Step) -> Result<Read, Done> {
    let args = &item.args;
    let fail = |text: &str| Done::Raised(raise(text));
    let origins = &step.task.value_origins;
    // A value that is no list was refused before the directory was looked at.
    let extensions = match args.get("extensions") {
        Some(Value::Array(list)) => Arc::unwrap_or_clone(list.clone()),
        _ => ["yaml", "yml", "json"].map(Value::from).to_vec(),
    };
    let present = |key: &str| args.get(key).filter(|v| !python_falsy(v));
    let pattern = present("files_matching").map(py_str);
    // The depth is first compared with a level once the directory is being read.
    let depth = match present("depth") {
        None => Ok(0.0),
        Some(Value::Bool(_)) => Ok(1.0),
        Some(Value::Number(n)) => Ok(n.as_f64().unwrap_or(0.0)),
        Some(other) => Err(other.clone()),
    };
    let unknown_ok = present("ignore_unknown_extensions").is_some();
    let Some(dir) = dir.as_str() else {
        return Err(fail("the 'dir' option must be a string"));
    };
    let top = match step.origin.role_dir.as_deref() {
        Some(role) => role_directory(role, dir),
        None => join_path(&step.origin.file_dir.to_string_lossy(), dir),
    };
    // `files_matching` is compiled before `ignore_files` is looked at.
    let scan = Scan::new(pattern.as_deref(), extensions, unknown_ok).map_err(|text| fail(&text))?;
    let ignore = match present("ignore_files") {
        None => Vec::new(),
        Some(Value::String(text)) => {
            crate::playbook::deprecate_ignore_string(origins.get("args.ignore_files"));
            text.split_whitespace().map(str::to_string).collect()
        }
        Some(Value::Array(list)) => list.iter().map(py_str).collect(),
        Some(_) => {
            return Err(Done::Raised(raise_at(
                "The 'ignore_files' option must be a list.",
                origins.get("args.ignore_files"),
            )));
        }
    };
    let scan = scan.ignoring(ignore);
    let path = Path::new(&top);
    if !path.exists() {
        return Err(Done::Returned(Box::new(Returned::of(format!(
            "{top} directory does not exist"
        )))));
    }
    if !path.is_dir() {
        return Err(Done::Returned(Box::new(Returned::of(format!(
            "{top} is not a directory"
        )))));
    }
    let depth = depth.map_err(|bad| {
        fail(&format!(
            "'>' not supported between instances of 'int' and '{}'",
            tagged_type(&bad)
        ))
    })?;
    match include_dir(&top, &scan.with_depth(depth)) {
        Ok(read) => Ok((read.facts, read.files, read.encrypted, read.tags)),
        Err(Failure::Returned {
            message,
            facts,
            files,
            encrypted,
        }) => Err(Done::Returned(Box::new(Returned {
            message,
            facts,
            files,
            encrypted,
            warnings: Vec::new(),
        }))),
        Err(Failure::Raised { text, chain }) => Err(Done::Raised(match chain {
            Chain::Cause => chained(&text, None),
            Chain::CauseAt(path) => chained(&text, Some(path)),
            Chain::Pattern(index) => match origins.get(&format!("args.ignore_files.{index}")) {
                Some(at) => raise_at(&text, Some(at)),
                None => chained(&text, None),
            },
        })),
    }
}

/// Where a task of a role looks for `dir`: a name that starts with `vars/` is the role's own path
/// when that exists, any other is under the role's `vars/`.
fn role_directory(role: &Path, dir: &str) -> String {
    let role = role.to_string_lossy();
    if dir.split('/').next() == Some("vars") {
        let inside = join_path(&role, dir);
        if Path::new(&inside).exists() {
            return inside;
        }
        return dir.to_string();
    }
    join_path(&join_path(&role, "vars"), dir)
}
