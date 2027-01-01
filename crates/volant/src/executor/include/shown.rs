// SPDX-License-Identifier: GPL-3.0-or-later
//! The line an include item shows, and what it counts as.

use std::sync::Arc;

use crate::value::TaskResult;
use crate::value::{Map, Value, json};

use crate::compile::IncludeKind;
use crate::executor::coordinator::Event;
use crate::executor::run::registered_value;
use crate::playbook::PlayTask;
use crate::render::{LOOP_RESULTS, UNLOADED_KEY};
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
    /// Whether that block is printed behind the `included:` line of an earlier item, see
    /// [`super::IncludeGroup::refused`].
    pub(super) late: bool,
    /// The statement's `ignore_errors` as `prepare` rendered it for this item, when it is a
    /// template; `None` reads the keyword as written.
    pub(super) ignored: Option<bool>,
}

/// What a statement's driver says of it: its own result, for the callbacks that print every
/// result, and its items that have a line to show.
#[derive(Default)]
pub(in crate::executor) struct Told {
    pub(super) own: Option<TaskResult>,
    pub(super) items: Vec<Shown>,
    /// Every item of a loop, for the callbacks that print the loop's result and not its items.
    pub(super) results: Vec<(Option<Value>, TaskResult)>,
}

impl Told {
    /// A statement that failed before any of its items was read.
    pub(super) fn failed(result: TaskResult) -> Self {
        Told {
            own: None,
            results: Vec::new(),
            items: vec![Shown {
                element: None,
                label: None,
                result,
                failed: true,
                load_failed: false,
                late: false,
                ignored: None,
            }],
        }
    }

    /// The event of the statement's own result: it counts nothing and the `default` callback
    /// shows none of it.
    pub(super) fn own_event(&self, host: &str, index: usize, task: &PlayTask) -> Option<Event> {
        let own = self.own.as_ref()?;
        let hides = crate::executor::report::hides_whole(task);
        Some(Event::Result {
            secrets: crate::secrets::generation(),
            host: host.to_string(),
            index,
            label: None,
            outcome: Outcome::Ok,
            result: own.clone(),
            dump: crate::render::Dump::No,
            show: false,
            counts: false,
            censored: task.censors() || (own.0.contains_key(LOOP_RESULTS) && hides),
            delegate: None,
            error: None,
            task_origin: None,
        })
    }

    /// The items the loop's result holds: every one when they are kept, else those with a line.
    pub(super) fn loop_results(&self) -> Vec<(Option<Value>, TaskResult)> {
        if !self.results.is_empty() {
            return self.results.clone();
        }
        let items = self.items.iter();
        items
            .map(|s| (s.element.clone(), s.result.clone()))
            .collect()
    }

    /// Puts the loop's items in the `result` of one whose file could not be loaded.
    pub(super) fn mark_unloaded(&self, item: &Shown, result: &mut TaskResult) {
        let items = self.own.as_ref().and_then(|own| own.0.get(LOOP_RESULTS));
        if let Some(items) = items.filter(|_| item.load_failed) {
            let items = items.clone();
            result.0.insert(crate::render::ITEMS_KEY.into(), items);
        }
    }

    /// Marks a loop's result whose failures each have a line of their own.
    pub(super) fn mark_told(&self, result: &mut TaskResult) {
        if self.own.is_some() {
            result.0.insert(crate::render::TOLD_KEY.into(), json!(true));
        }
    }
}

/// The statement's own result, when the stdout callback prints one: the entry `register` holds,
/// or the items of a loop together. `None` for a statement that failed or skipped as a task
/// does, which prints as one.
pub(super) fn own_result(
    task: &PlayTask,
    is_loop: bool,
    registered: &[(Option<Value>, TaskResult)],
    groups: &[super::IncludeGroup],
    shown: &[Shown],
) -> Option<TaskResult> {
    let failed = shown.iter().any(|item| item.failed && !item.load_failed);
    let asked = !groups.is_empty() || shown.iter().any(|item| item.load_failed);
    if failed || !asked || !crate::render::every_result_shown() {
        return None;
    }
    let mut own = if is_loop {
        aggregate(task, registered)
    } else {
        registered.first()?.1.clone()
    };
    own.0.insert(crate::render::OWN_KEY.into(), json!(true));
    Some(own)
}

