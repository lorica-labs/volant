// SPDX-License-Identifier: GPL-3.0-or-later
//! The batch a task backed by an action plugin makes.

use std::path::Path;
use std::time::Duration;

use crate::value::TaskResult;
use crate::value::Value;
use tokio::sync::mpsc;
use volant_protocol::BatchOutcome;

use super::super::RunOptions;
use super::super::coordinator::Event;
use super::super::prepare::{Item, lay_received};
use super::super::run::{
    Asked, ItemRetry, PluginStart, Relinker, Replayed, RetryLine, broke_before, finish, refusal,
    run_plugin_attempts, run_plugin_group, running_host_vars,
};
use super::Driver;
use crate::action_plugins::{Kind, LinkFacts};
use crate::agent::AgentLink;
use crate::compile::Origin;
use crate::playbook::PlayTask;
use crate::python::Union;
use crate::template::Templar;
use crate::transport::{Escalation, Transport};
use crate::vars::HostVars;

/// The one step of a batch an action plugin backs, or the controller error that ends the host
/// when the batch holds anything else: the plugin branch runs one step, so a second one would be
/// reported by nobody and never run.
pub(super) fn plugin_step<T>(batch: &mut [(usize, T)]) -> Result<&mut (usize, T), String> {
    match batch {
        [only] => Ok(only),
        _ => Err(format!(
            "a task backed by an action plugin has to be alone in its batch, and this one holds steps {:?}",
            batch.iter().map(|(index, _)| index).collect::<Vec<_>>()
        )),
    }
}

/// What a batch whose one task an action plugin backs needs to run it.
pub(super) struct PluginBatch {
    pub(super) kind: Kind,
    /// The interpreter the host the module runs on asked for, read off its variables.
    pub(super) asked: Option<Asked>,
    /// That host's name and variables, when it is a delegate.
    pub(super) delegate: Option<(String, HostVars)>,
}

/// What the items of a task an action plugin backs read while they run, one after the other.
pub(super) struct PluginItems<'a> {
    pub(super) task: &'a PlayTask,
    pub(super) origin: &'a Origin,
    pub(super) items: &'a mut [Item],
    pub(super) templar: &'a Templar,
    pub(super) resolved: &'a crate::collection::Resolved,
    pub(super) pause: Option<Duration>,
    pub(super) plans: Option<&'a [ItemRetry]>,
    pub(super) kind: Kind,
    pub(super) transport: &'a Transport,
    pub(super) escalation: Option<&'a Escalation>,
    pub(super) delegate: Option<&'a (String, HostVars)>,
    pub(super) playbook_dir: &'a Path,
    pub(super) options: &'a RunOptions,
    pub(super) tx: &'a mpsc::Sender<Event>,
    pub(super) index: usize,
    pub(super) replayed: Option<&'a Replayed<'a>>,
    pub(super) name: &'a str,
    pub(super) union: Option<&'a Union>,
    pub(super) interpreters: &'a [String],
    pub(super) asked: Option<&'a Asked>,
    /// Whether `received` holds results the conditions have been applied to.
    pub(super) decided: bool,
}

/// How the items of a plugin task ended: stopped by the run, broken by `break_when` at an item,
/// and the batch's outcome.
pub(super) struct ItemsEnded {
    pub(super) stopped: bool,
    pub(super) broken_at: Option<usize>,
    pub(super) outcome: Result<BatchOutcome, String>,
}

/// Runs each item of a plugin task in turn, its attempts finished before the next starts,
/// filling `received` and showing each item's warnings under the task.
#[expect(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "the state the driver's loop owns, lent for the items' run, and the loop it ran"
)]
pub(super) async fn run_plugin_items(
    look: PluginItems<'_>,
    driver: &mut Driver<'_>,
    owned: &mut AgentLink,
    relink: &mut Relinker<'_>,
    received: &mut [Option<TaskResult>],
    checked_to: &mut usize,
    lefts: &mut [Vec<RetryLine>],
    batch_id: &mut u64,
    logs: &mut Vec<String>,
) -> ItemsEnded {
    if grouped(&look) {
        return run_grouped(look, driver, owned, received, batch_id, logs).await;
    }
    let mut stopped = false;
    let mut broken_at = None;
    let mut outcome = Ok(BatchOutcome::Completed);
    // The items of a loop over a connection plugin share one connection, opened by the first and
    // closed after the last, as `TaskExecutor` keeps its connection for the whole task.
    let keep = (look.items.len() > 1 && matches!(look.transport, Transport::Python(_)))
        .then(|| look.name.to_string());
    for ii in 0..look.items.len() {
        let (at, passed) = broke_before(
            look.task,
            look.items,
            received,
            checked_to,
            ii,
            look.templar,
        );
        if driver.pause_for(look.pause, passed).await.is_none() {
            stopped = true;
            break;
        }
        if at.is_some() {
            broken_at = at;
            break;
        }
        lay_received(look.task, look.items, ii, received, look.templar);
        let item = driver
            .reach_item(look.index, look.task, look.items, ii, look.templar)
            .await;
        if item.skipped.is_some() {
            continue;
        }
        if let Some(refused) = refusal(look.task) {
            received[ii] = Some(refused);
            continue;
        }
        let retry = match look.plans.map(|p| &p[ii]) {
            Some(Err(failed)) => {
                received[ii] = Some(failed.clone());
                continue;
            }
            Some(Ok(retry)) => retry.as_ref(),
            None => None,
        };
        let mut warnings = Vec::new();
        let delegate = look.delegate;
        // An item that escalates otherwise than the task's first (`become: "{{ item }}"`)
        // carries its own escalation.
        let escalation = item
            .escalation
            .as_ref()
            .map_or(look.escalation, Option::as_ref);
        let start = PluginStart {
            link: &LinkFacts {
                keep: keep.clone(),
                ..LinkFacts::of(look.transport, escalation, delegate)
            },
            kind: look.kind,
            running_vars: running_host_vars(delegate, std::slice::from_ref(item)),
            templar: look.templar,
            resolved: look.resolved,
            origin: look.origin,
            playbook_dir: look.playbook_dir,
            host_named_paths: look.options.host_named_paths,
            host_named_dest_dirs: look.options.host_named_dest_dirs.as_deref(),
            tx: look.tx,
            index: look.index,
            first_item: ii == 0,
        };
        let ran = if let Some(replayed) = look.replayed {
            replayed.attempts(ii, item, retry, look.templar, &mut lefts[ii])
        } else {
            run_plugin_attempts(
                owned,
                relink,
                look.name,
                batch_id,
                &start,
                look.task,
                item,
                retry,
                look.union,
                look.interpreters,
                look.asked,
                &mut driver.stop,
                &mut driver.stop_broken,
                logs,
                &mut warnings,
                &mut lefts[ii],
            )
            .await
        };
        match ran {
            // Stopped between two attempts: nothing more runs, as for every other
            // wait the stop ends.
            Ok(None) => {
                stopped = true;
                break;
            }
            // An item that does not retry comes back as the module answered, and
            // the other items' `decided` results have had their conditions.
            Ok(Some(result)) if look.decided && retry.is_none() => {
                received[ii] = Some(finish(look.task, item, result, look.templar));
            }
            Ok(Some(result)) => received[ii] = Some(result),
            // The link lost or the run interrupted: this item has no result and the
            // ones behind it do not run, exactly as for any batch the agent did not
            // finish.
            Err(ended) => {
                outcome = ended;
                break;
            }
        }
        // Shown under this task, the way every other warning is. Not censored: the
        // plugins raise nothing but the name of an argument they dropped.
        for message in warnings {
            let _ = look
                .tx
                .send(Event::Warning {
                    host: look.name.to_string(),
                    index: look.index,
                    message,
                    censored: false,
                })
                .await;
        }
    }
    if let (Some(keep), Some(bridge)) = (&keep, look.templar.bridge()) {
        bridge.release(keep);
    }

    ItemsEnded {
        stopped,
        broken_at,
        outcome,
    }
}

