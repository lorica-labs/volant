// SPDX-License-Identifier: GPL-3.0-or-later

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::value::TaskResult;
use crate::value::{Map, Value};
use tokio::sync::watch;
use volant_protocol::modules::{
    CHECK_MODE_ARG, DIFF_ARG, MODULE_TMP_ARG, RLIMIT_NOFILE_ARG, short_name,
};
use volant_protocol::{BatchOutcome, Task};

use crate::executor::prepare::Item;
use crate::playbook::PlayTask;
use crate::python::{ModulePayload, Union};
use crate::template::Templar;
use crate::vars::HostVars;

use super::item::run_plugin_item;
use crate::executor::run::async_job::{
    AgentLook, Look, Polled, announce_retry, async_dir, poll_job, polls, shown,
};
use crate::executor::run::channel::{AgentChannel, Relink};
use crate::executor::run::output::{TTY_KEY, shared_session};
use crate::executor::run::retry::{Attempt, Retry, RetryLine, judge_attempt};

/// What starting an action plugin reads besides the item it runs and the warnings it raises.
pub(in crate::executor) struct PluginStart<'a> {
    pub(in crate::executor) kind: crate::action_plugins::Kind,
    /// The variables of the host the module runs on - the delegate's when there is one.
    pub(in crate::executor) running_vars: &'a HostVars,
    /// The link the module runs over: whether it escalates, whether it runs the agent on the
    /// controller itself, the host it is delegated to, and the settings a plugin reads off its
    /// connection and play context.
    pub(in crate::executor) link: &'a crate::action_plugins::LinkFacts,
    pub(in crate::executor) templar: &'a Templar,
    pub(in crate::executor) resolved: &'a crate::collection::Resolved,
    pub(in crate::executor) origin: &'a crate::compile::Origin,
    pub(in crate::executor) playbook_dir: &'a std::path::Path,
    /// What the task does with a controller file a managed host named.
    pub(in crate::executor) host_named_paths: crate::config::HostNamedPaths,
    /// The controller directories a `fetch` may write under when a host named its `dest`.
    pub(in crate::executor) host_named_dest_dirs: Option<&'a [std::path::PathBuf]>,
    /// Where an `async` task's `ASYNC` and `RETRYING` lines go, and the step they belong to.
    pub(in crate::executor) tx: &'a tokio::sync::mpsc::Sender<crate::executor::coordinator::Event>,
    pub(in crate::executor) index: usize,
    /// The loop's first item, or the task's one: its retry lines go out as they happen.
    pub(in crate::executor) first_item: bool,
}

impl PluginStart<'_> {
    /// What the plugin of `item` is started with.
    pub(in crate::executor) fn context<'s>(
        &'s self,
        task: &'s PlayTask,
        item: &'s Item,
        warnings: &'s mut Vec<String>,
    ) -> crate::action_plugins::Context<'s> {
        crate::action_plugins::Context {
            link: self.link,
            args: &item.args,
            args_untrusted: &item.args_untrusted,
            running_vars: self.running_vars,
            delegated: self.link.delegate.is_some(),
            escalated: self.link.escalation.is_some(),
            local: self.link.local,
            item_vars: item.action_vars(),
            templar: self.templar,
            origin: self.origin,
            playbook_dir: self.playbook_dir,
            host_named_paths: self.host_named_paths,
            host_named_dest_dirs: self.host_named_dest_dirs,
            warnings,
            environment: Some(&item.environment),
            timeout: task.timeout,
            check_mode: item.check_mode == Some(true),
            diff: item.diff == Some(true),
            no_log: task.censors(),
            async_val: task.async_val,
            action: &task.module,
            module_defaults: &task.module_defaults,
            resolved: self.resolved,
        }
    }
}

/// What the helper's `Display` said for an item that ended its host unreachable, shown under the
/// step as the driver shows it for a result that came back.
async fn show_displays(start: &PluginStart<'_>, host: &str, displays: Vec<Value>) {
    for event in displays {
        if let Some((line, shade)) = crate::executor::run::display_line(&event) {
            let _ = start
                .tx
                .send(crate::executor::coordinator::Event::Display {
                    host: host.to_string(),
                    index: start.index,
                    line,
                    shade,
                    banner: true,
                })
                .await;
        }
    }
}

