// SPDX-License-Identifier: GPL-3.0-or-later
//! What differs between a recorded run and its replay: by host, task by task, in five kinds
//! from the most serious, `inventory`, `flow`, `loop`, `args` and `judgment`.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use crate::value::{Map, Value, json};

use super::alike::{different_args, moved};
use super::recording::Recording;
use super::replay::Replay;
use super::watch::{Done, Watched};
use crate::stats::HostStats;

/// The kinds, most serious first.
pub(super) const KINDS: [&str; 5] = ["inventory", "flow", "loop", "args", "judgment"];

/// Statements that run no module, whose result lines the two engines do not share.
pub(super) const NOT_TASKS: [&str; 6] = [
    "ansible.builtin.include_tasks",
    "ansible.builtin.include_role",
    "ansible.builtin.meta",
    "include_tasks",
    "include_role",
    "meta",
];

/// The recap's columns, under the names the recording gives them.
const RECAP: [&str; 7] = [
    "ok",
    "changed",
    "unreachable",
    "failures",
    "skipped",
    "rescued",
    "ignored",
];

#[derive(Debug, PartialEq)]
pub(super) struct Divergence {
    pub(super) host: String,
    /// The task's `file:line`, or `inventory` and `recap` for those two.
    pub(super) path: String,
    pub(super) name: String,
    pub(super) kind: &'static str,
    pub(super) ansible: Value,
    pub(super) volant: Value,
}

#[derive(Debug, Default)]
pub(super) struct Report {
    pub(super) divergences: Vec<Divergence>,
    pub(super) compared: usize,
    /// The `file:line` of every task compared.
    pub(super) paths: std::collections::BTreeSet<String>,
    pub(super) hosts: usize,
    /// Tasks not compared, or compared on their status alone, by reason.
    pub(super) skipped: BTreeMap<String, usize>,
    /// Arguments not compared, by reason: per result line, or per argument for an unknown one.
    pub(super) unargued: BTreeMap<String, usize>,
    pub(super) truncated: bool,
    /// The directory the run was recorded in and the one it is replayed in: an argument holding
    /// a path under the first is compared as if it named the second.
    pub(super) moved: (String, String),
}

/// One task as one engine reported it on one host: its `file:line`, which time that path ran
/// on the host, and its result lines, one per loop item or a single one.
#[derive(Debug)]
struct Task {
    path: String,
    occurrence: usize,
    name: String,
    lines: Vec<Line>,
}

#[derive(Debug)]
struct Line {
    item: Option<usize>,
    status: String,
    result: Value,
}

/// Compares `recording` with what `replay` watched Volant do.
pub(super) fn compare(recording: &Recording, replay: &Replay) -> Report {
    let watched = replay
        .watched
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (recorded, inventory, recap) = recorded(recording);
    let mut report = Report {
        truncated: recording.truncated,
        moved: (
            recording.header.cwd.clone(),
            replay.root().to_string_lossy().into_owned(),
        ),
        ..Report::default()
    };
    if let Some(replayed) = &watched.inventory {
        compare_inventory(&inventory, replayed, &mut report);
    }
    let statements = statements(recording);
    let replayed = replayed(&watched.results, &statements);
    let mut hosts: Vec<&String> = recorded.keys().chain(replayed.keys()).collect();
    hosts.sort();
    hosts.dedup();
    report.hosts = hosts.len();
    for host in hosts {
        let ansible = recorded.get(host).map_or(&[][..], Vec::as_slice);
        let volant = replayed.get(host).map_or(&[][..], Vec::as_slice);
        if compare_host(host, ansible, volant, &watched, &mut report) {
            compare_recap(host, recap.get(host), watched.recap.get(host), &mut report);
        }
    }
    report
        .divergences
        .sort_by_key(|d| KINDS.iter().position(|k| *k == d.kind));
    report
}