/// Whether the items of this task can run side by side ([`run_plugin_group`]): a `copy` or
/// `template` loop where nothing ties an item to the one before it, and each item writes a `dest`
/// of its own, so no item reads what another writes.
fn grouped(look: &PluginItems<'_>) -> bool {
    let task = look.task;
    let live: Vec<&Item> = look.items.iter().filter(|i| i.skipped.is_none()).collect();
    let mut dests = std::collections::BTreeSet::new();
    matches!(look.kind, Kind::Copy | Kind::Template)
        && look.plans.is_none()
        && look.pause.is_none()
        && look.replayed.is_none()
        && look.delegate.is_none()
        && task.break_when.is_empty()
        && task.timeout.is_none()
        && task.async_val == 0
        && refusal(task).is_none()
        && live.len() > 1
        && live.iter().all(|item| {
            item.check_mode != Some(true)
                && item.diff != Some(true)
                && item
                    .args
                    .get("dest")
                    .and_then(Value::as_str)
                    .is_some_and(|dest| !dest.ends_with('/') && dests.insert(dest))
        })
}

/// The items of a [`grouped`] task, run side by side, their warnings shown under the task in
/// item order once they are done.
async fn run_grouped(
    look: PluginItems<'_>,
    driver: &mut Driver<'_>,
    owned: &mut AgentLink,
    received: &mut [Option<TaskResult>],
    batch_id: &mut u64,
    logs: &mut Vec<String>,
) -> ItemsEnded {
    let link = LinkFacts::of(look.transport, look.escalation, None);
    let starts: Vec<PluginStart> = look
        .items
        .iter()
        .map(|item| PluginStart {
            link: &link,
            kind: look.kind,
            running_vars: running_host_vars(None, std::slice::from_ref(item)),
            templar: look.templar,
            resolved: look.resolved,
            origin: look.origin,
            playbook_dir: look.playbook_dir,
            host_named_paths: look.options.host_named_paths,
            host_named_dest_dirs: look.options.host_named_dest_dirs.as_deref(),
            tx: look.tx,
            index: look.index,
            first_item: false,
        })
        .collect();
    let mut warnings: Vec<Vec<String>> = vec![Vec::new(); look.items.len()];
    let plugins = look
        .items
        .iter()
        .zip(&starts)
        .zip(warnings.iter_mut())
        .enumerate()
        .filter(|(_, ((item, _), _))| item.skipped.is_none())
        .map(|(ii, ((item, start), said))| {
            let context = start.context(look.task, item, said);
            (ii, crate::action_plugins::start(look.kind, context))
        })
        .collect();
    let ran = run_plugin_group(
        owned,
        look.name,
        batch_id,
        plugins,
        look.task,
        look.items,
        look.union,
        look.interpreters,
        look.asked,
        &mut driver.stop,
        &mut driver.stop_broken,
        logs,
    )
    .await;
    let outcome = match ran {
        Ok(results) => {
            for (ii, result) in results {
                received[ii] = Some(if look.decided {
                    finish(look.task, &look.items[ii], result, look.templar)
                } else {
                    result
                });
            }
            Ok(BatchOutcome::Completed)
        }
        Err(ended) => ended,
    };
    for message in warnings.into_iter().flatten() {
        let _ = look
            .tx
            .send(Event::Warning {
                host: look.name.to_string(),
                index: look.index,
                message,
                censored: false,
            })
            .await;
    }
    ItemsEnded {
        stopped: false,
        broken_at: None,
        outcome,
    }
}
