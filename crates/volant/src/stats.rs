// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-host counters for the play recap and the process exit code, as ansible-playbook counts them.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::value::{Map, Value};

/// How one task went on one host, from the renderer's point of view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    Changed,
    Skipped,
    Failed,
    /// Failed, and a `rescue` around it takes the failure. It shows exactly like `Failed` -
    /// measured on ansible-core 2.19.12, the rescued task still prints `fatal: [h]: FAILED!` -
    /// and counts in the recap's own `rescued` column instead of `failed`. It is not the host
    /// leaving the play: the rescue runs, and the play goes on for it.
    Rescued,
    /// Failed, but the task had `ignore_errors`.
    Ignored,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct HostStats {
    pub ok: u32,
    pub changed: u32,
    pub unreachable: u32,
    pub failed: u32,
    pub skipped: u32,
    pub rescued: u32,
    pub ignored: u32,
}

#[derive(Debug, Default)]
pub struct Stats {
    hosts: BTreeMap<String, HostStats>,
    /// Hosts the run failed without their ever reporting a task. Measured on ansible-core
    /// 2.19.12: a `run_once` task that fails takes every other host of the play out of it, and
    /// those hosts have **no recap line at all** - they ran nothing, so there is nothing to
    /// count - while the run still exits 2. A counter would have printed a line the reference
    /// does not, so the exit code reads this set and the recap does not.
    unreported: std::collections::BTreeSet<String>,
    /// The hosts whose failures and unreachability still count for the exit code. The recap keeps
    /// every count; `meta: clear_host_errors` takes a host out of these two sets and leaves its
    /// recap line as it was. Measured on ansible-core 2.19.12: `failed=1` in the recap and exit 0.
    failing: std::collections::BTreeSet<String>,
    dark: std::collections::BTreeSet<String>,
    /// Under `volant shadow replay`, the replay every result line is also shown to.
    pub(crate) replay: Option<Arc<crate::shadow::replay::Replay>>,
}

/// A replay reads the recap the run ends with, which is this one's when it is dropped.
impl Drop for Stats {
    fn drop(&mut self) {
        if let Some(replay) = self.replay.take() {
            replay.saw_recap(self);
        }
    }
}

/// The key of a failed result a `rescue` takes all the same: it counts as failed in the recap,
/// and the host does not fail the run. Dropped with the other `_volant_` keys.
pub const RESCUED: &str = "_volant_rescued";

impl Stats {
    /// `changed` is the result's own flag: an ignored failure still counts as changed when the
    /// module reported one, on top of counting as ignored. A hard failure never counts as
    /// changed, whatever the result says: the host stopped there.
    ///
    /// A failure counts for the exit code at once. A result whose line is shown later than it
    /// was read uses [`Stats::tally`] and [`Stats::fail`] apart, see there.
    pub fn record(&mut self, host: &str, outcome: Outcome, changed: bool) {
        self.tally(host, outcome, changed);
        if outcome == Outcome::Failed {
            self.fail(host);
        }
    }

    /// Adds one result to the recap's columns and to nothing else.
    ///
    /// The coordinator shows the line of a result when its host's turn comes, which can be after
    /// a `meta: clear_host_errors` it read first. Counting the exit code here would put the
    /// forgiven host back among the failing ones, so [`Stats::fail`] does it, on arrival.
    pub fn tally(&mut self, host: &str, outcome: Outcome, changed: bool) {
        let h = self.hosts.entry(host.to_string()).or_default();
        match outcome {
            Outcome::Skipped => h.skipped += 1,
            Outcome::Failed => h.failed += 1,
            // Counted in its own column and nowhere else. Measured on ansible-core 2.19.12: a
            // failure a rescue takes reads `failed=0 rescued=1`, and it does not count as `ok`
            // either, however the play ends for that host.
            Outcome::Rescued => h.rescued += 1,
            Outcome::Ok | Outcome::Changed | Outcome::Ignored => {
                h.ok += 1;
                if changed {
                    h.changed += 1;
                }
                if outcome == Outcome::Ignored {
                    h.ignored += 1;
                }
            }
        }
    }

    /// The host failed a task: the exit code says 2 until a clear forgives it.
    pub fn fail(&mut self, host: &str) {
        self.failing.insert(host.to_string());
    }

    /// A host that failed with nothing to show for it. See [`Stats::unreported`].
    pub fn failed_unreported(&mut self, host: &str) {
        self.unreported.insert(host.to_string());
    }

    pub fn unreachable(&mut self, host: &str) {
        self.hosts.entry(host.to_string()).or_default().unreachable += 1;
        self.dark.insert(host.to_string());
    }

