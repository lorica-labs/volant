// SPDX-License-Identifier: GPL-3.0-or-later
//! The configuration of dnf, read as plain INI, and the freshness of each repository's cached
//! metadata. Anything this file does not understand is a hand-back.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use super::super::runtime::Root;
use super::CACHE;

const CONF: &str = "/etc/dnf/dnf.conf";
const REPO_DIRS: [&str; 3] = [
    "/etc/yum.repos.d",
    "/etc/yum/repos.d",
    "/etc/distro.repos.d",
];
/// `metadata_expire` of a repository that sets none, in seconds.
const DEFAULT_EXPIRE: u64 = 172_800;
/// What the module needs to get from here to its own check of the metadata.
const MARGIN: Duration = Duration::from_secs(300);
/// Keys of `[main]` whose presence changes where dnf looks.
const MAIN_PRESENT: [&str; 5] = [
    "reposdir",
    "cachedir",
    "system_cachedir",
    "installroot",
    "cacheonly",
];
/// Keys of `[main]` that narrow the packages dnf sees, when not empty.
const MAIN_FILTERS: [&str; 3] = ["exclude", "excludepkgs", "includepkgs"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Expiry {
    Never,
    Seconds(u64),
}

/// `never` and `-1`, or digits with an optional `s`, `m`, `h` or `d`; nothing else.
pub(super) fn parse_expiry(text: &str) -> Option<Expiry> {
    if text == "never" || text == "-1" {
        return Some(Expiry::Never);
    }
    let (digits, unit) = match text.char_indices().last()? {
        (at, 's' | 'S') => (&text[..at], 1),
        (at, 'm' | 'M') => (&text[..at], 60),
        (at, 'h' | 'H') => (&text[..at], 3600),
        (at, 'd' | 'D') => (&text[..at], 86_400),
        _ => (text, 1),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits
        .parse::<u64>()
        .ok()?
        .checked_mul(unit)
        .map(Expiry::Seconds)
}

fn parse_bool(text: &str) -> Option<bool> {
    match text.to_ascii_lowercase().as_str() {
        "1" | "yes" | "true" | "on" => Some(true),
        "0" | "no" | "false" | "off" => Some(false),
        _ => None,
    }
}

struct Section {
    id: String,
    keys: Vec<(String, String)>,
}

/// `[section]`, `key = value`, comments, blank lines and continuation lines; any other line
/// is `None`, as is a key outside a section or an indented comment.
fn parse_ini(text: &str) -> Option<Vec<Section>> {
    let mut sections: Vec<Section> = Vec::new();
    for line in text.lines() {
        let body = line.trim();
        let indented = line.starts_with(char::is_whitespace);
        if body.is_empty() || (!indented && body.starts_with(['#', ';'])) {
            continue;
        }
        if indented {
            if body.starts_with(['#', ';']) {
                return None;
            }
            let value = &mut sections.last_mut()?.keys.last_mut()?.1;
            value.push(' ');
            value.push_str(body);
        } else if let Some(id) = body.strip_prefix('[') {
            let id = id.strip_suffix(']')?;
            if id.is_empty() || id.contains(['[', ']']) {
                return None;
            }
            sections.push(Section {
                id: id.to_string(),
                keys: Vec::new(),
            });
        } else {
            let (key, value) = body.split_once('=')?;
            let key = key.trim_end();
            if key.is_empty() || key.contains(char::is_whitespace) {
                return None;
            }
            sections
                .last_mut()?
                .keys
                .push((key.to_string(), value.trim().to_string()));
        }
    }
    Some(sections)
}

impl Section {
    /// The value of `key`, once: `Err` when it is written twice or in another case, which a
    /// reader of the file might take differently.
    fn get(&self, key: &str) -> Result<Option<&str>, String> {
        let mut found = None;
        for (name, value) in &self.keys {
            if name.eq_ignore_ascii_case(key) {
                if name != key || found.is_some() {
                    return Err(format!("{key} is written twice or in another case"));
                }
                found = Some(value.as_str());
            }
        }
        Ok(found)
    }
}

struct Repo {
    id: String,
    file: PathBuf,
    enabled: bool,
    expire: Expiry,
}

/// Reads a file of `root`, or `None` when it is missing.
fn read(root: &Root, path: &str) -> Result<Option<Vec<Section>>, String> {
    let text = match std::fs::read(root.path(path)) {
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| format!("{path} is not UTF-8"))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{path} cannot be read: {}", error.kind())),
    };
    parse_ini(&text)
        .map(Some)
        .ok_or_else(|| format!("{path} has a line the native does not read"))
}

/// The default `metadata_expire` of `dnf.conf`, once its `[main]` holds nothing that moves
/// the cache or filters packages.
fn main_expire(root: &Root) -> Result<Expiry, String> {
    let Some(sections) = read(root, CONF)? else {
        return Ok(Expiry::Seconds(DEFAULT_EXPIRE));
    };
    let mut expire = Expiry::Seconds(DEFAULT_EXPIRE);
    for section in &sections {
        if section.id != "main" {
            return Err(format!("{CONF} has a section other than main"));
        }
        for key in MAIN_PRESENT {
            if section
                .get(key)
                .map_err(|why| format!("{CONF}: {why}"))?
                .is_some()
            {
                return Err(format!("{CONF} sets {key}"));
            }
        }
        for key in MAIN_FILTERS {
            if section
                .get(key)
                .map_err(|why| format!("{CONF}: {why}"))?
                .is_some_and(|value| !value.is_empty())
            {
                return Err(format!("{CONF} sets {key}"));
            }
        }
        if let Some(value) = section
            .get("metadata_expire")
            .map_err(|why| format!("{CONF}: {why}"))?
        {
            expire = parse_expiry(value)
                .ok_or_else(|| format!("{CONF} has a metadata_expire the native does not read"))?;
        }
    }
    Ok(expire)
}

fn repos(root: &Root) -> Result<Vec<Repo>, String> {
    let main = main_expire(root)?;
    let mut found: Vec<Repo> = Vec::new();
    let mut seen = BTreeSet::new();
    for dir in REPO_DIRS {
        let entries = match std::fs::read_dir(root.path(dir)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("{dir} cannot be read: {}", error.kind())),
        };
        let mut names: Vec<String> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".repo"))
            .collect();
        names.sort();
        for name in names {
            let path = format!("{dir}/{name}");
            let sections = read(root, &path)?.unwrap_or_default();
            for section in sections {
                let fail = |why: String| format!("{path}: {why}");
                let id = &section.id;
                if id == "main"
                    || id.is_empty()
                    || !id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || "_.:-".contains(c))
                {
                    return Err(fail("a section is not a plain repository id".into()));
                }
                if !seen.insert(id.clone()) {
                    return Err(fail("a repository id is written twice".into()));
                }
                let enabled = match section.get("enabled").map_err(fail)? {
                    None => true,
                    Some(value) => parse_bool(value).ok_or_else(|| {
                        format!("{path}: enabled is not a value the native reads")
                    })?,
                };
                let expire = match section
                    .get("metadata_expire")
                    .map_err(|why| format!("{path}: {why}"))?
                {
                    None => main,
                    Some(value) => parse_expiry(value).ok_or_else(|| {
                        format!("{path}: metadata_expire is not a value the native reads")
                    })?,
                };
                found.push(Repo {
                    id: section.id,
                    file: root.path(&path),
                    enabled,
                    expire,
                });
            }
        }
    }
    Ok(found)
}

