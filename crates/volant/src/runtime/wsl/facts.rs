// SPDX-License-Identifier: GPL-3.0-or-later
//! What a Windows run needs from the distribution before its first task, asked in one start of
//! `wsl.exe`: the runtimes directory, the distribution's name and, when the pinned runtime is
//! installed, its directory, the stats of its interpreter, of its record and of the ansible-core
//! it imports, and whether it imports one. Each start costs about 0.2 s.
//!
//! The answer is kept on the controller, and the next run starts from it without asking. A kept
//! answer is vouched for by the stats it holds, read again in the start that checks the union
//! cache's sources (`union_cache::entry`); a run that builds its union asks again before the
//! helper starts. A runtime changed or removed since is so noticed by the run that follows, and
//! the kept answer is dropped.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::value::{Value, json};

use crate::python::crossing::{STAT, Stat, stat_of};

/// The script the `facts` operation runs under the runtime's interpreter, with the interpreter's
/// path and the record's as its arguments: what `import ansible` gave (`None` when it failed),
/// then the stats of the two and of that file.
pub(super) fn script() -> String {
    format!(
        "{STAT}try:\n\
         \x20   import ansible\n\
         \x20   a = ansible.__file__ or ''\n\
         except Exception:\n\
         \x20   a = None\n\
         sys.stdout.write(json.dumps([a, stat(sys.argv[1:] + ([a] if a else []))]))\n"
    )
}

/// The kept answer's own version: an answer kept in another one is asked again.
const FORMAT: u64 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Facts {
    /// The runtime asked about.
    pub(crate) id: String,
    pub(crate) root: String,
    /// `WSL_DISTRO_NAME`.
    pub(crate) distro: Option<String>,
    pub(crate) runtime: Option<Runtime>,
}

/// The pinned runtime, installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Runtime {
    pub(crate) dir: String,
    /// The file `import ansible` read, empty for one without a file; `None` when it failed.
    pub(crate) ansible: Option<String>,
    /// The interpreter's, the record's, then the imported file's, when each is there.
    pub(crate) stats: Vec<Stat>,
}

impl Facts {
    /// The `facts` operation's answer.
    pub(crate) fn parse(id: &str, said: &str) -> Option<Facts> {
        let mut lines = said.lines();
        let root = lines.next()?.to_string();
        let distro = lines
            .next()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string);
        let runtime = match lines.next() {
            None => None,
            // An interpreter that failed said nothing: it imports no ansible-core.
            Some(dir) => {
                let answer: Value = lines
                    .next()
                    .map_or(Ok(Value::Null), serde_json::from_str)
                    .ok()?;
                let (ansible, stats) = match answer.as_array().map(Vec::as_slice) {
                    Some([ansible, stats]) => (ansible.as_str(), stats.as_array()?.as_slice()),
                    None if answer.is_null() => (None, &[][..]),
                    _ => return None,
                };
                Some(Runtime {
                    dir: dir.to_string(),
                    ansible: ansible.map(str::to_string),
                    stats: stats.iter().filter_map(stat_of).collect(),
                })
            }
        };
        Some(Facts {
            id: id.to_string(),
            root,
            distro,
            runtime,
        })
    }

    /// The runtime's interpreter, as the run names it.
    pub(crate) fn python(&self) -> Option<String> {
        let runtime = self.runtime.as_ref()?;
        Some(format!("{}/python/bin/python3", runtime.dir))
    }

    /// What was read of `path` when the facts were asked.
    pub(crate) fn stat(&self, path: &str) -> Option<&Stat> {
        self.runtime
            .as_ref()?
            .stats
            .iter()
            .find(|s| s.found == path)
    }
}

struct Held {
    facts: Result<Facts, String>,
    /// Asked by this run, or kept and vouched for by it.
    vouched: bool,
}

static HELD: Mutex<Option<Held>> = Mutex::new(None);

fn held() -> MutexGuard<'static, Option<Held>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The facts about the runtime `id`: this run's, else the ones kept by an earlier run, else asked.
pub(crate) fn facts(id: &str) -> Result<Facts, String> {
    if let Some(held) = held().as_ref().filter(|held| same_id(held, id)) {
        return held.facts.clone();
    }
    let (facts, vouched) = match kept(id) {
        Some(facts) => (Ok(facts), false),
        None => (ask(id), true),
    };
    *held() = Some(Held {
        facts: facts.clone(),
        vouched,
    });
    facts
}

