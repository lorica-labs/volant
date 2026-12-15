// SPDX-License-Identifier: GPL-3.0-or-later
//! Reading variable files from disk: `group_vars`, `host_vars`, `include_vars` and `-e`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::value::{Map, Value};
use anyhow::{Context, bail};

use super::Tagged;
use crate::tags::{TagTree, top_level};
use crate::yaml;

/// `hash_behaviour = merge`, set once from the configuration before anything is read.
static HASH_MERGE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Sets `hash_behaviour`: `true` for `merge`. Measured on ansible-core 2.19.12, `merge` lays a
/// mapping over a mapping of the same name key by key, between every two variable sources, and
/// prints no deprecation warning.
pub fn set_hash_merge(on: bool) {
    HASH_MERGE.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn hash_merge() -> bool {
    HASH_MERGE.load(std::sync::atomic::Ordering::Relaxed)
}

/// The variables of `existing` with `new` laid over them, mappings merged key by key all the way
/// down and anything else replaced: `merge_hash` of ansible-core.
pub(crate) fn merge_hash(
    existing: &Map<String, Value>,
    new: &Map<String, Value>,
) -> Map<String, Value> {
    let mut out = existing.clone();
    for (key, value) in new {
        let merged = match (out.get(key), value) {
            (Some(Value::Object(old)), Value::Object(fresh)) => Value::from(merge_hash(old, fresh)),
            _ => value.clone(),
        };
        out.insert(key.clone(), merged);
    }
    out
}

/// Lays one value over the variable of that name: `combine_vars` of ansible-core, which replaces
/// it, or merges two mappings under `hash_behaviour = merge`.
fn combine_one(target: &mut Map<String, Value>, key: &str, value: &Value) {
    let merged = match (hash_merge(), target.get(key), value) {
        (true, Some(Value::Object(old)), Value::Object(fresh)) => {
            Value::from(merge_hash(old, fresh))
        }
        _ => value.clone(),
    };
    target.insert(key.to_string(), merged);
}

#[cfg(test)]
pub(crate) fn extend(target: &mut Map<String, Value>, source: &Map<String, Value>) {
    for (k, v) in source {
        combine_one(target, k, v);
    }
}

/// `extend`, leaving out the names in `skip`.
pub(super) fn extend_except(
    target: &mut Map<String, Value>,
    source: &Map<String, Value>,
    skip: &BTreeSet<String>,
) {
    for (k, v) in source {
        if !skip.contains(k) {
            combine_one(target, k, v);
        }
    }
}

/// `group_vars/` or `host_vars/`: for each name, the first of `name`, then `name` with each of
/// `yaml_valid_extensions` in turn (`.yml`, `.yaml`, `.json` unless set), that exists, like `find_vars_files` of ansible-core. A directory contributes its
/// files in name order, sub-directories walked in place, and only those with no extension or a
/// YAML or JSON one. Hidden files and editor backups are ignored.
pub(crate) fn load_vars_dir(dir: &Path) -> anyhow::Result<BTreeMap<String, Tagged>> {
    let mut chosen: BTreeMap<String, (usize, PathBuf)> = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(BTreeMap::new());
    };
    for path in entries.filter_map(Result::ok).map(|e| e.path()) {
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if ignored(file_name) {
            continue;
        }
        let (name, rank) = split_vars_extension(file_name, super::yaml_extensions());
        let best = chosen
            .entry(name.to_string())
            .or_insert((rank, path.clone()));
        if rank < best.0 {
            *best = (rank, path);
        }
    }
    let mut out = BTreeMap::new();
    for (name, (_, path)) in chosen {
        let mut target = Tagged::default();
        if path.is_dir() {
            for file in vars_files_in(&path) {
                target.extend(&load_group_file(&file)?);
            }
        } else {
            target.extend(&load_group_file(&path)?);
        }
        out.insert(name, target);
    }
    Ok(out)
}

/// The variable files of a directory, in the order they are read: `_get_dir_vars_files`.
fn vars_files_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    paths.sort();
    let mut out = Vec::new();
    for path in paths {
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if ignored(file_name) {
            continue;
        }
        let ext = Path::new(file_name).extension();
        if path.is_dir() {
            if ext.is_none() {
                out.extend(vars_files_in(&path));
            }
        } else if path.is_file()
            && ext.is_none_or(|ext| {
                // Inside a directory the reference wants the extension listed with its dot.
                let dotted = format!(".{}", ext.to_string_lossy());
                super::yaml_extensions().contains(&dotted)
            })
        {
            out.push(path);
        }
    }
    out
}

