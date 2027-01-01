// SPDX-License-Identifier: GPL-3.0-or-later
//! Resolving a dynamic `include_tasks`, `import_tasks` or `include_role` statement for one host.

use std::sync::Mutex;

use crate::value::TaskResult;
use crate::value::{Map, json};
use tokio::sync::mpsc;

use crate::compile::{Compiled, IncludeKind, IncludeTarget, Step};
use crate::playbook::PlayTask;
use crate::render::{Dump, UNREAD};
use crate::stats::Outcome;
use crate::template::Templar;
use crate::transport::ConnectionDefaults;
use crate::vars::VarStore;

use super::coordinator::{Event, Progress};
use super::prepare::{
    PlayPlan, Prepared, hide_after_failure, pause_of, prepare, render_deferred, resolve,
    warn_of_skipped,
};
use super::report::loop_keys;
use super::run::{break_after, classify, empty_loop_result, loops};

mod group;
mod request;
mod shown;
pub(super) use group::IncludeGroup;
use request::include_request;
pub(super) use shown::NO_FAILED_VARS;
use shown::{Shown, Told, item_error};

/// What one host asks for at an include step, and the lines it has to show for the items that
/// asked for nothing.
///
/// The whole of the resolution happens here, on the driver, and every way it can go wrong comes
/// back as a `TaskResult` rather than as an error: a file that is not there, a file that is not a
/// list of tasks, a role nobody can find and a statement nested past the ceiling all fail **this
/// host's** task, which is what lets a `rescue` around the statement take them - measured on
/// ansible-core 2.19.12, an `include_tasks` in a block's body whose file is missing is rescued
/// like any other failure - and what lets the other hosts carry on.
///
/// `warnings` collects what preparing the statement's own arguments raised, for the caller to
/// put on the coordinator's queue.
#[expect(
    clippy::too_many_arguments,
    reason = "the driver's whole context, needed to resolve one include"
)]
#[expect(clippy::too_many_lines)]
pub(super) fn resolve_include(
    compiled: &Compiled,
    step: &Step,
    kind: IncludeKind,
    host: &str,
    plan: &PlayPlan,
    live: &Progress,
    templar: &Templar,
    store: &Mutex<VarStore>,
    defaults: &ConnectionDefaults,
    warnings: &mut Vec<String>,
    abort: &super::Abort,
) -> (
    Vec<IncludeGroup>,
    Told,
    std::time::Duration,
    Option<Box<Step>>,
) {
    let items = match prepare(step, host, plan, live, templar, store, defaults, warnings) {
        Ok(
            Prepared::Skipped(items)
            | Prepared::Local(items, ..)
            | Prepared::Remote(items, _, _, _, _, _),
        ) => items,
        // A `when` that cannot be evaluated or a `loop` that is not a list, reported with the
        // reference's own prefix for a task that dies before it runs. Not deferred the way an
        // ordinary task's is: this arm is reached with the batch empty, so there is nothing to
        // send out first.
        Err(err) => {
            // Registered all the same: measured on ansible-core 2.19.12, `register` on an
            // include whose `when` fails holds a failed result.
            let result = super::prepare::unrun_result(&step.task, &err, false);
            let result = super::run::record_unrun(store, &step.task, host, result);
            return (
                Vec::new(),
                Told::failed(result),
                std::time::Duration::ZERO,
                hide_after_failure(
                    (step, Some(&err)),
                    host,
                    plan,
                    live,
                    templar,
                    store,
                    warnings,
                ),
            );
        }
    };
    // The statement's own keywords that are templates, rendered for this host: its `no_log`
    // censors the `included:` line, and a value the reference cannot take fails the statement.
    let ready: Vec<&crate::vars::HostVars> = items
        .iter()
        .filter(|i| i.skipped.is_none())
        .map(|i| &i.vars)
        .collect();
    warn_of_skipped(&step.task, &items, templar, warnings);
    let resolution = resolve(step, &ready, templar);
    warnings.extend(resolution.warnings);
    let copy = resolution.step;
    if let Some(err) = resolution.error {
        let result = TaskResult::failed_with(super::prepare::failure_text(&err));
        let shown = Told::failed(result);
        return (Vec::new(), shown, std::time::Duration::ZERO, copy);
    }
    let step = copy.as_deref().unwrap_or(step);
    let is_loop = loops(&step.task, items.first().map(|i| &i.element));
    // What `register` holds: an entry per item, the loop's keys added later, whether the file
    // could be loaded or not. Measured on ansible-core 2.19.12.
    let mut registered = Vec::new();
    let mut last_vars = None;
    // `break_when` ends an include loop after the item it holds for, a skipped one included, and
    // `pause` waits after every other item that has another behind it: measured on ansible-core
    // 2.19.12, `include_tasks` over `[1, 2, 3]` with `break_when: item == 2` includes 1 and 2.
    // The wait is returned for the driver to take, which can be interrupted; nothing is shown in
    // the meantime, so the order is the same.
    let pause = pause_of(&step.task, &items, templar);
    let mut passed = 0_u32;
    let mut broke = false;
    // Measured on ansible-core 2.22.1: one true item, failed or not, covers the whole loop.
    let mut ignores = false;
    let mut groups = Vec::new();
    let mut shown = Vec::new();
    for (ii, mut item) in items.into_iter().enumerate() {
        if let Some(previous) = item.previous.clone() {
            previous.lay(&step.task, &mut item.vars, &registered, templar);
        }
        warnings.extend(render_deferred(
            &step.task, plan, templar, host, &mut item, ii,
        ));
        if !step.task.register.projections().is_empty() {
            last_vars = Some(item.vars.clone());
        }
        ignores |= item
            .ignore_errors
            .unwrap_or_else(|| step.task.ignores_errors());
        if let Some(skipped) = &item.skipped {
            let mut result = skipped.clone();
            shown::loop_keys(&step.task, &item, &mut result);
            if super::prepare::item_no_log(&step.task, &item, templar) == Some(true) {
                result.0.insert(UNREAD.into(), json!(false));
            }
            broke = break_after(&step.task, &item, &mut result, &registered, templar);
            registered.push((item.element.clone(), result.clone()));
            let failed = result.failed();
            shown.push(Shown {
                element: item.element.clone(),
                label: item.label.clone(),
                result,
                failed,
                load_failed: false,
                late: false,
                ignored: None,
            });
            if broke {
                break;
            }
            passed += 1;
            continue;
        }
        let mut entry = registered_entry();
        loop_keys(&step.task, &item, &mut entry, templar);
        let load_failed;
        let mut no_role = true;
        let result = match include_request(compiled, step, kind, &item) {
            // The file is there and cannot be used: it holds a mapping rather than a list of
            // tasks, its YAML does not parse, or something inside it names a module, an option
            // or a keyword this release refuses. Measured on ansible-core 2.19.12 for the first
            // of those:
            // `fatal: [h1]: FAILED! => {"changed": false, "include": "mapping.yml", "reason":
            // "included task files must contain a list of tasks"}`, exit 2, with a recap.
            Ok(request) => match crate::compile::expand_include(compiled, step, &request).and_then(
                |mut expanded| {
                    crate::preflight::check_built(&expanded, plan.python.as_deref())?;
                    // The lookups of its `with_` loops, which the reference resolves when it
                    // loads the file: a name that is none ends the run, as a keyword does.
                    let resolved = &plan.steps().resolved;
                    let bridge = templar.bridge().map(|bridge| &**bridge);
                    resolved
                        .settle_loops(&mut expanded, bridge)
                        .map_err(crate::playbook::refused_in_file)?;
                    resolved
                        .ensure(
                            crate::collection::tasks_of(&expanded).collect::<Vec<_>>(),
                            bridge,
                        )
                        .map_err(|e| anyhow::anyhow!(e))?;
                    if plan.strategy.free() {
                        warnings.extend(super::free::loosen(&mut expanded));
                    }
                    Ok(expanded)
                },
            ) {
                Ok(expanded) => {
                    let mut included = entry;
                    broke = break_after(&step.task, &item, &mut included, &registered, templar);
                    let broken = included.failed();
                    if broken {
                        // A `break_when` that cannot be evaluated fails the item. Measured on
                        // ansible-core 2.22.1: the result has no `msg`.
                        included.0.shift_remove("msg");
                    }
                    registered.push((item.element.clone(), included.clone()));
                    if broken {
                        shown::loop_keys(&step.task, &item, &mut included);
                        shown.push(Shown {
                            element: item.element,
                            label: item.label,
                            result: included,
                            failed: true,
                            load_failed: false,
                            late: false,
                            ignored: None,
                        });
                        break;
                    }
                    let reserved = if expanded.steps.is_empty() {
                        Vec::new()
                    } else {
                        shown::reserved_loop_names(&step.task)
                    };
                    groups.push(IncludeGroup {
                        key: request.key(),
                        unique: matches!(&request.target, IncludeTarget::Role(e) if e.unique),
                        role_id: request.role_id,
                        what: request.what,
                        label: shown::included_label(&step.task, request.label, &item, templar),
                        params: request.vars,
                        expanded: Box::new(expanded),
                        failed: false,
                        refused: Vec::new(),
                        reserved,
                    });
                    if broke {
                        break;
                    }
                    passed += 1;
                    continue;
                }
                // A file the reference cannot parse ends the run at exit 4, after the
                // statement's banner and without a recap: measured on ansible-core 2.19.12.
                Err(err)
                    if err
                        .downcast_ref::<crate::playbook::TaskFileRefused>()
                        .is_some() =>
                {
                    let refused = err
                        .downcast_ref::<crate::playbook::TaskFileRefused>()
                        .expect("checked above");
                    if refused.1 {
                        abort.raise_plain_with(4, refused.0.clone());
                    } else {
                        abort.raise_with(4, format!("{err:#}"));
                    }
                    return (Vec::new(), Told::default(), std::time::Duration::ZERO, copy);
                }
                Err(err) => {
                    registered.push((item.element.clone(), entry.clone()));
                    load_failed = true;
                    no_role = false;
                    shown::unloaded(err)
                }
            },
            Err(mut result) => {
                load_failed = shown::not_loaded(&result);
                if !load_failed {
                    shown::loop_keys(&step.task, &item, &mut result);
                }
                registered.push((
                    item.element.clone(),
                    if load_failed { entry } else { result.clone() },
                ));
                result
            }
        };
        if load_failed && shown::stops_the_run(kind, &item.args) {
            abort.raise_plain_with(4, shown::fatal_text(&result, no_role));
            return (Vec::new(), Told::default(), std::time::Duration::ZERO, copy);
        }
        let before = groups.last_mut().filter(|_| load_failed && is_loop);
        let late = before.is_some();
        if let Some(group) = before {
            group.refused.push(shown::load_error(&result));
        }
        shown.push(Shown {
            element: item.element,
            label: item.label,
            result,
            failed: true,
            late,
            // The strategy fails the host when the file cannot be loaded, and `ignore_errors`
            // belongs to the executor: measured on ansible-core 2.19.12, a missing file or a
            // mapping instead of a list ends the host at exit 2 whatever the keyword says.
            load_failed,
            ignored: load_failed.then_some(false),
        });
    }
    let owed = if broke {
        passed
    } else {
        passed.saturating_sub(1)
    };
    // A loop's index variable is in each entry, as a module's result has it.
    if let (true, Some(name)) = (is_loop, &step.task.index_var) {
        for (index, (_, entry)) in registered.iter_mut().enumerate() {
            entry.0.insert(name.clone(), json!(index));
        }
    }
    super::run::settle_over(&step.task, last_vars.as_ref(), &mut registered, templar);
    if let Some((_, last)) = registered.last()
        && last.0.contains_key(crate::render::WHOLE_KEY)
    {
        groups.clear();
        shown.push(Shown {
            element: None,
            label: None,
            result: last.clone(),
            failed: true,
            load_failed: false,
            late: false,
            ignored: None,
        });
    }
    for item in &mut shown {
        item.ignored.get_or_insert(ignores);
    }
    let failed = shown.iter().any(|s| s.failed && s.ignored == Some(false));
    for group in &mut groups {
        group.failed = failed;
    }
    super::run::record_registered(
        &mut store.lock().expect("vars lock"),
        &step.task,
        &super::run::fact_targets(&step.task, host, &live.live_hosts),
        &registered,
        &[],
    );
    let stands = shown.iter().any(|s| s.failed && !s.load_failed);
    let every = is_loop && stands && crate::render::every_result_shown();
    let results = if every {
        registered.clone()
    } else {
        Vec::new()
    };
    let own = shown::own_result(&step.task, is_loop, &registered, &groups, &shown);
    (
        groups,
        Told {
            own,
            items: shown,
            results,
        },
        pause.unwrap_or_default() * owed,
        copy,
    )
}

