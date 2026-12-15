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
    /// `{"changed": false, "include": "nosuch.yml", "reason": "..."}` - measured, with no
    /// `failed` in it - and a key put there to be classified by would be a key on the line.
    pub(super) failed: bool,
    /// A file that could not be loaded: the reference prints its reason in an `[ERROR]` block,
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
        return Some(load_error(&item.result));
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

/// Measured on ansible-core 2.19.12: a module of a collection that does not support this release
/// fails the include with the sentence, then a chain that repeats it and ends at the module's
/// place in the file.
pub(super) fn chain_unsupported(err: &anyhow::Error, body: &mut Map<String, Value>) {
    if let Some(u) = err.downcast_ref::<crate::preflight::Unsupported>() {
        body.insert(crate::render::ERROR_KEY.into(), u.why.clone().into());
        let causes = vec![
            crate::render::lead(&u.why),
            crate::render::cause(&u.why, u.origin.as_ref(), None),
        ];
        body.insert(crate::render::CHAIN_KEY.into(), causes.into());
    }
}

/// The key the result of an include whose file is not there carries: a `_volant_` key, taken off
/// before anything shows the result.
pub(in crate::executor) const MISSING_FILE: &str = "_volant_missing_file";

/// Whether resolving an include failed to load its file: a file that is not there is one too.
pub(super) fn not_loaded(result: &TaskResult) -> bool {
    result.0.contains_key(MISSING_FILE) || result.0.contains_key("reason")
}

/// The `[ERROR]` block of a file an include could not load: its reason, and no place. A file that
/// is not there is the loader's sentence and its help, on the run's own output, measured on
/// ansible-core 2.22.1.
fn load_error(result: &TaskResult) -> crate::render::ErrorBlock {
    if result.0.contains_key(MISSING_FILE) {
        let msg = result
            .0
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or_default();
        return crate::render::ErrorBlock {
            message: format!("{msg} {}", crate::playbook::REMOTE_SRC_HELP),
            origin: None,
            unknown: None,
            causes: Vec::new(),
            lead: None,
            help: None,
            on_stderr: false,
        };
    }
    if [crate::render::CHAIN_KEY, crate::render::AT_KEY]
        .iter()
        .any(|key| result.0.contains_key(*key))
    {
        return crate::render::ErrorBlock {
            on_stderr: true,
            ..crate::render::ErrorBlock::of(result, None, false)
        };
    }
    crate::render::ErrorBlock {
        message: result
            .0
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        origin: None,
        unknown: None,
        causes: Vec::new(),
        lead: None,
        help: None,
        on_stderr: true,
    }
}