/// Waits for the job an item started, looking at it where it runs: over the agent's link, or
/// through the helper for a connection it owns.
#[expect(
    clippy::too_many_arguments,
    reason = "the item's link and run state, and the job it started"
)]
async fn wait_for_job<C: AgentChannel, R: Relink<C>>(
    link: &mut C,
    relink: &mut R,
    host: &str,
    batch_id: &mut u64,
    start: &PluginStart<'_>,
    task: &PlayTask,
    item: &Item,
    raw: TaskResult,
    stop: &mut watch::Receiver<bool>,
    stop_broken: &mut bool,
    logs: &mut Vec<String>,
) -> Polled {
    if start.link.owned.is_some() {
        let mut look = OwnedLook {
            link: &mut *link,
            relink: &mut *relink,
            host,
            batch_id: &mut *batch_id,
            start,
            task,
            item,
        };
        poll_job(
            &mut look,
            host,
            task,
            item,
            raw,
            stop,
            stop_broken,
            logs,
            start.tx,
            start.index,
        )
        .await
    } else {
        let mut look = AgentLook {
            link: &mut *link,
            host,
            batch_id: &mut *batch_id,
        };
        poll_job(
            &mut look,
            host,
            task,
            item,
            raw,
            stop,
            stop_broken,
            logs,
            start.tx,
            start.index,
        )
        .await
    }
}

/// A look at a job a connection the helper owns started: ansible-core's own `async_status`, run
/// there over that connection as `TaskExecutor._poll_async_result` runs it. Its shell plugin
/// knows where the job's status is kept, so no directory is sent.
struct OwnedLook<'a, 's, C, R> {
    link: &'a mut C,
    relink: &'a mut R,
    host: &'a str,
    batch_id: &'a mut u64,
    start: &'a PluginStart<'s>,
    task: &'a PlayTask,
    item: &'a Item,
}

impl<C: AgentChannel, R: Relink<C>> Look for OwnedLook<'_, '_, C, R> {
    async fn look(
        &mut self,
        ask: Task,
        stop: &mut watch::Receiver<bool>,
        stop_broken: &mut bool,
        logs: &mut Vec<String>,
    ) -> Result<Option<TaskResult>, Result<BatchOutcome, String>> {
        let mut args: Map = ask.args.into_iter().map(|(k, v)| (k, v.into())).collect();
        args.swap_remove("_async_dir");
        let mut status = self.task.clone();
        status.module = "async_status".into();
        status.async_val = 0;
        status.poll = None;
        let untrusted = std::collections::BTreeSet::new();
        let mut warnings = Vec::new();
        let context = crate::action_plugins::Context {
            args: &args,
            args_untrusted: &untrusted,
            async_val: 0,
            action: &status.module,
            ..self.start.context(self.task, self.item, &mut warnings)
        };
        let mut plugin = crate::action_plugins::start(
            crate::action_plugins::Kind::Bridged("async_status"),
            context,
        );
        let mut displays = Vec::new();
        let ran = run_plugin_item(
            self.link,
            self.relink,
            self.host,
            self.batch_id,
            plugin.as_mut(),
            &status,
            self.item,
            None,
            &[],
            None,
            stop,
            stop_broken,
            logs,
            &mut displays,
        )
        .await
        .map(Some);
        show_displays(self.start, self.host, displays).await;
        ran
    }
}