    /// `meta: clear_host_errors` for `host`: its failures stop counting for the exit code, and so
    /// does its unreachability unless `keep_dark` says the reference still holds the host
    /// unreachable - one that went unreachable in an earlier play stays so for every play after
    /// it, measured, and the exit code says 4 whatever a later play cleared.
    pub fn clear_errors(&mut self, host: &str, keep_dark: bool) {
        self.failing.remove(host);
        self.unreported.remove(host);
        if !keep_dark {
            self.dark.remove(host);
        }
    }

    #[cfg(test)]
    pub fn host(&self, name: &str) -> HostStats {
        self.hosts.get(name).copied().unwrap_or_default()
    }

    /// The hosts that failed or went unreachable, sorted: what a `.retry` file lists.
    pub fn retry_hosts(&self) -> Vec<&str> {
        let all = self
            .failing
            .iter()
            .chain(&self.dark)
            .chain(&self.unreported);
        let mut names: Vec<&str> = all.map(String::as_str).collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    pub fn hosts(&self) -> impl Iterator<Item = (&str, &HostStats)> {
        self.hosts.iter().map(|(n, s)| (n.as_str(), s))
    }
}

/// What `set_stats` collected: one map per host that asked for `per_host`, and one for the run.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct CustomStats {
    hosts: BTreeMap<String, Map<String, Value>>,
    run: Map<String, Value>,
}

