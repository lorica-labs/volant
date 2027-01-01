// SPDX-License-Identifier: GPL-3.0-or-later
//! The dependency resolver of `collection install`: one version per collection, each meeting
//! every range asked of it and, since ansible-galaxy 2.21, the `requires_ansible` of its
//! metadata, the highest first, backtracking on a conflict. ansible-galaxy runs `resolvelib` over
//! `CollectionDependencyProvider` (`dependency_resolution/providers.py`, `reporters.py`); this
//! follows its choices on the cases measured, not its internals.

use std::collections::{HashMap, HashSet};

use super::Failure;
use super::requirements::is_collection_name;
use super::version::{Version, is_pin, is_pre_release, meets};

/// What the resolver asks of the servers or of the tarballs at hand.
pub trait Index {
    /// Every version of a collection, in any order.
    fn versions(&mut self, fqcn: &str) -> Result<Vec<String>, Failure>;
    /// What a version depends on: `namespace.name` and a range.
    fn dependencies(&mut self, fqcn: &str, version: &str)
    -> Result<Vec<(String, String)>, Failure>;
    /// The `requires_ansible` of a version's metadata, `None` when it has none.
    fn requires_ansible(&mut self, _fqcn: &str, _version: &str) -> Result<Option<String>, Failure> {
        Ok(None)
    }
}

/// A range asked of a collection, by the command line or by a pinned collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub fqcn: String,
    pub range: String,
    /// The collection and version that asked, `None` for a direct request.
    pub parent: Option<(String, String)>,
}

impl Request {
    pub fn direct(fqcn: &str, range: &str) -> Self {
        Self {
            fqcn: fqcn.into(),
            range: range.into(),
            parent: None,
        }
    }

    fn line(&self) -> String {
        let from = match &self.parent {
            None => "direct request".to_string(),
            Some((fqcn, version)) => format!("dependency of {fqcn}:{version}"),
        };
        format!("* {}:{} ({from})", self.fqcn, self.range)
    }
}

/// What changes the candidates.
#[derive(Debug, Default, Clone)]
pub struct Options {
    /// `--pre`.
    pub pre: bool,
    /// `--upgrade`.
    pub upgrade: bool,
    /// `--no-deps`.
    pub no_deps: bool,
    /// Installed collections, `namespace.name` and version, taken first when they fit.
    pub preferred: Vec<(String, String)>,
    /// Whether a version must support this release (`COLLECTIONS_ON_ANSIBLE_VERSION_MISMATCH`
    /// other than `ignore`): one whose `requires_ansible` excludes it is rejected, and one with
    /// none is taken with a warning.
    pub requires_ansible: bool,
}

/// The pins, in the order the collections were first asked for.
pub type Resolution = Vec<(String, String)>;

#[derive(Clone, Default)]
struct State {
    order: Vec<String>,
    criteria: HashMap<String, Vec<Request>>,
    pins: HashMap<String, String>,
    /// The versions that met every request of a collection when its last request came.
    candidates: HashMap<String, Vec<String>>,
}

impl State {
    /// Refuses a name that is not `namespace.name` here, where the ones an archive or a server
    /// gives all pass: the name becomes a path that an install empties first.
    fn ask(&mut self, request: Request) -> Result<(), Failure> {
        if !is_collection_name(&request.fqcn) {
            return Err(Failure::error(format!(
                "Invalid collection name '{}', name must be in the format <namespace>.<collection>. \nPlease make sure namespace and collection name contains characters from [a-zA-Z0-9_] only.",
                request.fqcn
            )));
        }
        if !self.criteria.contains_key(&request.fqcn) {
            self.order.push(request.fqcn.clone());
        }
        self.criteria
            .entry(request.fqcn.clone())
            .or_default()
            .push(request);
        Ok(())
    }
}