/// One item of a task an action plugin backs, attempt after attempt under `retries`/`until`.
///
/// Each attempt starts the plugin afresh, so the whole sequence of sub-tasks runs again from its
/// first, and a file the plugin stages is read and sent again: the agent consumed the one the
/// last attempt staged. `until` reads the result the sequence ended with, once `changed_when`
/// and `failed_when` have judged it, which is the rule a module's retry follows. Measured on
/// ansible-core 2.19.12: `retries: 3` with no `until` on a `copy` that succeeds is `attempts=1`,
/// and `retries: 2` on one that fails prints `FAILED - RETRYING ... (1 retries left)` then
/// `(0 retries left)` (ansible-core 2.22) and fails with `"attempts": 2`.
///
/// With no `retry`, one attempt, and the result comes back unjudged, the way the plugin path
/// has always handed it to the reporting loop. `Ok(None)` is a run stopped while it waited
/// between two attempts: nothing more runs, and the item has no result. `lefts` receives each
/// retry line.
#[expect(
    clippy::too_many_arguments,
    reason = "run_plugin_item's arguments, plus the retry plan and the lines it prints"
)]
pub(in crate::executor) async fn run_plugin_attempts<C: AgentChannel, R: Relink<C>>(
    link: &mut C,
    relink: &mut R,
    host: &str,
    batch_id: &mut u64,
    start: &PluginStart<'_>,
    task: &PlayTask,
    item: &Item,
    retry: Option<&Retry>,
    union: Option<&Union>,
    interpreters: &[String],
    asked: Option<&crate::executor::run::interpreter::Asked>,
    stop: &mut watch::Receiver<bool>,
    stop_broken: &mut bool,
    logs: &mut Vec<String>,
    warnings: &mut Vec<String>,
    lefts: &mut Vec<RetryLine>,
) -> Result<Option<TaskResult>, Result<BatchOutcome, String>> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        // The warnings of the attempt whose result is shown, not one copy per attempt.
        warnings.clear();
        let mut displays = Vec::new();
        let ran = {
            let mut plugin =
                crate::action_plugins::start(start.kind, start.context(task, item, warnings));
            run_plugin_item(
                link,
                relink,
                host,
                batch_id,
                plugin.as_mut(),
                task,
                item,
                union,
                interpreters,
                asked,
                stop,
                stop_broken,
                logs,
                &mut displays,
            )
            .await
        };
        show_displays(start, host, displays).await;
        let raw = ran?;
        // A job an action plugin started is waited for as any other, before `until` reads it.
        let raw = if polls(task) {
            let polled = wait_for_job(
                link,
                relink,
                host,
                batch_id,
                start,
                task,
                item,
                raw,
                stop,
                stop_broken,
                logs,
            )
            .await;
            match polled {
                Polled::Done(result) => result,
                Polled::Stopped => return Ok(None),
                Polled::Ended(ended) => return Err(ended),
            }
        } else {
            raw
        };
        let Some(retry) = retry else {
            return Ok(Some(raw));
        };
        match judge_attempt(task, item, raw, attempt, retry, start.templar) {
            Attempt::Done(r) => return Ok(Some(r)),
            // Shown as it happens when a job is waited for: its `ASYNC` lines came out as they
            // were decided, and the reference prints each attempt's retry line before the next.
            // The first item's too: nothing of the task shows before it.
            Attempt::Again(left, failed) if polls(task) || start.first_item => {
                announce_retry(
                    start.tx,
                    host,
                    start.index,
                    crate::executor::prepare::retry_name(task, &item.vars, start.templar),
                    task,
                    left,
                    failed.clone(),
                )
                .await;
                lefts.extend((!polls(task)).then(|| (left, shown(failed))));
            }
            Attempt::Again(left, failed) => lefts.push((left, failed)),
        }
        if let Some(failed) = retry.sleep_failure() {
            return Ok(Some(failed));
        }
        if wait_or_stop(retry.delay, stop, stop_broken).await.is_none() {
            return Ok(None);
        }
    }
}

/// Waits `delay`, or gives up when the run is interrupted, before it or during it. A zero delay
/// still looks at the stop first, so a retry loop with no delay stops between two attempts
/// rather than starting the next one.
pub(in crate::executor) async fn wait_or_stop(
    delay: Duration,
    stop: &mut watch::Receiver<bool>,
    stop_broken: &mut bool,
) -> Option<()> {
    // `sleep` rather than a sum with `now`, which would overflow for a delay that large.
    let sleep = tokio::time::sleep(delay);
    tokio::pin!(sleep);
    loop {
        if *stop.borrow() {
            return None;
        }
        if delay.is_zero() {
            return Some(());
        }
        tokio::select! {
            () = &mut sleep => return Some(()),
            res = stop.changed(), if !*stop_broken => {
                if res.is_err() {
                    *stop_broken = true;
                } else {
                    return None;
                }
            }
        }
    }
}

