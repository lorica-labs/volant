// SPDX-License-Identifier: GPL-3.0-or-later
//! The files of a collection whose `galaxy.yml` has a `manifest` key, as ansible-core 2.22.1
//! picks them (`_build_files_manifest_distlib`): its default directives and the collection's,
//! read as `distlib.manifest` 0.4 reads them. A pattern only ever chooses among the files found
//! under the collection, so none can name a file outside it.

use std::collections::BTreeSet;
use std::path::Path;

use regex::Regex;
use sha2::{Digest as _, Sha256};

use super::Entry;
use crate::galaxy::Failure;
use crate::value::Value;

/// The plugin types ansible-core 2.22.1 documents, whose YAML a build takes.
const DOCUMENTED: [&str; 14] = [
    "become",
    "cache",
    "callback",
    "cliconf",
    "connection",
    "filter",
    "httpapi",
    "inventory",
    "lookup",
    "netconf",
    "shell",
    "strategy",
    "test",
    "vars",
];

const ACTIONS: [&str; 8] = [
    "include",
    "exclude",
    "global-include",
    "global-exclude",
    "recursive-include",
    "recursive-exclude",
    "graft",
    "prune",
];

/// The directives a build follows: ansible-core's around the collection's own, or only the
/// latter under `omit_default_directives`.
fn directives(
    manifest: &Value,
    license_file: &str,
    (namespace, name): (&str, &str),
) -> Result<Vec<String>, Failure> {
    let invalid = |why: String| Failure::error(format!("Invalid \"manifest\" provided: {why}"));
    let (mut given, mut omit) = (&Value::Null, &Value::Null);
    match manifest {
        Value::Null => {}
        Value::Object(map) => {
            for (key, value) in map.iter() {
                match key.as_str() {
                    "directives" => given = value,
                    "omit_default_directives" => omit = value,
                    other => {
                        return Err(invalid(format!(
                            "ManifestControl.__init__() got an unexpected keyword argument '{other}'"
                        )));
                    }
                }
            }
        }
        other => {
            return Err(invalid(format!(
                "ansible.galaxy.collection.ManifestControl() argument after ** must be a mapping, not {}",
                crate::galaxy::requirements::python_type(other)
            )));
        }
    }
    let given: &[Value] = match given {
        Value::Null => &[],
        Value::Array(list) => list,
        other => {
            return Err(Failure::error(format!(
                "\"manifest.directives\" must be a list, got: {}",
                crate::galaxy::requirements::python_type(other)
            )));
        }
    };
    let omit = match omit {
        Value::Null => false,
        Value::Bool(b) => *b,
        other => {
            return Err(Failure::error(format!(
                "\"manifest.omit_default_directives\" is expected to be a boolean, got: {}",
                crate::galaxy::requirements::python_type(other)
            )));
        }
    };
    if omit && given.is_empty() {
        return Err(Failure::error(
            "\"manifest.omit_default_directives\" was set to True, but no directives were defined in \"manifest.directives\". This would produce an empty collection artifact.",
        ));
    }
    let mut out: Vec<String> = if omit {
        Vec::new()
    } else {
        default_directives(license_file)
    };
    for directive in given {
        let Value::String(directive) = directive else {
            // The reference joins the lines to show them at `-vvv`, and fails there.
            return Err(Failure::unexpected(&format!(
                "sequence item {}: expected str instance, {} found",
                out.len(),
                crate::galaxy::requirements::python_type(directive)
            )));
        };
        out.push(directive.to_string());
    }
    if !omit {
        out.extend([
            format!("exclude galaxy.yml galaxy.yaml MANIFEST.json FILES.json {namespace}-{name}-*.tar.gz"),
            "recursive-exclude tests/output **".into(),
            "global-exclude /.* /__pycache__ *.pyc *.pyo *.bak *~ *.swp".into(),
        ]);
    }
    Ok(out)
}

