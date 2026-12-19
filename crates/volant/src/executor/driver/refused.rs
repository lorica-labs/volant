// SPDX-License-Identifier: GPL-3.0-or-later
//! A batch whose host answered and then refused to escalate.

use std::sync::Mutex;

use crate::value::TaskResult;

use super::Driver;
use crate::executor::debugger::Hold;
use crate::executor::prepare::{Item, label_after, lay_before};
use crate::executor::report::{mark_item, report_task};
use crate::executor::run::{break_after, fact_targets, record_registered, settle};
use crate::playbook::{Flag, PlayTask};
use crate::render::Dump;
use crate::template::Templar;
use crate::vars::VarStore;

/// Reports the refusal as the failure of the batch's first task, and hands it back unless its
/// `ignore_errors` covered it.
///
/// Measured on ansible-core 2.19.12: a refused `become_user` is a task failure, so a rescue takes
/// it (`rescued=1`, exit 0), and `ignore_errors` lets the host carry on with the result
/// registered. Each item of a loop fails on its own and an item a `when` left out is skipped, as
/// measured on 2.22.1. `ignore_errors` holds here only for a task alone in its batch, whose items
/// all escalate alike: the rest never ran, and a run reporting success while having quietly
/// skipped them is the worst outcome here.
#[expect(
    clippy::too_many_arguments,
    reason = "the driver's own state for one report, as `report_task` takes it"
)]
pub(super) async fn report_refusal(
    driver: &Driver<'_>,
    task: &PlayTask,
    batch: &mut [(usize, Vec<Item>)],
    msg: &str,
    templar: &Templar,
    rescuable: bool,
    delegate: Option<&str>,
    store: &Mutex<VarStore>,
    hold: Hold<'_>,
) -> Option<TaskResult> {
    let host = driver.name;
    let mut task = task.clone();
    let alone = batch.len() == 1;
    let (index, items) = &mut batch[0];
    let mut results = Vec::with_capacity(items.len());
    let mut labels = Vec::with_capacity(items.len());
    for ii in 0..items.len() {
        lay_before(&task, items, ii, &results, templar);
        let item = driver.reach_item(*index, &task, items, ii, templar).await;
        let mut result = match &item.skipped {
            Some(skipped) => skipped.clone(),
            None => crate::transport::refused_escalation(msg.to_string()),
        };
        mark_item(&task, item, &mut result, templar);
        let ends = break_after(&task, item, &mut result, &results, templar);
        labels.push(label_after(&task, item, &mut result, templar));
        results.push((item.element.clone(), result));
        if ends {
            break;
        }
    }
    settle(&task, items, &mut results, templar);
    let ignored: Vec<_> = if alone && items.iter().all(|item| item.escalation.is_none()) {
        items.iter().map(|item| item.ignore_errors).collect()
    } else {
        task.ignore_errors = Some(Flag::Fixed(false));
        Vec::new()
    };
    let live = driver.progress.borrow().live_hosts.clone();
    let targets = fact_targets(&task, host, &live);
    record_registered(
        &mut store.lock().expect("vars lock"),
        &task,
        &targets,
        &results,
        &[],
    );
    report_task(
        driver.tx,
        host,
        *index,
        &task,
        results,
        &labels,
        &ignored,
        &[],
        &[],
        Dump::No,
        rescuable,
        delegate,
        hold,
    )
    .await
}