/// The recorded tasks of each host, the recorded inventory and the recorded recap.
#[expect(
    clippy::type_complexity,
    reason = "the three things a recording says of its hosts"
)]
fn recorded(
    recording: &Recording,
) -> (
    BTreeMap<String, Vec<Task>>,
    Map<String, Value>,
    Map<String, Value>,
) {
    let cwd = Path::new(&recording.header.cwd);
    let mut tasks: HashMap<&str, (String, &str, &str)> = HashMap::new();
    let mut hosts: BTreeMap<String, Vec<Task>> = BTreeMap::new();
    let mut last: HashMap<&str, &str> = HashMap::new();
    let mut count: HashMap<(&str, String), usize> = HashMap::new();
    let (mut inventory, mut recap) = (Map::new(), Map::new());
    for event in &recording.events {
        let text = |key: &str| event.get(key).and_then(Value::as_str).unwrap_or_default();
        let object = |key: &str| event.get(key).and_then(Value::as_object).cloned();
        match text("event") {
            "task" => {
                let path = Path::new(text("path"));
                let path = path.strip_prefix(cwd).unwrap_or(path);
                let path = path.to_string_lossy().into_owned();
                tasks.insert(text("uuid"), (path, text("name"), text("action")));
            }
            "inventory" => inventory = object("hosts").unwrap_or_default(),
            "stats" => recap = object("hosts").unwrap_or_default(),
            "result" => {
                let (host, uuid) = (text("host"), text("task"));
                let Some((path, name, action)) = tasks.get(uuid) else {
                    continue;
                };
                let result = event.get("result").cloned().unwrap_or(Value::Null);
                let item = event
                    .get("item")
                    .and_then(Value::as_u64)
                    .map(|i| i as usize);
                let whole = item.is_none() && result.get("results").is_some();
                if NOT_TASKS.contains(action) || whole {
                    continue;
                }
                let list = hosts.entry(host.to_owned()).or_default();
                if last.insert(host, uuid) != Some(uuid) {
                    let n = count.entry((host, path.clone())).or_default();
                    list.push(Task {
                        path: path.clone(),
                        occurrence: *n,
                        name: (*name).to_owned(),
                        lines: Vec::new(),
                    });
                    *n += 1;
                }
                let line = Line {
                    item,
                    status: text("status").to_owned(),
                    result,
                };
                list.last_mut().expect("pushed above").lines.push(line);
            }
            _ => {}
        }
    }
    (hosts, inventory, recap)
}