/// What a build takes before the collection's own directives.
fn default_directives(license_file: &str) -> Vec<String> {
    let mut out: Vec<String> = [
        "include meta/*.yml",
        "include *.txt *.md *.rst *.license COPYING LICENSE",
        "recursive-include .reuse **",
        "recursive-include LICENSES **",
        "recursive-include tests **",
        "recursive-include docs **.rst **.yml **.yaml **.json **.j2 **.txt **.license",
        "recursive-include roles **.yml **.yaml **.json **.j2 **.license",
        "recursive-include playbooks **.yml **.yaml **.json **.license",
        "recursive-include changelogs **.yml **.yaml **.license",
        "recursive-include plugins */**.py */**.license",
    ]
    .map(String::from)
    .into();
    if !license_file.is_empty() {
        out.push(format!("include {license_file}"));
    }
    out.extend(
        DOCUMENTED.map(|plugin| format!("recursive-include plugins/{plugin} **.yml **.yaml")),
    );
    out.extend(
        [
            "recursive-include plugins/modules **.ps1 **.yml **.yaml **.license",
            "recursive-include plugins/module_utils **.ps1 **.psm1 **.cs **.license",
        ]
        .map(String::from),
    );
    out
}

/// `fnmatch.translate` as `distlib` changes it: `*` and `?` stop at a `/`. None for a class
/// holding a `.`, which `distlib` turns into something else than the class written.
fn glob(pattern: &str) -> Option<String> {
    let chars: Vec<char> = pattern.chars().collect();
    let literal = |c: char| regex::escape(c.encode_utf8(&mut [0; 4]));
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            '*' => {
                while chars.get(i) == Some(&'*') {
                    i += 1;
                }
                out.push_str("[^/]*");
            }
            '?' => out.push_str("[^/]"),
            '[' => {
                let mut end = i + usize::from(chars.get(i) == Some(&'!'));
                end += usize::from(chars.get(end) == Some(&']'));
                while end < chars.len() && chars[end] != ']' {
                    end += 1;
                }
                if end >= chars.len() {
                    out.push_str("\\[");
                    continue;
                }
                let mut body = &chars[i..end];
                i = end + 1;
                if body.contains(&'.') {
                    return None;
                }
                let negated = body.first() == Some(&'!');
                body = &body[usize::from(negated)..];
                let mut items = String::new();
                while let Some(&first) = body.first() {
                    if body.len() > 2 && body[1] == '-' {
                        // A range that runs backwards holds nothing.
                        if first <= body[2] {
                            items.push_str(&literal(first));
                            items.push('-');
                            items.push_str(&literal(body[2]));
                        }
                        body = &body[3..];
                    } else {
                        items.push_str(&literal(first));
                        body = &body[1..];
                    }
                }
                match (items.is_empty(), negated) {
                    (false, false) => out.extend(["[", &items, "]"]),
                    (false, true) => out.extend(["[^", &items, "]"]),
                    (true, false) => out.push_str("[^\\s\\S]"),
                    (true, true) => out.push('.'),
                }
            }
            other => out.push_str(&literal(other)),
        }
    }
    Some(out)
}

/// `Manifest`: the files under `base`, and those the directives have chosen so far.
struct Selection {
    /// The collection's directory with its closing `/`, escaped.
    base: String,
    /// The path of every file, as the patterns see it: absolute, with `/`.
    all: Vec<String>,
    chosen: BTreeSet<String>,
}