/// A `group_vars` or `host_vars` file. The reference stops a vaulted one it cannot read with
/// exit 4 and the bare reason.
fn load_group_file(path: &Path) -> anyhow::Result<Tagged> {
    load_vars_file(path).map_err(|err| match err.downcast_ref::<VaultFile>() {
        Some(vault) => crate::stats::Refusal::at(4, &vault.reason),
        None => err,
    })
}

fn ignored(file_name: &str) -> bool {
    file_name.starts_with('.') || file_name.ends_with('~')
}

/// The name a variable file answers to and its rank among the spellings: 0 for none, then each
/// of `extensions` in order, a dot added to one written without; any other extension is part of
/// the name.
fn split_vars_extension<'a>(file_name: &'a str, extensions: &[String]) -> (&'a str, usize) {
    for (rank, ext) in extensions.iter().enumerate() {
        if ext.is_empty() {
            continue;
        }
        let cut = file_name.strip_suffix(ext.as_str());
        let stem = if ext.contains('.') {
            cut
        } else {
            cut.and_then(|s| s.strip_suffix('.'))
        };
        if let Some(stem) = stem {
            return (stem, rank + 1);
        }
    }
    (file_name, 0)
}

/// A vaulted file that could not be read, with the reference's reason.
#[derive(Debug)]
pub struct VaultFile {
    pub path: PathBuf,
    pub reason: String,
}

impl std::fmt::Display for VaultFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Invalid vars_files file '{}': {}",
            self.path.display(),
            self.reason
        )
    }
}

impl std::error::Error for VaultFile {}

/// A YAML or JSON file read, before anyone checks what its document is.
pub struct VarsDocument {
    /// The first document of the file, or null when there is none.
    pub value: Value,
    /// Whether the file was vaulted: `include_vars` hides the result of a task that read one.
    pub encrypted: bool,
    /// The tags of `value`: where each part was written, every string trusted.
    pub tags: Option<TagTree>,
}

/// The first document of a YAML or JSON file. A vaulted file is decrypted with the run's secrets
/// first, and a failure of the vault is a [`VaultFile`] inside the error.
pub fn read_vars_document(path: &Path) -> anyhow::Result<VarsDocument> {
    let mut bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let encrypted = crate::vault::is_encrypted(&bytes);
    if encrypted {
        bytes = crate::vault::decrypt(&bytes, &crate::vault::run_secrets()).map_err(|e| {
            anyhow::Error::new(VaultFile {
                path: path.to_path_buf(),
                reason: crate::vault::sentence(&e.0),
            })
        })?;
    }
    let text = String::from_utf8(bytes).with_context(|| format!("reading {}", path.display()))?;
    let source = path.display().to_string();
    let (docs, origins) = yaml::load_with_origins(&text, &source)?;
    let (value, tags) = match docs.first() {
        None => (Value::Null, None),
        Some(doc) => {
            let value =
                yaml::to_tagged_json(doc).with_context(|| format!("in {}", path.display()))?;
            if encrypted {
                crate::secrets::register_scalars(&value);
            }
            let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
            let absolute = absolute.display().to_string();
            let tags = yaml::tags_of(doc, &origins, Some(&absolute), true);
            let tags = if encrypted {
                tags.map(TagTree::encrypted_source)
            } else {
                tags
            };
            (value, tags)
        }
    };
    yaml::note_value_origins(&docs, &origins, &source, &text);
    Ok(VarsDocument {
        value,
        encrypted,
        tags,
    })
}

/// A YAML or JSON file whose document is a mapping. An empty file is an empty mapping. A vaulted
/// file is decrypted with the run's secrets first.
pub fn load_vars_file(path: &Path) -> anyhow::Result<Tagged> {
    let document = read_vars_document(path)?;
    match document.value {
        Value::Object(map) => Ok(Tagged::new(
            Arc::unwrap_or_clone(map),
            top_level(document.tags),
        )),
        Value::Null => Ok(Tagged::default()),
        _ => bail!(
            "{}: a variables file must contain a mapping",
            path.display()
        ),
    }
}

