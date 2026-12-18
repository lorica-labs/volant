// SPDX-License-Identifier: GPL-3.0-or-later
//! The `jsonfile` fact cache, in the bytes ansible-core 2.22.1 writes: one file per host named
//! `<dir>/<prefix>s1_<host>`, holding `{"__payload__": "<json>"}` as Python's `json.dumps` spells
//! it (`", "` and `": "` separators, ASCII only), written to a temporary file and renamed. Under
//! `persist_metadata = false` the file is `<dir>/<prefix><host>` and holds the plain facts.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use crate::value::{Map, Value, json};

use crate::bridge::Bridge;
use crate::config::Config;

mod python;
mod tags;
use python::PythonCache;
pub use tags::{split, tag};

/// The cache of one run.
#[derive(Debug, Clone)]
pub enum FactCache {
    Files(Files),
    Python(PythonCache),
}

/// The `jsonfile` cache: where the files live and how long they stay fresh.
#[derive(Debug, Clone)]
pub struct Files {
    dir: PathBuf,
    prefix: String,
    timeout: i64,
    /// `persist_metadata`: the tagged form under the schema's name, or the plain facts.
    metadata: bool,
}

/// The deepest JSON a cache entry may hold. `serde_json` stops at 128 levels unless told not to,
/// and the writer wraps each level of a `set_fact` value in a second object, so a value that the
/// YAML loader accepts is about twice as deep in the file. A file this deep is read with the
/// limit off, which is safe because the depth is counted first, without recursion.
const MAX_JSON_DEPTH: usize = 2 * crate::yaml::MAX_DEPTH + 8;

/// How deep `serde_json` reads before it stops, less a margin for the object around a payload.
const PLAIN_JSON_DEPTH: usize = 120;

/// The deepest nesting of brackets in the JSON `text`, counted without recursion.
fn json_depth(text: &str) -> usize {
    let (mut depth, mut deepest, mut in_string, mut escaped) = (0usize, 0usize, false, false);
    for byte in text.bytes() {
        match (in_string, byte) {
            (true, _) if escaped => escaped = false,
            (true, b'\\') => escaped = true,
            (true, b'"') => in_string = false,
            (false, b'"') => in_string = true,
            (false, b'[' | b'{') => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            (false, b']' | b'}') => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

/// Whether a `set_fact` value can be written to the file and read back.
pub fn fits(value: &Value) -> bool {
    let (mut deepest, mut stack) = (0, vec![(value, 1)]);
    while let Some((value, depth)) = stack.pop() {
        deepest = deepest.max(depth);
        match value {
            Value::Array(items) => stack.extend(items.iter().map(|v| (v, depth + 2))),
            Value::Object(map) => stack.extend(map.values().map(|v| (v, depth + 2))),
            _ => {}
        }
    }
    deepest < MAX_JSON_DEPTH
}

/// `text` as JSON, past the 128 levels `serde_json` allows by default.
fn parse_nested(text: &str) -> serde_json::Result<Value> {
    let mut de = serde_json::Deserializer::from_str(text);
    de.disable_recursion_limit();
    let mut values = de.into_iter::<Value>();
    match (values.next(), values.next()) {
        (Some(Ok(value)), None) => Ok(value),
        (Some(Err(e)), _) => Err(e),
        // Nothing, or more than one value: the plain parser words the error.
        _ => serde_json::from_str(text),
    }
}

/// What a read that found a broken file reports: a warning to print first, and the error that
/// stops the run.
#[derive(Debug)]
pub struct CacheFailure {
    pub warning: Option<String>,
    pub error: String,
}

/// `json.dumps` with its defaults: `", "` between items, `": "` after a key, and every character
/// outside printable ASCII written as `\uXXXX`.
fn dumps(value: &Value) -> String {
    fn quote(text: &str, out: &mut String) {
        out.push('"');
        for c in text.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\u{8}' => out.push_str("\\b"),
                '\u{c}' => out.push_str("\\f"),
                ' '..='~' => out.push(c),
                _ => {
                    let mut units = [0u16; 2];
                    for unit in c.encode_utf16(&mut units) {
                        let _ = write!(out, "\\u{unit:04x}");
                    }
                }
            }
        }
        out.push('"');
    }
    fn walk(value: &Value, out: &mut String) {
        match value {
            Value::String(text) => quote(text, out),
            Value::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    walk(item, out);
                }
                out.push(']');
            }
            Value::Object(map) => {
                out.push('{');
                for (i, (key, item)) in map.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    quote(key, out);
                    out.push_str(": ");
                    walk(item, out);
                }
                out.push('}');
            }
            scalar => out.push_str(&scalar.to_string()),
        }
    }
    let mut out = String::new();
    walk(value, &mut out);
    out
}