/// One item of one task, as the agent is asked to run it.
///
/// `python` is the module's half of a payload together with the interpreter chosen for the host
/// this item is going to. The two arrive as one because this is where the wire payload is built,
/// and a payload is only ever built where both halves are in hand: the module's half is the same
/// on every host, the interpreter is not, and one sent under an interpreter nobody chose runs
/// something other than what was asked for.
pub(in crate::executor) fn protocol_task(
    task: &PlayTask,
    item: &Item,
    python: Option<(&ModulePayload, &str)>,
) -> Task {
    let mut args = item.args.clone();
    // The terminal is the controller's to give, never a task's to ask for. `raw` is the one
    // playbook module the reference runs through `ssh -tt`: it sends no stdin.
    args.swap_remove(TTY_KEY);
    if short_name(&task.module) == "raw" {
        args.insert(TTY_KEY.into(), Value::Bool(true));
    }
    shared_session(&mut args, &item.vars);
    // What the reference's `async_status` action plugin adds, whatever the task wrote there.
    if short_name(&task.module) == "async_status" {
        args.insert("_async_dir".into(), Value::from(async_dir(&item.vars)));
    }
    Task {
        only_if: None,
        module: task.module.clone(),
        args: crate::value::to_wire(&with_modes(task, item, args)),
        // An item is not the task: a failing item never stops the ones behind it, exactly as in
        // Ansible. The task's own failure is decided later, by `report_task`, from every item's
        // result.
        ignore_errors: item.ignore_errors.unwrap_or_else(|| task.ignores_errors())
            || task.loop_items.is_some(),
        timeout: task.timeout,
        environment: item.environment.clone(),
        // One payload for every item of the task: a loop varies the arguments, never the
        // module, and the arguments travel outside the blob.
        payload: python.map(|(module, interpreter)| module.under(interpreter)),
        files: Vec::new(),
        force_python: python.is_some_and(|(module, _)| module.force_python),
        job: (task.async_val > 0).then(|| volant_protocol::AsyncJob {
            limit: task.async_val,
            dir: async_dir(&item.vars),
            check_mode: false,
        }),
    }
}

/// The `pipelining` of `ansible.cfg` and the environment, set once before the first play.
static PIPELINING: AtomicBool = AtomicBool::new(false);

pub(crate) fn configured_pipelining(on: bool) {
    PIPELINING.store(on, Ordering::Relaxed);
}

/// The `pipelining` [`configured_pipelining`] set.
pub(crate) fn pipelining_configured() -> bool {
    PIPELINING.load(Ordering::Relaxed)
}

/// Whether the host pipelines: `ansible_ssh_pipelining`, then `ansible_pipelining`, then the
/// configured setting, read as the reference reads a boolean. A templated value is left to the
/// configured one.
fn pipelines(vars: &HostVars) -> bool {
    for name in ["ansible_ssh_pipelining", "ansible_pipelining"] {
        match crate::vars::host_setting(vars, name) {
            Some(Value::Bool(on)) => return *on,
            Some(Value::String(text)) if !Templar::is_template(text) => {
                return crate::config::callback_flag(text);
            }
            Some(Value::Number(n)) => return n.as_f64() == Some(1.0),
            _ => {}
        }
    }
    PIPELINING.load(Ordering::Relaxed)
}

/// `args` with what ansible-core's `_update_module_args` adds for the task's check and diff
/// modes and its `no_log`, sent only when on. Whatever the playbook wrote under those names goes,
/// as the reference overwrites it: a task cannot talk a module out of check mode through its
/// arguments.
pub(in crate::executor::run) fn with_modes(
    task: &PlayTask,
    item: &Item,
    mut args: Map<String, Value>,
) -> Map<String, Value> {
    crate::config::target_args(&item.vars, task.censors(), &mut args);
    for (key, on) in [(CHECK_MODE_ARG, item.check_mode), (DIFF_ARG, item.diff)] {
        args.swap_remove(key);
        if on == Some(true) {
            args.insert(key.into(), Value::Bool(true));
        }
    }
    // The soft limit on open files the reference's module wrapper sets, which `raw` never goes
    // through. A value that is not a whole number is left to the module's defaults.
    args.swap_remove(RLIMIT_NOFILE_ARG);
    if short_name(&task.module) != "raw"
        && let Some(limit) =
            crate::vars::host_setting(&item.vars, "ansible_python_module_rlimit_nofile")
                .and_then(|value| match value {
                    Value::Number(n) => n.as_u64(),
                    Value::String(s) => s.trim().parse().ok(),
                    _ => None,
                })
                .filter(|limit| *limit > 0)
    {
        args.insert(RLIMIT_NOFILE_ARG.into(), Value::from(limit));
    }
    args.swap_remove(MODULE_TMP_ARG);
    if pipelines(&item.vars) {
        args.insert(MODULE_TMP_ARG.into(), Value::Bool(true));
    }
    args
}