/// A play's `vars_files` file: a mapping, or a list of mappings merged in order, a later one
/// winning, as ansible-core 2.19.12's `preprocess_vars` reads one.
pub fn load_play_vars_file(path: &Path) -> anyhow::Result<Tagged> {
    let document = read_vars_document(path)?;
    match document.value {
        Value::Array(items) if items.iter().all(Value::is_object) => {
            let mut merged = Tagged::default();
            for (i, item) in Arc::unwrap_or_clone(items).into_iter().enumerate() {
                if let Value::Object(map) = item {
                    let tags = top_level(document.tags.as_ref().and_then(|t| t.index(i)).cloned());
                    for (name, value) in Arc::unwrap_or_clone(map) {
                        let tree = tags.get(&name).cloned();
                        merged.insert(name, value, tree);
                    }
                }
            }
            Ok(merged)
        }
        Value::Array(_) => bail!(
            "{}: a variables file must contain a mapping or a list of mappings",
            path.display()
        ),
        _ => load_vars_file(path),
    }
}

/// Every path an `include_vars` naming `name` looks in, in the order it looks.
///
/// Measured on ansible-core 2.19.12 by reading the list a missing file prints. From a task inside
/// a role whose `tasks/` wrote the statement, the six are `<role>/vars/`, `<role>/`,
/// `<role>/tasks/vars/`, `<role>/tasks/`, `<playbook>/vars/` and `<playbook>/`: three bases, each
/// with its `vars/` first. From a playbook task the role base is absent and the other two are the
/// same directory, which is why the reference's own message lists the playbook's two **twice** -
/// reproduced here rather than deduplicated, because the message is what the operator reads and
/// the list is the message.
///
/// An absolute name short-circuits the walk: it is the one path, and the only one worth naming.
pub fn include_vars_paths(
    file_dir: &Path,
    role_dir: Option<&Path>,
    playbook_dir: &Path,
    name: &str,
) -> Vec<PathBuf> {
    let named = Path::new(name);
    if named.is_absolute() {
        return vec![named.to_path_buf()];
    }
    let mut out = Vec::new();
    for base in role_dir.into_iter().chain([file_dir, playbook_dir]) {
        out.push(base.join("vars").join(name));
        out.push(base.join(name));
    }
    out
}

/// `-e` values: `key=value` pairs (strings), inline JSON or YAML mappings, and `@file`.
/// Later items win over earlier ones.
///
/// A value given inline carries the origin `<CLI option '-e'>` and is trusted, as the
/// reference tags the option's text; a file's values carry their place in it.
pub fn parse_extra_vars(items: &[String], base: &Path) -> anyhow::Result<Tagged> {
    let mut out = Tagged::default();
    let origin = crate::tags::origin_described("<CLI option '-e'>");
    let inline = |out: &mut Tagged, map: &Map<String, Value>| {
        for (name, value) in map {
            out.combine_one(
                name,
                value,
                crate::tags::uniform(value, origin, true).as_ref(),
            );
        }
    };
    for item in items {
        let item = item.trim();
        if let Some(file) = item.strip_prefix('@') {
            let loaded = load_vars_file(&base.join(file))?;
            for name in loaded.keys() {
                let at = super::reserved::key_origin(name, loaded.tree(name));
                super::reserved::hold_extra(name, at.as_ref());
            }
            out.extend(&loaded);
        } else if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(item) {
            // JSON is read as ansible-core's own decoder reads it, `__ansible_unsafe` and all:
            // measured, `-e '{"x": {"__ansible_unsafe": "{{ 1 }}"}}'` keeps `{{ 1 }}` as text.
            for (name, value) in map.iter() {
                super::reserved::hold_extra_described(name, "<unknown>");
                let (value, tree) = yaml::unsafe_markers(value, origin);
                out.combine_one(name, &value, tree.as_ref());
            }
        } else if item.starts_with('{') || item.starts_with('[') {
            let docs = yaml::load(item, "extra vars")?;
            match docs.first().map(yaml::to_tagged_json).transpose()? {
                Some(Value::Object(map)) => {
                    map.keys()
                        .for_each(|k| super::reserved::hold_extra_described(k, "<unknown>"));
                    inline(&mut out, &map);
                }
                _ => bail!("extra vars must be a mapping: {item}"),
            }
        } else {
            let (options, raw) = crate::splitter::parse_kv(item)?;
            // Words that are no `key=value` come back as the variable `_raw_params`.
            let map = options
                .into_iter()
                .chain(raw.map(|raw| ("_raw_params".to_string(), raw)))
                .map(|(k, v)| (k, Value::from(yaml::literal_escapes(&v))))
                .collect::<Map<String, Value>>();
            map.keys()
                .for_each(|k| super::reserved::hold_extra_described(k, "<CLI option '-e'>"));
            inline(&mut out, &map);
        }
    }
    Ok(out)
}