struct Resolver<'a> {
    index: &'a mut dyn Index,
    options: &'a Options,
    rejections: HashMap<String, usize>,
    /// The lines naming the requests of the last collection that could not be met.
    conflict: Vec<String>,
    /// Whether that conflict is a `requires_ansible` this release does not meet.
    unsupported: bool,
    /// The versions already warned about for having no `requires_ansible`.
    warned: HashSet<String>,
}

/// Resolves `requests`, printing what ansible-galaxy prints while it backtracks.
pub fn resolve(
    requests: &[Request],
    index: &mut dyn Index,
    options: &Options,
) -> Result<Resolution, Failure> {
    let mut state = State::default();
    let mut resolver = Resolver {
        index,
        options,
        rejections: HashMap::new(),
        conflict: Vec::new(),
        unsupported: false,
        warned: HashSet::new(),
    };
    // Each request asks the index again, as `resolvelib` calls `find_matches` for each: the
    // servers see the same requests.
    for request in requests {
        state.ask(request.clone())?;
        let asked = state.criteria[&request.fqcn].clone();
        let found = resolver.matches(&request.fqcn, &asked)?;
        if found.is_empty() {
            return Err(impossible(&lines(&asked), false));
        }
        state.candidates.insert(request.fqcn.clone(), found);
    }
    match resolver.solve(state)? {
        Some(done) => Ok(done
            .order
            .iter()
            .map(|fqcn| (fqcn.clone(), done.pins[fqcn].clone()))
            .collect()),
        None => Err(impossible(&resolver.conflict, resolver.unsupported)),
    }
}