/// A loop's result, its items where [`LOOP_RESULTS`] keeps them.
pub(super) fn aggregate(task: &PlayTask, results: &[(Option<Value>, TaskResult)]) -> TaskResult {
    let Value::Object(mut whole) = registered_value(task, results) else {
        return TaskResult::default();
    };
    let body = Arc::make_mut(&mut whole);
    if let Some(items) = body.swap_remove("results") {
        body.insert(LOOP_RESULTS.into(), items);
    }
    TaskResult(Arc::unwrap_or_clone(whole))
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

/// The warnings for a `loop_var` and an `index_var` that take a reserved name. Measured on
/// ansible-core 2.22.1: they come as the tasks of the file read their variables, so a file with no
/// task has none, and the loop of an ordinary task has none either.
pub(super) fn reserved_loop_names(task: &PlayTask) -> Vec<String> {
    let origin = |key: &str| task.value_origins.get(&format!("loop_control.{key}"));
    [
        Some((task.loop_var.as_str(), origin("loop_var"))),
        task.index_var
            .as_deref()
            .map(|name| (name, origin("index_var"))),
    ]
    .into_iter()
    .flatten()
    .filter(|_| task.loop_items.is_some())
    .filter_map(|(name, at)| crate::vars::reserved::warning(name, at))
    .collect()
}

/// The label of an `included:` line. Measured on ansible-core 2.22.1: in a loop `no_log` hides
/// every item's, a template whatever it renders to, and an include with no loop whose `no_log` is
/// true shows the same label. A label Python holds false, as the items `0` and `""` are, is left
/// out of the line.
pub(super) fn included_label(
    task: &PlayTask,
    label: Option<String>,
    item: &crate::executor::prepare::Item,
    templar: &crate::template::Templar,
) -> Option<String> {
    let hidden = match label {
        Some(_) => crate::executor::report::hides_whole(task),
        None => task.censors(),
    };
    if hidden {
        return Some(crate::render::CENSORED_ITEM.into());
    }
    label.filter(|label| {
        // The text of a label no longer says whether it was the number `0` or the string.
        let written = match &task.loop_label {
            Some(template) if ["0", "0.0", "False", "[]", "{}"].contains(&label.as_str()) => {
                templar.render(template, &item.vars).ok()
            }
            Some(_) => return !label.is_empty(),
            None => None,
        };
        let value = written.filter(|value| !value.is_null());
        (value.as_ref().or(item.element.as_ref())).is_none_or(crate::template::truthy)
    })
}

/// The `[ERROR]` block of one item's line, when it has one.
pub(super) fn item_error(
    item: &Shown,
    task: &PlayTask,
    censored: bool,
) -> Option<crate::render::ErrorBlock> {
    if item.load_failed {
        let asked = !item.late || crate::render::every_result_shown();
        return asked.then(|| load_error(&item.result));
    }
    let placed = [crate::render::CHAIN_KEY, crate::render::ERROR_KEY]
        .iter()
        .any(|key| item.result.0.contains_key(*key));
    // Measured on ansible-core 2.22.1: a callback that prints the loop's result alone prints no
    // block for an item of it.
    let hushed = item.element.is_some() && crate::render::every_result_shown();
    (item.failed && placed && !hushed)
        .then(|| crate::render::ErrorBlock::of(&item.result, task.origin.as_ref(), censored))
}

/// The key a failure carries when the rescue that takes it reads no `ansible_failed_result` and
/// no `ansible_failed_task`.
pub(in crate::executor) const NO_FAILED_VARS: &str = "_volant_no_failed_vars";

/// Whether resolving an include failed to load its file or its role.
pub(super) fn not_loaded(result: &TaskResult) -> bool {
    result.0.contains_key(UNLOADED_KEY)
}

/// The `[ERROR]` block of a file or a role an include could not load: its message at the place it
/// has, or behind it the help of a file that is not there. On the run's own output, measured on
/// ansible-core 2.22.1.
pub(super) fn load_error(result: &TaskResult) -> crate::render::ErrorBlock {
    if [crate::render::CHAIN_KEY, crate::render::AT_KEY]
        .iter()
        .any(|key| result.0.contains_key(*key))
    {
        return crate::render::ErrorBlock::of(result, None, false);
    }
    let text = |key: &str| result.0.get(key).and_then(Value::as_str);
    let msg = text("msg").unwrap_or_default();
    crate::render::ErrorBlock {
        message: match text(UNLOADED_KEY).unwrap_or_default() {
            "" => msg.to_string(),
            help => format!("{msg} {help}"),
        },
        origin: None,
        unknown: None,
        causes: Vec::new(),
        lead: None,
        help: None,
        on_stderr: false,
    }
}

/// What ends the run when an `include_role` with `rescuable: false` cannot load its role, as the
/// text behind `[ERROR]: `. Measured on ansible-core 2.22.1: a role that is not there is the cause
/// of `Could not include role.`, any other failure stands alone.
pub(super) fn fatal_text(result: &TaskResult, no_role: bool) -> String {
    let mut block = load_error(result);
    if no_role {
        let cause = crate::render::Cause {
            msg: block.message.clone(),
            origin: block.origin.take(),
            help: None,
        };
        block.message = format!("Could not include role: {}", block.message);
        block.lead = Some("Could not include role.".into());
        block.causes = vec![cause];
    }
    let text = crate::render::block_text(&block);
    let text = text.trim_start_matches("[ERROR]: ");
    if text.contains('\n') {
        format!("{text}\n")
    } else {
        text.to_string()
    }
}

/// Whether an include whose file or role cannot be loaded ends the run rather than fail the
/// host: an `include_role` with `rescuable: false`.
pub(super) fn stops_the_run(kind: IncludeKind, args: &Map<String, Value>) -> bool {
    matches!(kind, IncludeKind::Role)
        && !crate::compile::role_flag(args, "rescuable", true).unwrap_or(true)
}

/// The failed result of an include whose file is there and cannot be used, placed at the file's
/// start when it holds no list of tasks.
pub(super) fn unloaded(err: anyhow::Error) -> TaskResult {
    let err = crate::playbook::imported_refusal(err);
    let msg = match err.downcast_ref::<crate::stats::Refusal>() {
        Some(refused) => load_reason(&refused.message),
        None => load_reason(&format!("{err:#}")),
    };
    let mut body = Map::new();
    body.insert("changed".into(), json!(false));
    body.insert("msg".into(), json!(msg));
    body.insert(UNLOADED_KEY.into(), "".into());
    // The message once, at its place in the file: measured on ansible-core 2.22.1, a module of a
    // collection that does not support this release reads as any other refusal does.
    let placed = match err.downcast_ref::<crate::preflight::Unsupported>() {
        Some(u) => Some((&u.why, u.origin.as_ref())),
        None => (err.downcast_ref::<crate::playbook::Located>())
            .map(|at| (&at.message, Some(&at.origin))),
    };
    if let Some((message, origin)) = placed {
        body.insert(crate::render::ERROR_KEY.into(), json!(message));
        let place = crate::render::cause(message, origin, None);
        body.insert(crate::render::AT_KEY.into(), place);
    }
    TaskResult(body)
}

/// Why a file an include brings in could not be loaded. A file it imports that is not there is
/// named once more in front, as the reference's loader wraps it: measured on ansible-core 2.19.12,
/// `Could not find or access '<path>' on the Ansible Controller: Unable to retrieve file
/// contents.` and the rest.
fn load_reason(text: &str) -> String {
    let text = text.trim_end();
    let missing = text
        .strip_prefix("Unable to retrieve file contents.\nCould not find or access '")
        .and_then(|rest| rest.split_once("' on the Ansible Controller."));
    match missing {
        Some((path, _)) => {
            format!("Could not find or access '{path}' on the Ansible Controller: {text}")
        }
        None => text.to_string(),
    }
}

/// Whether a loop's result is hidden. When it is, the result says which items hide by their own
/// `no_log`: `UNREAD` is false on one whose template renders to true.
pub(super) fn hide_items(
    task: &PlayTask,
    results: &[(Option<Value>, TaskResult)],
    aggregate: &mut TaskResult,
) -> bool {
    let hidden = crate::executor::report::hides_whole(task);
    if hidden {
        let hides = |r: &TaskResult| r.0.get(crate::render::UNREAD) == Some(&Value::Bool(false));
        let own = results
            .iter()
            .map(|(_, r)| json!(task.censors() || hides(r)));
        let own = Value::Array(own.collect::<Vec<_>>().into());
        aggregate.0.insert(crate::render::HIDDEN_ITEMS.into(), own);
    }
    hidden
}