/// One item's entry in what `register` holds. Measured on ansible-core 2.22.1: `changed: false`
/// alone (and `failed`, which every registered result carries), a loop's item as well; the
/// `include` and `include_args` of 2.19 are gone.
fn registered_entry() -> TaskResult {
    TaskResult(Map::from_iter([("changed".to_string(), json!(false))]))
}

/// Sends the lines an include step shows and its `TaskDone`, and answers with the result a rescue
/// would be given when it failed for good.
///
/// It is not [`super::report::report_task`] because of what an include **does not** count.
/// Measured on ansible-core 2.19.12: a statement that brought something in counts one `ok` per
/// host per item, and that one is counted by the coordinator when it prints the `included:`
/// line - so the aggregate a looping statement would otherwise contribute has to count nothing,
/// or a two-item loop would read three. The aggregates that do count are the ones with no
/// `included:` line behind them: a loop over an empty list or whose every item was skipped,
/// which shows `skipping:` and counts it, and a loop an item failed in, which counts the failure
/// without a line of its own.
pub(super) async fn report_include(
    tx: &mpsc::Sender<Event>,
    host: &str,
    index: usize,
    task: &PlayTask,
    told: &Told,
    rescuable: bool,
    nothing_asked: bool,
) -> Option<TaskResult> {
    let shown = &told.items;
    let is_loop = loops(task, shown.first().map(|s| &s.element));
    let censored = task.censors();
    if let Some(own) = told.own_event(host, index, task) {
        let _ = tx.send(own).await;
    }
    let mut any_failed = false;
    // A failure no item's `ignore_errors` swallowed: that is what fails the host.
    let mut unignored = false;
    let mut failure: Option<TaskResult> = None;
    for item in shown {
        let ignored = item.ignored.unwrap_or_else(|| task.ignores_errors());
        unignored |= item.failed && !ignored;
        let (outcome, mut result) = item.outcome(ignored, rescuable);
        told.mark_unloaded(item, &mut result);
        if item.failed {
            if failure.is_none() {
                // A file that could not load fails the host from the strategy, as for a loop
                // below: measured on ansible-core 2.19.12, the rescue reads neither variable.
                let mut failed = item.result.clone();
                if item.load_failed {
                    failed.0.insert(NO_FAILED_VARS.into(), json!(true));
                }
                failure = Some(failed);
            }
            any_failed = true;
        }
        let _ = tx
            .send(Event::Result {
                secrets: crate::secrets::generation(),
                host: host.to_string(),
                index,
                label: item.label.clone(),
                outcome,
                result,
                dump: Dump::No,
                // A loop item's unloadable file prints its `[ERROR]` block and no line (2.19.12).
                show: !(item.load_failed && is_loop),
                counts: !is_loop || item.load_failed,
                censored: censored || item.result.0.contains_key(UNREAD),
                delegate: None,
                error: item_error(item, task, censored).map(Box::new),
                task_origin: task.origin.clone(),
            })
            .await;
    }
    if is_loop {
        let empty = shown.is_empty() && nothing_asked;
        // Every item skipped, or no item at all. Measured on ansible-core 2.19.12: a loop's
        // result is skipped when every item's is, and the strategy counts `is_skipped()` first,
        // so a looped include whose items all skip shows `skipping: [h]` and `skipped=1`.
        let skipped = nothing_asked && !any_failed;
        if skipped || any_failed {
            let results = told.loop_results();
            let mut aggregate = if empty {
                empty_loop_result()
            } else {
                shown::aggregate(task, &results)
            };
            // A file a loop item could not load fails the host from the strategy, not the task:
            // its items counted it, and the rescue reads no `ansible_failed_result`.
            let unloaded = shown.iter().any(|s| s.load_failed);
            if any_failed {
                aggregate.0.insert("failed".into(), json!(true));
                let mut failed = aggregate.clone();
                if unloaded {
                    failed.0.insert(NO_FAILED_VARS.into(), json!(true));
                }
                failure = Some(failed);
            }
            let outcome = if unloaded && unignored {
                Outcome::Failed
            } else {
                classify(&aggregate, !unignored, rescuable)
            };
            let whole_hidden = shown::hide_items(task, &results, &mut aggregate);
            told.mark_told(&mut aggregate);
            let _ = tx
                .send(Event::Result {
                    secrets: crate::secrets::generation(),
                    host: host.to_string(),
                    index,
                    label: None,
                    outcome,
                    result: aggregate,
                    dump: Dump::No,
                    show: skipped,
                    counts: !unloaded,
                    censored: whole_hidden,
                    delegate: None,
                    error: None,
                    task_origin: None,
                })
                .await;
        }
    }
    if unignored {
        failure.or_else(|| Some(TaskResult::default()))
    } else {
        None
    }
}