impl Resolver<'_> {
    fn solve(&mut self, state: State) -> Result<Option<State>, Failure> {
        let Some(fqcn) = state
            .order
            .iter()
            .find(|f| !state.pins.contains_key(*f))
            .cloned()
        else {
            return Ok(Some(state));
        };
        let candidates = state.candidates.get(&fqcn).cloned().unwrap_or_default();
        for version in candidates {
            let mut next = state.clone();
            next.pins.insert(fqcn.clone(), version.clone());
            let dependencies = if self.options.no_deps {
                Vec::new()
            } else {
                self.index.dependencies(&fqcn, &version)?
            };
            if self.options.requires_ansible && !self.supported(&next, &fqcn, &version)? {
                self.reject(&fqcn);
                continue;
            }
            let mut conflicted = None;
            for (dependency, range) in dependencies {
                next.ask(Request {
                    fqcn: dependency.clone(),
                    range,
                    parent: Some((fqcn.clone(), version.clone())),
                })?;
                let asked = next.criteria[&dependency].clone();
                let found = self.matches(&dependency, &asked)?;
                let met = !found.is_empty()
                    && next
                        .pins
                        .get(&dependency)
                        .is_none_or(|pinned| asked.iter().all(|r| meets(pinned, &r.range)));
                next.candidates.insert(dependency.clone(), found);
                if !met {
                    conflicted = Some(asked);
                    break;
                }
            }
            if let Some(asked) = conflicted {
                self.conflict = lines(&asked);
                self.unsupported = false;
                self.reject(&fqcn);
                continue;
            }
            if let Some(done) = self.solve(next)? {
                return Ok(Some(done));
            }
        }
        Ok(None)
    }

    /// Whether the pinned `fqcn` `version` supports this release (`AnsibleRequirement`). One
    /// without `requires_ansible` does, with a warning, once.
    fn supported(&mut self, state: &State, fqcn: &str, version: &str) -> Result<bool, Failure> {
        let shown = format!("{fqcn}:{version}");
        let Some(spec) = self.index.requires_ansible(fqcn, version)? else {
            if self.warned.insert(shown.clone()) {
                eprintln!("[WARNING]: {shown} does not have requires_ansible metadata.");
            }
            return Ok(true);
        };
        let compact = spec.replace(' ', "");
        let release = crate::vars::ansible_version();
        let release = release["full"].as_str().unwrap_or_default();
        if compact.is_empty() || compact.contains('~') || meets(release, &compact) {
            return Ok(true);
        }
        let parents: Vec<String> = state.criteria[fqcn]
            .iter()
            .filter_map(|r| r.parent.as_ref())
            .map(|(f, v)| format!("{f}:{v}"))
            .collect();
        let origin = if parents.is_empty() {
            "direct request".to_string()
        } else {
            format!("dependency of {}", parents.join(", "))
        };
        self.conflict = vec![format!("* {shown} ({origin}) requires ansible-core {spec}")];
        self.unsupported = true;
        Ok(false)
    }

    /// The versions of `fqcn` that meet every request, highest first: an installed one alone
    /// when it fits and `--upgrade` is not given, as the reference takes it without asking a
    /// server.
    fn matches(&mut self, fqcn: &str, asked: &[Request]) -> Result<Vec<String>, Failure> {
        let fits = |version: &str| asked.iter().all(|r| meets(version, &r.range));
        let installed: Vec<String> = self
            .options
            .preferred
            .iter()
            .filter(|(f, v)| f == fqcn && fits(v))
            .map(|(_, v)| v.clone())
            .collect();
        if !installed.is_empty() && !self.options.upgrade {
            return Ok(installed);
        }
        let all = self.index.versions(fqcn)?;
        let releases_exist = all.iter().any(|v| !is_pre_release(v));
        let pinned: Vec<&str> = asked
            .iter()
            .filter(|r| is_pin(&r.range))
            .map(|r| r.range.trim_start_matches('=').trim())
            .collect();
        let mut found: Vec<&String> = all
            .iter()
            .filter(|v| fits(v))
            .filter(|v| {
                !(is_pre_release(v)
                    && releases_exist
                    && !self.options.pre
                    && !pinned.contains(&v.as_str()))
            })
            .collect();
        found.sort_by(|a, b| {
            Version::parse(b)
                .zip(Version::parse(a))
                .map_or(std::cmp::Ordering::Equal, |(b, a)| b.cmp(&a))
        });
        // Under `--upgrade`, an installed version still comes first when nothing newer matches.
        let newest = found.first().and_then(|v| Version::parse(v));
        let mut out: Vec<String> = installed
            .into_iter()
            .filter(|v| {
                newest
                    .as_ref()
                    .is_none_or(|n| Version::parse(v).is_some_and(|v| &v >= n))
            })
            .collect();
        out.extend(found.into_iter().cloned());
        Ok(out)
    }

    /// Counts a rejected candidate and prints the reference's line at its counts.
    fn reject(&mut self, fqcn: &str) {
        let count = self.rejections.entry(fqcn.to_string()).or_default();
        *count += 1;
        match *count {
            1 | 8 => println!(
                "ansible-galaxy is looking at multiple versions of {fqcn} to determine which version is compatible with other requirements. This could take a while."
            ),
            13 => println!(
                "This is taking longer than usual. You might need to provide the dependency resolver with stricter constraints to reduce runtime. If you want to abort this run, press Ctrl + C."
            ),
            _ => {}
        }
    }
}

fn lines(asked: &[Request]) -> Vec<String> {
    asked.iter().map(Request::line).collect()
}

/// The reference's error when no resolution exists. Its message ends with a dump of Python
/// objects after the hint, which is not reproduced; a `requires_ansible` conflict has none.
fn impossible(lines: &[String], unsupported: bool) -> Failure {
    let hint = if unsupported {
        "\nHint: To disregard whether the collection supports the current version of ansible-core, configure COLLECTIONS_ON_ANSIBLE_VERSION_MISMATCH as \"ignore\"."
    } else {
        ""
    };
    Failure::error(format!(
        "Failed to resolve the requested dependencies map. Could not satisfy the following requirements:\n{}{hint}\nHint: Pre-releases hosted on Galaxy or Automation Hub are not installed by default unless a specific version is requested. To enable pre-releases globally, use --pre.",
        lines.join("\n")
    ))
}