/// The `file:line` of each statement the recording has that runs no module (an include, a `meta`),
/// whose result lines are left out on both sides.
fn statements(recording: &Recording) -> std::collections::HashSet<String> {
    let cwd = Path::new(&recording.header.cwd);
    recording
        .events
        .iter()
        .filter(|e| e["event"] == "task")
        .filter(|e| NOT_TASKS.contains(&e["action"].as_str().unwrap_or_default()))
        .filter_map(|e| e["path"].as_str())
        .map(|path| {
            let path = Path::new(path);
            path.strip_prefix(cwd)
                .unwrap_or(path)
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

/// Volant's tasks of each host, from the result lines it reported, in the same shape, the lines of
/// `statements` left out.
fn replayed(
    results: &[Done],
    statements: &std::collections::HashSet<String>,
) -> BTreeMap<String, Vec<Task>> {
    let mut hosts: BTreeMap<String, Vec<Task>> = BTreeMap::new();
    let mut last: HashMap<&str, usize> = HashMap::new();
    let mut count: HashMap<(&str, &str), usize> = HashMap::new();
    let mut items: HashMap<&str, usize> = HashMap::new();
    for done in results.iter().filter(|d| !statements.contains(&d.path)) {
        let host = done.host.as_str();
        let list = hosts.entry(done.host.clone()).or_default();
        // A loop's whole-task line, which follows its items' lines under the same step.
        let after_items = last.get(host) == Some(&done.step)
            && list
                .last()
                .is_some_and(|t| t.lines.iter().any(|l| l.item.is_some()));
        if !done.item && (after_items || done.result.contains_key("results")) {
            continue;
        }
        if last.insert(host, done.step) != Some(done.step) {
            let n = count.entry((host, &done.path)).or_default();
            list.push(Task {
                path: done.path.clone(),
                occurrence: *n,
                name: String::new(),
                lines: Vec::new(),
            });
            *n += 1;
            items.insert(host, 0);
        }
        let item = done.item.then(|| {
            let next = items.entry(host).or_default();
            *next += 1;
            *next - 1
        });
        let line = Line {
            item,
            status: done.status.to_owned(),
            result: Value::Object(done.result.clone()),
        };
        list.last_mut().expect("pushed above").lines.push(line);
    }
    hosts
}

fn compare_inventory(
    recorded: &Map<String, Value>,
    replayed: &BTreeMap<String, Vec<String>>,
    report: &mut Report,
) {
    let mut names: Vec<&String> = recorded.keys().chain(replayed.keys()).collect();
    names.sort();
    names.dedup();
    for host in names {
        let ansible = recorded.get(host).cloned().unwrap_or(Value::Null);
        let volant = replayed.get(host).map_or(Value::Null, |g| json!(g));
        if ansible != volant {
            report.divergences.push(Divergence {
                host: host.clone(),
                path: "inventory".to_owned(),
                name: "groups".to_owned(),
                kind: "inventory",
                ansible,
                volant,
            });
        }
    }
}

/// Compares one host's tasks in order. The first `flow` divergence ends the comparison of the
/// host, since everything after it is shifted; so does a host the recording has as unreachable,
/// which the replay made unreachable too. Returns whether the host was compared to its end.
fn compare_host(
    host: &str,
    ansible: &[Task],
    volant: &[Task],
    watched: &Watched,
    report: &mut Report,
) -> bool {
    let total = ansible.len().max(volant.len());
    for i in 0..total {
        let (Some(a), Some(v)) = (ansible.get(i), volant.get(i)) else {
            flow(
                host,
                &ansible[i.min(ansible.len())..],
                &volant[i.min(volant.len())..],
                report,
            );
            *report.skipped.entry("after_flow".into()).or_default() += total - i - 1;
            return false;
        };
        if (&a.path, a.occurrence) != (&v.path, v.occurrence) {
            flow(host, &ansible[i..], &volant[i..], report);
            *report.skipped.entry("after_flow".into()).or_default() += total - i - 1;
            return false;
        }
        report.compared += 1;
        report.paths.insert(a.path.clone());
        if a.lines.iter().any(|l| l.status == "unreachable") {
            return false;
        }
        compare_task(host, a, v, watched, report);
    }
    true
}

/// A task one engine ran where the other ran another one, or nothing: `ansible` and `volant`
/// are what each ran from there on. The divergence is Volant's task when the recording does not
/// have it further on, since Volant ran a task ansible-core did not run there; otherwise the
/// recorded task, which Volant left out.
fn flow(host: &str, ansible: &[Task], volant: &[Task], report: &mut Report) {
    let (a, v) = (ansible.first(), volant.first());
    let later = |task: &Task| {
        ansible
            .iter()
            .skip(1)
            .any(|t| (&t.path, t.occurrence) == (&task.path, task.occurrence))
    };
    let task = match (a, v) {
        (Some(_), Some(v)) if !later(v) => v,
        (None, Some(v)) => v,
        (Some(a), _) => a,
        (None, None) => return,
    };
    let name = a
        .filter(|a| std::ptr::eq(*a, task))
        .map(|a| a.name.clone())
        .unwrap_or_default();
    report.divergences.push(Divergence {
        host: host.to_owned(),
        path: task.path.clone(),
        name,
        kind: "flow",
        ansible: a.map_or(Value::Null, |a| json!(a.path)),
        volant: v.map_or(Value::Null, |v| json!(v.path)),
    });
}

fn compare_task(host: &str, a: &Task, v: &Task, watched: &Watched, report: &mut Report) {
    let mut found = Vec::new();
    if a.lines.len() == v.lines.len() {
        for (al, vl) in a.lines.iter().zip(&v.lines) {
            compare_line(host, a, al, vl, watched, report, &mut found);
        }
    } else {
        let items = |t: &Task| json!({"items": t.lines.len()});
        found.push(("loop", items(a), items(v)));
    }
    let censored = |l: &Line| l.result.get("censored") == Some(&Value::Bool(true));
    if a.lines.iter().all(censored) {
        *report.skipped.entry("no_log".into()).or_default() += 1;
    }
    report
        .divergences
        .extend(found.into_iter().map(|(kind, ansible, volant)| Divergence {
            host: host.to_owned(),
            path: a.path.clone(),
            name: a.name.clone(),
            kind,
            ansible,
            volant,
        }));
}

/// One result line of each engine: the loop item, the status, the condition that skipped it,
/// the attempts, then the arguments the module ran with.
fn compare_line(
    host: &str,
    task: &Task,
    a: &Line,
    v: &Line,
    watched: &Watched,
    report: &mut Report,
    found: &mut Vec<(&'static str, Value, Value)>,
) {
    let unknown = |v: Option<&Value>| v.and_then(crate::template::unknown::reason_in_json);
    if a.item.is_some() && a.result.get("item") != v.result.get("item") {
        if let Some(reason) = unknown(v.result.get("item")) {
            *report
                .skipped
                .entry(format!("unknown: {reason}"))
                .or_default() += 1;
            return;
        }
        let item = |l: &Line| json!({"item": l.result.get("item").cloned().unwrap_or(Value::Null)});
        found.push(("loop", item(a), item(v)));
        return;
    }
    let censored = a.result.get("censored") == Some(&Value::Bool(true));
    let (mut ansible, mut volant) = (Map::new(), Map::new());
    if a.status != v.status {
        ansible.insert("status".into(), json!(a.status));
        volant.insert("status".into(), json!(v.status));
    }
    for key in ["false_condition", "attempts"] {
        let (x, y) = (a.result.get(key), v.result.get(key));
        if !censored && x != y && unknown(y).is_none() {
            ansible.insert(key.into(), x.cloned().unwrap_or(Value::Null));
            volant.insert(key.into(), y.cloned().unwrap_or(Value::Null));
        }
    }
    if !ansible.is_empty() {
        found.push(("judgment", Value::Object(ansible), Value::Object(volant)));
    }
    let key = (
        host.to_owned(),
        task.path.clone(),
        task.occurrence,
        a.item.unwrap_or(0),
    );
    let module_args = a
        .result
        .pointer("/invocation/module_args")
        .and_then(Value::as_object);
    let reason = match (censored, module_args, watched.args.get(&key)) {
        (true, ..) => "no_log",
        (false, None, _) => "not_recorded",
        (false, Some(_), None) => "controller",
        (false, Some(recorded), Some(sent)) => {
            let (x, y, reasons) = different_args(&moved(recorded, &report.moved), sent);
            for reason in reasons {
                *report
                    .unargued
                    .entry(format!("unknown: {reason}"))
                    .or_default() += 1;
            }
            if !x.is_empty() {
                found.push(("args", Value::Object(x), Value::Object(y)));
            }
            return;
        }
    };
    *report.unargued.entry(reason.to_owned()).or_default() += 1;
}

/// The recap line, compared once the host's tasks all were.
fn compare_recap(
    host: &str,
    recorded: Option<&Value>,
    replayed: Option<&HostStats>,
    report: &mut Report,
) {
    let (Some(recorded), Some(s)) = (recorded, replayed) else {
        return;
    };
    let counts = [
        s.ok,
        s.changed,
        s.unreachable,
        s.failed,
        s.skipped,
        s.rescued,
        s.ignored,
    ];
    let volant: Map<String, Value> = RECAP
        .iter()
        .zip(counts)
        .map(|(k, n)| ((*k).to_owned(), json!(n)))
        .collect();
    if RECAP.iter().any(|k| recorded.get(k) != volant.get(*k)) {
        report.divergences.push(Divergence {
            host: host.to_owned(),
            path: "recap".to_owned(),
            name: String::new(),
            kind: "judgment",
            ansible: recorded.clone(),
            volant: Value::Object(volant),
        });
    }
}