/// Python's wording of a JSON syntax error, for the cases it has words for.
fn python_json_error(err: &serde_json::Error) -> String {
    let at = err.column().saturating_sub(1);
    let text = err.to_string();
    if text.starts_with("expected value") || text.starts_with("EOF while parsing a value") {
        format!(
            "Expecting value: line {} column {} (char {at})",
            err.line().max(1),
            at + 1
        )
    } else {
        text
    }
}

impl FactCache {
    /// The cache the settings ask for, with the warnings the reference prints while it loads the
    /// plugin. `None` for `memory`, and for a `jsonfile` that cannot be set up: the run goes on
    /// without it, as the reference's does. A plugin of ansible-core's loads in [`FactCache::load`].
    pub fn open(config: &Config, bridge: &Arc<Bridge>) -> (Option<Self>, Vec<String>) {
        match config.fact_caching.as_str() {
            "memory" => (None, Vec::new()),
            "jsonfile" => {
                let (files, warnings) = Files::open(config);
                (files.map(Self::Files), warnings)
            }
            plugin => (
                Some(Self::Python(PythonCache::new(plugin, Arc::clone(bridge)))),
                Vec::new(),
            ),
        }
    }

    /// Loads a plugin of ansible-core's, once the playbook's plugin directories are known. The
    /// sentence it failed with is a warning in the reference, which then runs without a cache.
    ///
    /// # Errors
    /// Why the plugin did not load.
    pub fn load(&self) -> Result<(), String> {
        match self {
            Self::Files(_) => Ok(()),
            Self::Python(python) => python.load(),
        }
    }

    /// The facts cached for `host`, in the tagged form they are written in, or `None` when there are none or they are too old.
    pub fn read(&self, host: &str) -> Result<Option<Map<String, Value>>, CacheFailure> {
        match self {
            Self::Files(files) => files.read(host),
            Self::Python(python) => python.read(host),
        }
    }

    /// Writes `host`'s entry whole. `facts` is in the form the file holds, see [`tag`].
    pub fn write(&self, host: &str, facts: &Map<String, Value>) -> std::io::Result<()> {
        match self {
            Self::Files(files) => files.write(host, facts),
            Self::Python(python) => python.write(host, facts),
        }
    }

    /// Removes the entries of `hosts` and nothing else.
    pub fn flush<'a>(&self, hosts: impl IntoIterator<Item = &'a str>) -> std::io::Result<()> {
        match self {
            Self::Files(files) => files.flush(hosts),
            Self::Python(python) => python.flush(hosts),
        }
    }
}

impl Files {
    fn open(config: &Config) -> (Option<Self>, Vec<String>) {
        let Some(dir) = config
            .fact_caching_connection
            .as_ref()
            .map(|d| std::path::absolute(d).unwrap_or_else(|_| d.clone()))
        else {
            return (
                None,
                vec![
                    "Required config '_uri' for 'jsonfile' cache plugin not provided.".to_string(),
                ],
            );
        };
        if let Err(err) = std::fs::create_dir_all(&dir) {
            // Python names the first directory it could not make: the topmost missing one.
            let failed = dir
                .ancestors()
                .take_while(|p| !p.as_os_str().is_empty() && !p.exists())
                .last()
                .unwrap_or(&dir);
            let why = err.to_string();
            let why = why.split(" (os error").next().unwrap_or(&why);
            let code = err.raw_os_error().unwrap_or(0);
            return (
                None,
                vec![format!(
                    "Error in 'jsonfile' cache plugin while trying to create cache dir '{}': [Errno {code}] {why}: '{}'",
                    dir.display(),
                    failed.display()
                )],
            );
        }
        let cache = Self {
            dir,
            prefix: config.fact_caching_prefix.clone(),
            timeout: config.fact_caching_timeout,
            metadata: config.run.cache_metadata,
        };
        (Some(cache), Vec::new())
    }

    fn path(&self, host: &str) -> PathBuf {
        let schema = if self.metadata { "s1_" } else { "" };
        self.dir.join(format!("{}{schema}{host}", self.prefix))
    }