impl Selection {
    /// `process_directive`: one line of a `MANIFEST.in`.
    fn follow(&mut self, directive: &str) -> Result<(), Failure> {
        let refused = |why: String| Failure::error(format!("Invalid manifest directive: {why}"));
        let mut words: Vec<&str> = directive.split_whitespace().collect();
        let Some(&first) = words.first() else {
            return Err(refused("empty directive".into()));
        };
        // A lone word that is no action is a pattern to include.
        if words.len() == 1 && !ACTIONS.contains(&first) {
            words.insert(0, "include");
        }
        let (action, rest) = (words[0], &words[1..]);
        let translate = |pattern: &str| {
            glob(pattern).ok_or_else(|| {
                Failure::error(format!(
                    "volant galaxy does not support a '.' inside [] in a manifest directive: {directive}"
                ))
            })
        };
        let (include, prefix, patterns) = match action {
            "include" | "exclude" | "global-include" | "global-exclude" => {
                if rest.is_empty() {
                    return Err(refused(format!(
                        "'{action}' expects <pattern1> <pattern2> ..."
                    )));
                }
                let base = (!action.starts_with("global")).then(|| self.base.clone());
                (action.ends_with("include"), base.unwrap_or_default(), rest)
            }
            "recursive-include" | "recursive-exclude" => {
                let [dir, patterns @ ..] = rest else {
                    return Err(refused(format!(
                        "'{action}' expects <dir> <pattern1> <pattern2> ..."
                    )));
                };
                if patterns.is_empty() {
                    return Err(refused(format!(
                        "'{action}' expects <dir> <pattern1> <pattern2> ..."
                    )));
                }
                let prefix = format!("{}{}/.*", self.base, translate(dir)?);
                (action == "recursive-include", prefix, patterns)
            }
            "graft" | "prune" => {
                let [dir] = rest else {
                    return Err(refused(format!(
                        "'{action}' expects a single <dir_pattern>"
                    )));
                };
                let prefix = format!("{}{}/.*", self.base, translate(dir)?);
                (action == "graft", prefix, &[""][..])
            }
            other => return Err(refused(format!("unknown action '{other}'"))),
        };
        for pattern in patterns {
            let matching = Regex::new(&format!("(?s){prefix}{}\\z", translate(pattern)?))
                .map_err(|e| refused(e.to_string()))?;
            if include {
                let found = self.all.iter().filter(|p| matching.is_match(p));
                self.chosen.extend(found.cloned());
            } else {
                self.chosen.retain(|p| !matching.is_match(p));
            }
        }
        Ok(())
    }
}

/// `findall`: every file under `dir`, links to files included; links to directories are not
/// entered.
fn find(dir: &Path, shown: &str, out: &mut Vec<String>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let shown = format!("{shown}{}", entry.file_name().to_string_lossy());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            find(&path, &format!("{shown}/"), out)?;
        } else if kind.is_file() || (kind.is_symlink() && path.is_file()) {
            out.push(shown);
        }
    }
    Ok(())
}

/// The entries of `FILES.json`, sorted by name: the files chosen and the directories that hold
/// one. `.` is there twice when anything is chosen, as the reference writes it: once from its
/// empty manifest and once as the parent of the files.
pub(super) fn files(
    top: &Path,
    manifest: &Value,
    license_file: &str,
    collection: (&str, &str),
    verbose: u8,
) -> Result<Vec<Entry>, Failure> {
    let directives = directives(manifest, license_file, collection)?;
    if verbose >= 3 {
        println!("Manifest Directives:");
        for directive in &directives {
            println!("    {directive}");
        }
    }
    let io = |e: std::io::Error| Failure::error(e.to_string());
    let shown = top.to_string_lossy().replace('\\', "/");
    let shown = format!("{}/", shown.trim_end_matches('/'));
    let mut selection = Selection {
        base: regex::escape(&shown),
        all: Vec::new(),
        chosen: BTreeSet::new(),
    };
    find(top, &shown, &mut selection.all).map_err(io)?;
    for directive in &directives {
        selection.follow(directive)?;
    }
    let dir = |name: &str| Entry {
        name: name.into(),
        dir: true,
        sha256: None,
    };
    let mut out = vec![dir(".")];
    let mut dirs = BTreeSet::new();
    for path in &selection.chosen {
        let name = &path[shown.len()..];
        dirs.insert(".");
        dirs.extend(name.match_indices('/').map(|(at, _)| &name[..at]));
        let data = std::fs::read(top.join(name)).map_err(io)?;
        out.push(Entry {
            name: name.into(),
            dir: false,
            sha256: Some(format!("{:x}", Sha256::digest(&data))),
        });
    }
    out.extend(dirs.into_iter().map(dir));
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}
