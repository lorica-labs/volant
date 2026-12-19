// SPDX-License-Identifier: GPL-3.0-or-later
//! What an unreachable host leaves behind: what it registers, and its step under
//! `ignore_unreachable`.

use std::sync::Arc;
use std::sync::Mutex;

use crate::value::TaskResult;
use crate::value::Value;
use tokio::sync::mpsc;

use crate::playbook::PlayTask;
use crate::vars::VarStore;

use super::Driver;
use crate::executor::coordinator::{Event, LostItem};
use crate::executor::prepare::{Item, PlayPlan, item_ignores_unreachable};
use crate::executor::run::{fact_targets, record_registered};
use crate::template::Templar;

/// A connection error as `register` keeps it: under `no_log` the reference's connection leaves
/// out what the other end said.
fn shown(task: &PlayTask, reason: &str) -> String {
    if task.censors() {
        crate::render::censor(reason)
    } else {
        reason.to_string()
    }
}

/// Registers the unreachable result of `task`, for a host that stays and for one that leaves: the
/// other hosts read it through `hostvars`, and the host itself once its errors are cleared.
fn register(
    store: &Mutex<VarStore>,
    task: &PlayTask,
    register_hosts: &[String],
    msg: &str,
    items: &[LostItem],
) {
    let (plain, reason) = crate::executor::coordinator::reason::returned(msg);
    let mut result = TaskResult::default();
    result.0.insert("changed".into(), Value::Bool(false));
    if plain {
        result.0.insert("failed".into(), Value::Bool(false));
    }
    result
        .0
        .insert("msg".into(), Value::from(shown(task, reason)));
    result.0.insert("unreachable".into(), Value::Bool(true));
    // Measured on ansible-core 2.19.12: a host the connection lost registers the same
    // `exception` a failure does; an action that returned `unreachable` itself registers none.
    if items.is_empty() && !plain {
        result
            .0
            .insert("exception".into(), "(traceback unavailable)".into());
    }
    // A loop registers its items under `results`, each as the reference keeps it, and the
    // aggregate stays unreachable.
    if !items.is_empty() {
        let kept: Vec<Value> = items
            .iter()
            .map(|(_, item)| {
                let mut kept = item.clone();
                if let Some(Value::String(msg)) = kept.get_mut("msg") {
                    *msg = Arc::new(shown(task, msg));
                }
                kept.insert("exception".into(), "(traceback unavailable)".into());
                kept.insert("failed".into(), Value::Bool(false));
                Value::from(kept)
            })
            .collect();
        result.0.insert("msg".into(), "All items completed".into());
        result.0.insert("results".into(), Value::from(kept));
    }
    record_registered(
        &mut store.lock().expect("vars lock"),
        task,
        register_hosts,
        &[(None, result)],
        &[],
    );
}

/// [`register`] for a host that leaves the play, off the event that says so.
pub(super) fn register_gone(
    driver: &Driver<'_>,
    store: &Mutex<VarStore>,
    plan: &PlayPlan,
    gone: &Event,
) {
    if let Event::Unreachable {
        host,
        index: Some(at),
        msg,
        items,
        ..
    } = gone
        && let Some(step) = plan.steps().steps.get(*at)
    {
        let targets = fact_targets(&step.task, host, &driver.progress.borrow().live_hosts);
        register(store, &step.task, &targets, msg, items);
    }
}

/// An unreachable host under `ignore_unreachable`: the step shows the reason and the host stays.
#[expect(
    clippy::too_many_arguments,
    reason = "the step's whole context: the sender, the host, the step, the reason and the stores"
)]
pub(super) async fn ignore_unreachable(
    tx: &mpsc::Sender<Event>,
    host: &str,
    index: usize,
    task: &PlayTask,
    (msg, items): (String, Vec<LostItem>),
    delegate: Option<&str>,
    store: &Mutex<VarStore>,
    register_hosts: &[String],
) {
    register(store, task, register_hosts, &msg, &items);
    let _ = tx
        .send(Event::UnreachableIgnored {
            host: host.to_string(),
            index,
            msg,
            censored: task.censors(),
            delegate: delegate.map(str::to_string),
            origin: task.origin.clone(),
            items,
        })
        .await;
    let _ = tx
        .send(Event::TaskDone {
            host: host.to_string(),
            index,
        })
        .await;
}

/// `ignore_unreachable` for a batch that never got an answer: shows the step, then moves `pos`
/// past it when the batch stopped short of doing so itself. `false` when the run was
/// interrupted on the way.
#[expect(
    clippy::too_many_arguments,
    reason = "the step's whole context: the driver, the sender, the list, the reason and the stores"
)]
pub(super) async fn ignore_the_batch(
    driver: &mut Driver<'_>,
    tx: &mpsc::Sender<Event>,
    host: &str,
    task: &PlayTask,
    index: usize,
    lost: (String, Vec<LostItem>),
    delegate: Option<&str>,
    store: &Mutex<VarStore>,
    undecided: Option<usize>,
    pos: &mut usize,
) -> bool {
    let live = driver.progress.borrow().live_hosts.clone();
    let targets = fact_targets(task, host, &live);
    ignore_unreachable(tx, host, index, task, lost, delegate, store, &targets).await;
    if let Some(step) = undecided {
        let Some(next) = driver.advance(step).await else {
            return false;
        };
        *pos = next;
    }
    true
}

/// What a batch a host could not be reached for leaves per loop item: measured on ansible-core
/// 2.19.12, each item of a looped step tries the connection and reports its own unreachable
/// result; on 2.22.1 the host is forgiven as soon as one item's `ignore_unreachable` holds. A step
/// with no loop, or a batch of several, is one result, under the task's own keyword.
pub(super) fn lost_items(
    task: &PlayTask,
    batch: &[(usize, Vec<Item>)],
    msg: &str,
    templar: &Templar,
) -> (Vec<LostItem>, bool) {
    let ([(_, items)], true) = (batch, task.loop_items.is_some()) else {
        return (Vec::new(), task.ignores_unreachable());
    };
    let mut ignored = false;
    let lost = items
        .iter()
        .filter(|item| item.skipped.is_none())
        .map(|item| {
            ignored |= item_ignores_unreachable(task, item, templar);
            let mut result = crate::value::Map::new();
            result.insert("ansible_loop_var".into(), task.loop_var.clone().into());
            result.insert("changed".into(), Value::Bool(false));
            result.insert("item".into(), item.element.clone().unwrap_or(Value::Null));
            result.insert("msg".into(), msg.into());
            result.insert("unreachable".into(), Value::Bool(true));
            (item.label.clone(), result)
        })
        .collect();
    (lost, ignored)
}