    /// Whether `file` was last written longer ago than the timeout. `0` never expires; a negative
    /// timeout always has, as in the reference.
    fn expired(&self, file: &Path) -> bool {
        if self.timeout == 0 {
            return false;
        }
        let Ok(modified) = std::fs::metadata(file).and_then(|m| m.modified()) else {
            return true;
        };
        let age = SystemTime::now()
            .duration_since(modified)
            .map_or(0.0, |d| d.as_secs_f64());
        #[expect(clippy::cast_precision_loss, reason = "a timeout in seconds")]
        let timeout = self.timeout as f64;
        age > timeout
    }

    /// The JSON text under `__payload__` in a file of the tagged form, or why there is none.
    fn payload(bytes: &[u8]) -> Result<Arc<String>, String> {
        match serde_json::from_slice::<Value>(bytes).map_err(|e| python_json_error(&e))? {
            Value::Object(mut m) => match Arc::make_mut(&mut m).swap_remove("__payload__") {
                Some(Value::String(payload)) => Ok(payload),
                _ => Err("'__payload__'".to_string()),
            },
            _ => Err("'__payload__'".to_string()),
        }
    }

    /// The facts cached for `host`, in the tagged form they are written in, or `None` when there are none or they are too old.
    /// A file that is not what the writer produces is erased and reported.
    pub fn read(&self, host: &str) -> Result<Option<Map<String, Value>>, CacheFailure> {
        let file = self.path(host);
        let Ok(bytes) = std::fs::read(&file) else {
            return Ok(None);
        };
        if self.expired(&file) {
            return Ok(None);
        }
        let outer = if self.metadata {
            Self::payload(&bytes)
        } else {
            Ok(Arc::new(String::from_utf8_lossy(&bytes).into_owned()))
        };
        let payload = match outer {
            Ok(payload) => payload,
            Err(why) => {
                let shown = file.display();
                let _ = std::fs::remove_file(&file);
                return Err(CacheFailure {
                    warning: Some(format!(
                        "error in 'jsonfile' cache plugin while trying to read {shown} : b'{why}'. Most likely a corrupt file, so erasing and failing."
                    )),
                    error: format!(
                        "The cache file {shown} was corrupt, or did not otherwise contain valid data. It has been removed, so you can re-run your command now."
                    ),
                });
            }
        };
        // The reference does not guard this step: a bad payload is its own crash.
        let depth = json_depth(&payload);
        if depth > MAX_JSON_DEPTH {
            eprintln!(
                "[WARNING]: The fact cache entry of {host} nests deeper than {MAX_JSON_DEPTH} levels and is ignored."
            );
            return Ok(None);
        }
        let parsed = if depth > PLAIN_JSON_DEPTH {
            parse_nested(&payload)
        } else {
            serde_json::from_str::<Value>(&payload)
        };
        match parsed {
            Ok(Value::Object(facts)) => Ok(Some(Arc::unwrap_or_clone(facts))),
            Ok(_) => Err(CacheFailure {
                warning: None,
                error: "Unexpected Exception, this is probably a bug: the cached facts are not a dictionary".to_string(),
            }),
            Err(e) => Err(CacheFailure {
                warning: None,
                error: format!(
                    "Unexpected Exception, this is probably a bug: {}",
                    python_json_error(&e)
                ),
            }),
        }
    }

    /// Writes `host`'s file whole: a temporary file in the directory, mode 0644, then a rename.
    /// `facts` is in the form the file holds, see [`tag`].
    pub fn write(&self, host: &str, facts: &Map<String, Value>) -> std::io::Result<()> {
        let facts = Value::from(facts.clone());
        let payload = dumps(&if self.metadata { facts } else { split(facts).0 });
        if json_depth(&payload) > MAX_JSON_DEPTH {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("the facts nest deeper than {MAX_JSON_DEPTH} levels"),
            ));
        }
        let body = if self.metadata {
            dumps(&json!({ "__payload__": payload }))
        } else {
            payload
        };
        let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
        tmp.write_all(body.as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            tmp.as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o644))?;
        }
        tmp.persist(self.path(host)).map_err(|e| e.error)?;
        Ok(())
    }

    /// Removes the entries of `hosts` and nothing else in the directory.
    pub fn flush<'a>(&self, hosts: impl IntoIterator<Item = &'a str>) -> std::io::Result<()> {
        for host in hosts {
            match std::fs::remove_file(self.path(host)) {
                // `::1`, one of the implicit names, is no file name on Windows: no entry either.
                Err(e)
                    if !matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidFilename
                    ) =>
                {
                    return Err(e);
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