fn same_id(held: &Held, id: &str) -> bool {
    held.facts.as_ref().map_or(true, |facts| facts.id == id)
}

/// [`facts`], asked again unless this run asked them or vouched for them.
pub(crate) fn fresh(id: &str) -> Result<Facts, String> {
    let facts = facts(id)?;
    if held().as_ref().is_some_and(|held| held.vouched) {
        return Ok(facts);
    }
    let facts = ask(id);
    *held() = Some(Held {
        facts: facts.clone(),
        vouched: true,
    });
    facts
}

/// The distribution's name, when this run holds the facts already: never asks.
pub(crate) fn held_distro() -> Option<String> {
    held().as_ref()?.facts.as_ref().ok()?.distro.clone()
}

/// The stats that vouch for facts kept by an earlier run and not yet vouched for: empty once
/// they are, or when they name no runtime.
pub(crate) fn unvouched() -> Vec<Stat> {
    match held().as_ref() {
        Some(Held {
            facts: Ok(facts),
            vouched: false,
        }) => facts
            .runtime
            .as_ref()
            .map(|runtime| runtime.stats.clone())
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Settles what [`unvouched`] returned against what was read again: the facts stand when every
/// file is as it was, and are dropped otherwise, here and on the controller. Says whether they
/// stood.
pub(crate) fn vouch(kept: &[Stat], now: &[Option<Stat>]) -> bool {
    let stood = same(kept, now);
    if !stood {
        forget();
    } else if let Some(held) = held().as_mut() {
        held.vouched = true;
    }
    stood
}

/// Whether every file is still there with the size and mtime it had.
fn same(kept: &[Stat], now: &[Option<Stat>]) -> bool {
    kept.len() == now.len()
        && kept.iter().zip(now).all(|(kept, now)| {
            now.as_ref()
                .is_some_and(|now| now.len == kept.len && now.mtime_ns == kept.mtime_ns)
        })
}

/// Holds `facts` as this run's, `vouched` or kept by an earlier run.
#[cfg(all(test, windows))]
pub(crate) fn hold(facts: Facts, vouched: bool) {
    *held() = Some(Held {
        facts: Ok(facts),
        vouched,
    });
}

/// Drops the facts, here and on the controller: the next need asks again.
pub(crate) fn forget() {
    *held() = None;
    if let Some(file) = file() {
        let _ = std::fs::remove_file(file);
    }
}

/// Where the facts are kept: in the controller's cache, on Windows only, which alone asks them
/// through `wsl.exe`.
fn file() -> Option<PathBuf> {
    cfg!(windows)
        .then(crate::dirs::cache_root)
        .flatten()
        .map(|root| root.join("wsl-runtime.json"))
}

/// Who the facts are kept for: the runtime and the distribution the run names.
fn owner(id: &str) -> Value {
    json!({"format": FORMAT, "id": id, "distro": crate::wsl::distro()})
}

fn kept(id: &str) -> Option<Facts> {
    let text = std::fs::read_to_string(file()?).ok()?;
    let kept: Value = serde_json::from_str(&text).ok()?;
    if kept["for"] != owner(id) {
        return None;
    }
    Facts::parse(id, kept["said"].as_str()?)
}

fn ask(id: &str) -> Result<Facts, String> {
    let said = super::run("facts", &[id, &script()])?;
    let facts = Facts::parse(id, &said)
        .ok_or_else(|| format!("the runtime script answered what is not facts: {said:?}"))?;
    // A runtime whose files could not be read is not kept: nothing would vouch for it.
    let readable = facts
        .runtime
        .as_ref()
        .is_none_or(|runtime| !runtime.stats.is_empty());
    if readable
        && let Some(file) = file()
        && let Some(dir) = file.parent()
        && crate::agent::embedded::create_private(dir).is_ok()
    {
        let kept = json!({"for": owner(id), "said": said});
        let _ = crate::union_cache::write_new(dir, "wsl-runtime.json", kept.to_string().as_bytes());
    }
    Ok(facts)
}

#[cfg(test)]
mod tests;