impl CustomStats {
    /// One `set_stats` result's `ansible_stats` for `host`: `data` under the host's own name when
    /// `per_host`, under the run's otherwise, summed with what is there when `aggregate` and
    /// replacing it when not. A malformed `ansible_stats` adds nothing.
    pub fn record(&mut self, host: &str, stats: &Value) {
        let Some(data) = stats.get("data").and_then(Value::as_object) else {
            return;
        };
        let flag = |name: &str| stats.get(name).and_then(Value::as_bool).unwrap_or(false);
        let (per_host, aggregate) = (flag("per_host"), flag("aggregate"));
        let into = if per_host {
            self.hosts.entry(host.to_string()).or_default()
        } else {
            &mut self.run
        };
        for (key, value) in data {
            match into.get_mut(key) {
                Some(held) if aggregate => {
                    if let Some(sum) = aggregated(held, value) {
                        *held = sum;
                    }
                }
                _ => {
                    into.insert(key.clone(), value.clone());
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.hosts.is_empty() && self.run.is_empty()
    }

    /// The hosts that asked for `per_host`, sorted.
    pub fn hosts(&self) -> &BTreeMap<String, Map<String, Value>> {
        &self.hosts
    }

    /// The data kept for the run as a whole.
    pub fn run(&self) -> &Map<String, Value> {
        &self.run
    }
}

/// `held + new` as `AggregateStats.update_custom_stats` adds them: a value of another type than
/// the one held is ignored (`None`), mappings merge deeply, lists and strings join, numbers add.
/// A boolean counts as the integer it is in Python, so `true` four times reads 4.
fn aggregated(held: &Value, new: &Value) -> Option<Value> {
    match (held, new) {
        (Value::Object(a), Value::Object(b)) => {
            let mut merged = a.clone();
            for (key, value) in b.iter() {
                let next = match merged.get(key) {
                    Some(Value::Object(_)) if value.is_object() => aggregated(&merged[key], value),
                    _ => Some(value.clone()),
                };
                Arc::make_mut(&mut merged).insert(key.clone(), next?);
            }
            Some(Value::Object(merged))
        }
        (Value::Array(a), Value::Array(b)) => {
            Some(Value::from([a.as_slice(), b.as_slice()].concat()))
        }
        (Value::String(a), Value::String(b)) => Some(Value::from(format!("{a}{b}"))),
        (Value::Bool(a), Value::Bool(b)) => Some(Value::from(i64::from(*a) + i64::from(*b))),
        // `isinstance(what, type(held))`: an integer or a boolean may join an integer.
        (Value::Number(a), Value::Number(b)) if a.is_f64() && b.is_f64() => {
            Some(Value::from(a.as_f64()? + b.as_f64()?))
        }
        (Value::Number(a), Value::Number(b)) if !a.is_f64() && !b.is_f64() => {
            Some(Value::from(a.as_i64()?.checked_add(b.as_i64()?)?))
        }
        (Value::Number(a), Value::Bool(b)) if !a.is_f64() => {
            Some(Value::from(a.as_i64()?.checked_add(i64::from(*b))?))
        }
        _ => None,
    }
}

/// A refusal that stops a run before any recap, carrying the exit status the reference gives
/// it. Everything the reference refuses at that level does *not* exit 1: a playbook it cannot
/// read or make sense of exits 4, and a setting it will not accept exits 2. The code travels
/// with the error rather than being decided where it is printed, because the same `?` in the
/// run carries all three.
#[derive(Debug)]
pub struct Refusal {
    pub code: i32,
    pub message: String,
    /// Printed as `[ERROR]: message` alone, without the context chain of files and items in
    /// front of it.
    pub plain: bool,
    /// Set for a module no installed collection holds: the run prints the reference's warning
    /// and error block for it instead of `message`.
    pub unresolved: Option<crate::preflight::Unresolved>,
    /// The sentence and the place a `plain` message was written from, for a dynamic include,
    /// which reports them apart.
    pub(crate) located: Option<crate::playbook::Located>,
}

impl Refusal {
    /// Wraps an error so the run exits with `code` instead of 1. The message is flattened here
    /// because it is only ever printed: `{:#}` on an `anyhow::Error` keeps its whole context
    /// chain, which is the text the operator already reads today.
    pub fn at(code: i32, err: impl std::fmt::Display) -> anyhow::Error {
        anyhow::Error::new(Refusal {
            code,
            message: format!("{err}"),
            plain: false,
            unresolved: None,
            located: None,
        })
    }

    /// A refusal for a module nothing answers to, printed as the reference prints it.
    pub fn unresolved(
        code: i32,
        message: String,
        unresolved: crate::preflight::Unresolved,
    ) -> anyhow::Error {
        anyhow::Error::new(Refusal {
            code,
            message,
            plain: false,
            unresolved: Some(unresolved),
            located: None,
        })
    }

    /// [`Refusal::plain`] for a sentence at a place in a file.
    pub(crate) fn located(code: i32, located: crate::playbook::Located) -> anyhow::Error {
        anyhow::Error::new(Refusal {
            code,
            message: located.text(),
            plain: true,
            unresolved: None,
            located: Some(located),
        })
    }

    /// An error that stops the run at `code` and is printed as `[ERROR]: message`.
    pub fn plain(code: i32, message: String) -> anyhow::Error {
        anyhow::Error::new(Refusal {
            code,
            message,
            plain: true,
            unresolved: None,
            located: None,
        })
    }

    /// Prints a run's error on stderr the way the reference does: a refusal as it words it, a
    /// load error at its place, and anything else behind `[ERROR]:` with its context chain.
    pub fn show_error(err: &anyhow::Error) {
        match err.downcast_ref::<Self>() {
            Some(r) if r.plain || r.unresolved.is_some() => r.show(),
            _ => {
                if let Some(located) = err.downcast_ref::<crate::playbook::Located>() {
                    say(&format!("[ERROR]: {}\n", located.text()));
                } else {
                    // ansible-core 2.19 prints every error that stops a run behind `[ERROR]:`,
                    // and a message of several lines ends with a blank line.
                    let text = format!("{err:#}");
                    let end = if text.contains('\n') { "\n" } else { "" };
                    say(&format!("[ERROR]: {text}{end}\n"));
                }
            }
        }
    }

    /// Prints this refusal on stderr the way the reference does: `[ERROR]: message`, behind its
    /// warning for a module no collection holds.
    pub fn show(&self) {
        match &self.unresolved {
            Some(u) => {
                let (warning, error) = u.report();
                if let Some(warning) = warning {
                    say(&format!("[WARNING]: {warning}\n"));
                }
                say(&format!("[ERROR]: {error}\n"));
            }
            // A stop the run already said on standard output, the debugger's `quit`.
            None if self.message.is_empty() => {}
            None => say(&format!("[ERROR]: {}\n", self.message)),
        }
    }

    /// Gives `err` this code unless it already carries one of its own, so a blanket code for a
    /// whole family of refusals cannot bury the one a member of it measured for itself.
    pub fn or(code: i32, err: anyhow::Error) -> anyhow::Error {
        if err
            .chain()
            .any(<dyn std::error::Error + 'static>::is::<Refusal>)
        {
            err
        } else if let Some(located) = err.downcast_ref::<crate::playbook::Located>() {
            Refusal::plain(code, located.text())
        } else {
            Refusal::at(code, format!("{err:#}"))
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refusal {}

/// The exit status an error out of a run gives the process: whatever refusal it carries, or 1.
pub fn error_code(err: &anyhow::Error) -> i32 {
    err.chain()
        .find_map(|e| e.downcast_ref::<Refusal>())
        .map_or(1, |refusal| refusal.code)
}

/// ansible-playbook's exit status: 4 when a host is unreachable, else 2 when one failed. The
/// reference's strategy returns one or the other, unreachable first (`StrategyBase.run`,
/// ansible-core 2.19.12), never both: measured with two unreachable hosts and a failed one.
pub fn exit_code(stats: &Stats) -> i32 {
    if !stats.dark.is_empty() {
        4
    } else if !stats.failing.is_empty() || !stats.unreported.is_empty() {
        2
    } else {
        0
    }
}

/// `text` on stderr, and in the log the run keeps.
fn say(text: &str) {
    crate::render::log::say(text);
}

#[cfg(test)]
mod tests;