/// `<id>-` and then sixteen lowercase hexadecimal digits.
fn is_cache_of(name: &str, id: &str) -> bool {
    name.strip_prefix(id)
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|hash| {
            hash.len() == 16 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// Every enabled repository has one cache directory whose `primary.xml` file is newer than
/// the repository's `.repo` file and younger than `metadata_expire`, with a margin.
pub(super) fn check_fresh(root: &Root, cache: &[String], now: SystemTime) -> Result<(), String> {
    for repo in repos(root)?.into_iter().filter(|repo| repo.enabled) {
        let mut dirs = cache.iter().filter(|name| is_cache_of(name, &repo.id));
        let Some(dir) = dirs.next() else {
            return Err("an enabled repository has no cache directory".into());
        };
        if dirs.next().is_some() {
            return Err("an enabled repository has several cache directories".into());
        }
        let repodata = root.path(&format!("{CACHE}/{dir}/repodata"));
        let mut primary = std::fs::read_dir(&repodata)
            .map_err(|error| {
                format!(
                    "{CACHE} has a repodata that cannot be read: {}",
                    error.kind()
                )
            })?
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains("primary.xml"));
        let (Some(file), None) = (primary.next(), primary.next()) else {
            return Err("a repository's repodata has no primary.xml, or several".into());
        };
        let modified = |path: &PathBuf| {
            std::fs::metadata(path)
                .and_then(|meta| meta.modified())
                .map_err(|error| format!("a modification time cannot be read: {}", error.kind()))
        };
        let metadata = modified(&file.path())?;
        if modified(&repo.file)? > metadata {
            return Err("a .repo file is newer than the metadata of its repository".into());
        }
        if let Expiry::Seconds(seconds) = repo.expire {
            // A modification time in the future counts as fresh.
            let age = now.duration_since(metadata).unwrap_or_default();
            if age + MARGIN > Duration::from_secs(seconds) {
                return Err("the metadata of an enabled repository is not fresh".into());
            }
        }
    }
    Ok(())
}
