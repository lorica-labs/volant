// SPDX-License-Identifier: GPL-3.0-or-later
//! The line an include item shows, and what it counts as.

use crate::value::TaskResult;
use crate::value::{Map, Value, json};

use crate::playbook::PlayTask;
use crate::stats::Outcome;

/// One item of an include statement that has a line to show: a `when` left it out, or resolving
/// what it named went wrong.
pub(in crate::executor) struct Shown {
    pub(super) element: Option<Value>,
    pub(super) label: Option<String>,
    pub(super) result: TaskResult,
    /// Whether this is a failure rather than a skip. Carried here rather than read off the
    /// result's own `failed` key, because the reference's `fatal:` line for an include is
    /// `{"changed": false, "msg": "..."}` - measured, with no `failed` in it - and a key put there
    /// to be classified by would be a key on the line.
    pub(super) failed: bool,
    /// A file that could not be loaded: the reference prints its sentence in an `[ERROR]` block,
    /// and in a loop prints no line of its own for the item.
    pub(super) load_failed: bool,
    /// The statement's `ignore_errors` as `prepare` rendered it for this item, when it is a
    /// template; `None` reads the keyword as written.
    pub(super) ignored: Option<bool>,
}

impl Shown {
    /// What this item counts as, and the result its line carries. A file that could not be loaded
    /// fails the host from the strategy, not the task: measured on ansible-core 2.19.12, a rescue
    /// still runs and the run exits 0, but the recap counts a failure for each such item and no
    /// rescue.
    pub(super) fn outcome(&self, ignored: bool, rescuable: bool) -> (Outcome, TaskResult) {
        let outcome = match (self.failed, ignored) {
            (false, _) => Outcome::Skipped,
            (true, true) => Outcome::Ignored,
            (true, false) if rescuable && !self.load_failed => Outcome::Rescued,
            (true, false) => Outcome::Failed,
        };
        let mut result = self.result.clone();
        if self.load_failed && rescuable && outcome == Outcome::Failed {
            result.0.insert(crate::stats::RESCUED.into(), json!(true));
        }
        (outcome, result)
    }
}

/// Adds the loop's keys to a skipped item's result. Measured on ansible-core 2.19.12: its line
/// holds them as a task's does, `-vv` showing `"ansible_loop_var": "item"` and `"item": 1`.
pub(super) fn loop_keys(
    task: &PlayTask,
    item: &crate::executor::prepare::Item,
    r: &mut TaskResult,
) {
    let Some(element) = &item.element else {
        return;
    };
    crate::executor::report::item_keys(task, &mut r.0, element);
    if let Some(name) = &task.index_var
        && let Some(index) = item.vars.get(name)
    {
        r.0.insert(name.clone(), index.clone());
    }
}

/// The `[ERROR]` block of one item's line, when it has one.
pub(super) fn item_error(
    item: &Shown,
    task: &PlayTask,
    censored: bool,
) -> Option<crate::render::ErrorBlock> {
    if item.load_failed {
        return Some(crate::render::ErrorBlock::of(&item.result, None, false));
    }
    let placed = [crate::render::CHAIN_KEY, crate::render::ERROR_KEY]
        .iter()
        .any(|key| item.result.0.contains_key(*key));
    (item.failed && placed)
        .then(|| crate::render::ErrorBlock::of(&item.result, task.origin.as_ref(), censored))
}

/// The key a failure carries when the rescue that takes it reads no `ansible_failed_result` and
/// no `ansible_failed_task`.
pub(in crate::executor) const NO_FAILED_VARS: &str = "_volant_no_failed_vars";

/// The key the result of an include that could not be loaded carries: a `_volant_` key, taken off
/// before anything shows the result.
pub(crate) const NOT_LOADED: &str = "_volant_not_loaded";

/// Whether resolving an include failed to load what it names.
pub(super) fn not_loaded(result: &TaskResult) -> bool {
    result.0.contains_key(NOT_LOADED)
}

/// The result of an include that could not be loaded. Measured on ansible-core 2.22.1: the
/// sentence as the `msg`, and an `[ERROR]` block on the run's own output in front of the `fatal:`
/// line, at the place in the file when the loader knows one and with the help behind a file that
/// is not there.
pub(super) fn load_failure(
    msg: &str,
    origin: Option<&crate::playbook::Origin>,
    help: Option<&str>,
) -> TaskResult {
    let mut body = Map::new();
    body.insert("changed".into(), json!(false));
    body.insert("msg".into(), json!(msg));
    let sentence = help.map_or_else(|| msg.to_string(), |help| format!("{msg} {help}"));
    body.insert(crate::render::ERROR_KEY.into(), json!(sentence));
    if let Some(at) = origin {
        let at = crate::render::cause(msg, Some(at), None);
        body.insert(crate::render::AT_KEY.into(), at);
    }
    body.insert(NOT_LOADED.into(), json!(true));
    TaskResult(body)
}

/// [`load_failure`] for the error reading an include's file or role ended with.
pub(super) fn refused_load(err: &anyhow::Error) -> TaskResult {
    use crate::playbook::{Located, NotATaskList, REMOTE_SRC_HELP};
    if let Some(u) = err.downcast_ref::<crate::preflight::Unsupported>() {
        return load_failure(&u.why, u.origin.as_ref(), None);
    }
    let refusal = err.downcast_ref::<crate::stats::Refusal>();
    let located = refusal.and_then(|r| r.located.as_ref());
    if let Some(l) = located.or_else(|| err.downcast_ref::<Located>()) {
        return load_failure(&l.message, Some(&l.origin), l.help);
    }
    if let Some(file) = err.downcast_ref::<NotATaskList>() {
        let l = file.located();
        return load_failure(&l.message, Some(&l.origin), None);
    }
    let text = match refusal {
        Some(refused) => refused.message.clone(),
        None => format!("{err:#}"),
    };
    let text = text.trim_end();
    match text.strip_suffix(REMOTE_SRC_HELP) {
        Some(msg) => load_failure(msg.trim_end(), None, Some(REMOTE_SRC_HELP)),
        None => load_failure(text, None, None),
    }
}
