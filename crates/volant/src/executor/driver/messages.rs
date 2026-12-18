// SPDX-License-Identifier: GPL-3.0-or-later
//! What a host's driver tells the coordinator about a step besides its results.

use crate::value::TaskResult;
use crate::value::Value;
use std::sync::Arc;
use volant_protocol::modules::short_name;

use crate::executor::coordinator::{Event, MetaEffect, Shade};
use crate::executor::prepare::{Item, render_deferred};
use crate::executor::{Abort, RunOptions};
use crate::playbook::PlayTask;
use crate::render::Dump;
use crate::stats::Outcome;
use crate::template::Templar;
use crate::transport::{ConnectionKeywords, Transport};

use super::Driver;

impl Driver<'_> {
    /// What the helper's `Display` said while a host no agent runs on ran the steps at
    /// `indices`, taken out of each result, which holds it under `_volant_display`: each verbose
    /// line at its level, `<host> ` in front when it names one, and a plain line as it is.
    /// Warnings and deprecations reach the output through the result's own fields.
    pub(super) async fn show_display(
        &self,
        indices: impl Iterator<Item = usize>,
        results: &mut [Vec<Option<TaskResult>>],
    ) {
        for (index, items) in indices.zip(results.iter_mut()) {
            for result in items.iter_mut().flatten() {
                self.show_lines(index, result).await;
            }
        }
    }

    /// The `_volant_display` lines of one result, sent ahead of it.
    pub(super) async fn show_lines(&self, index: usize, result: &mut TaskResult) {
        let Some(Value::Array(events)) = result.0.shift_remove("_volant_display") else {
            return;
        };
        for event in Arc::unwrap_or_clone(events) {
            let Some((line, shade)) = crate::executor::run::display_line(&event) else {
                continue;
            };
            let host = self.name.to_string();
            let event = Event::Display {
                host,
                index,
                line,
                shade,
                banner: true,
            };
            let _ = self.tx.send(event).await;
        }
    }

    /// A `[WARNING]` for this host at the step at `index`, shown even under `no_log`.
    pub(super) async fn warn(&self, index: usize, message: String) {
        let _ = self
            .tx
            .send(Event::Warning {
                host: self.name.to_string(),
                index,
                message,
                censored: false,
            })
            .await;
    }

    /// Opens the `meta` step at `index`: the warning for an action that runs whatever its `when`
    /// says, then the banner. An action nobody has ends the run at the banner, whatever the
    /// `when` says: the reference raises it before it reads the condition. Answers false then.
    pub(super) async fn open_meta(
        &self,
        index: usize,
        task: &PlayTask,
        ignores_when: bool,
        abort: &Abort,
    ) -> bool {
        let action = crate::compile::meta_action(task);
        if ignores_when && !task.when.is_empty() {
            let message = format!("{action} task does not support when conditional");
            self.warn(index, message).await;
        }
        self.banner(index).await;
        if crate::compile::META_ACTIONS.contains(&action) {
            return true;
        }
        let at = task
            .origin
            .as_ref()
            .map(|o| format!("\n{}", crate::render::source_context(o)))
            .unwrap_or_default();
        abort.raise_plain(format!("invalid meta action requested: {action}{at}"));
        false
    }

    /// Loop item `ii` of the step at `index` as the loop reaches it, the rest of its fields
    /// rendered and their warnings shown: see `render_deferred`.
    pub(super) async fn reach_item<'i>(
        &self,
        index: usize,
        task: &PlayTask,
        items: &'i mut [Item],
        ii: usize,
        templar: &Templar,
    ) -> &'i Item {
        for message in render_deferred(task, self.plan, templar, self.name, &mut items[ii], ii) {
            self.warn(index, message).await;
        }
        &items[ii]
    }

    /// What the coordinator prints over the step at `index` before it runs: its name as rendered
    /// for this host, when it is a template, and the banner itself when the step `runs` now.
    pub(super) async fn starting(
        &self,
        index: usize,
        spoken: Option<(String, Option<String>)>,
        runs: bool,
    ) {
        let host = self.name.to_string();
        let (spoken, warning) = spoken.unzip();
        if let Some(name) = spoken {
            let host = host.clone();
            let _ = self.tx.send(Event::Named { host, index, name }).await;
        }
        if runs {
            let _ = self.tx.send(Event::Started { host, index }).await;
        }
        if let Some(warning) = warning.flatten() {
            self.warn(index, warning).await;
        }
        let compiled = self.plan.steps();
        if let Some(step) = compiled.steps.get(index) {
            for warning in crate::collection::reached(&step.task, &compiled.search) {
                self.warn(index, warning).await;
            }
        }
    }

    /// The connection the step at `index` runs over on `target`, and the `-vvv` redirect lines
    /// resolving its name gave, printed under that step as the reference prints them.
    pub(super) async fn reach(
        &self,
        index: usize,
        target: &str,
        vars: &(dyn crate::vars::HostSettings + Sync),
        options: &RunOptions,
        keywords: &ConnectionKeywords,
    ) -> anyhow::Result<Transport> {
        let resolved = Transport::for_task(target, vars, &options.defaults, keywords);
        for line in options.defaults.names.take_lines(target) {
            let _ = self
                .tx
                .send(Event::Display {
                    host: self.name.to_string(),
                    index,
                    line,
                    shade: Shade::Verbose(3),
                    banner: true,
                })
                .await;
        }
        resolved
    }

    /// The line the reference prints from `-vvv` before it looks for an interpreter, so it shows
    /// even when the connection then fails.
    pub(super) async fn discovering(&self, index: usize) {
        let _ = self
            .tx
            .send(Event::Display {
                host: self.name.to_string(),
                index,
                line: format!("<{}> Attempting python interpreter discovery.", self.name),
                shade: Shade::Verbose(3),
                banner: true,
            })
            .await;
    }

    /// Tells the coordinator this host is done with the step at `index`.
    pub(super) async fn task_done(&self, index: usize) {
        self.passed(index);
        let _ = self
            .tx
            .send(Event::TaskDone {
                host: self.name.to_string(),
                index,
            })
            .await;
    }

    /// Tells the coordinator what the `meta` action at `index` asks of the batch.
    pub(super) async fn meta(&self, index: usize, effect: MetaEffect) {
        let (done, carried_out) = tokio::sync::oneshot::channel();
        let _ = self
            .tx
            .send(Event::Meta {
                host: self.name.to_string(),
                index,
                effect,
                done,
            })
            .await;
        // A host alone in its batch has no barrier to hold it: its next step would read the facts
        // a `clear_facts` is still on its way to clear, and a gather behind it could be cleared.
        let _ = carried_out.await;
    }

    /// The line of a `meta` whose condition did not hold, with the words the reference gives it
    /// at `-v`, or the censored line under `no_log`. It is no result the recap counts: measured, a skipped `meta` adds nothing.
    pub(super) async fn meta_skipped(
        &self,
        index: usize,
        action: &str,
        role: Option<&str>,
        censored: bool,
    ) {
        let host = self.name;
        let held = format!("{action} conditional evaluated to False");
        let (msg, why) = match action {
            "flush_handlers" => (
                action.to_string(),
                format!("{held}, not running handlers for {host}"),
            ),
            "clear_facts" => (
                action.to_string(),
                format!("{held}, not clearing facts and fact cache for {host}"),
            ),
            "clear_host_errors" => (
                action.to_string(),
                format!("{held}, not clearing host error state for {host}"),
            ),
            "end_batch" => (
                action.to_string(),
                format!("{held}, continuing current batch"),
            ),
            "end_play" => (action.to_string(), format!("{held}, continuing play")),
            "end_host" => (
                format!("end_host conditional evaluated to false, continuing execution for {host}"),
                format!("{held}, continuing execution for {host}"),
            ),
            // The reference's sentence runs the two halves together, and so does this.
            _ => (
                action.to_string(),
                format!(
                    "{held}continuing role {} for {host}",
                    role.unwrap_or_default()
                ),
            ),
        };
        self.meta_said(index, &why).await;
        let mut result = TaskResult::default();
        result.0.insert("msg".into(), Value::from(msg));
        result.0.insert("skipped".into(), Value::Bool(true));
        result.0.insert("skip_reason".into(), Value::from(why));
        let _ = self
            .tx
            .send(Event::Result {
                host: host.to_string(),
                index,
                label: None,
                outcome: Outcome::Skipped,
                result,
                dump: Dump::No,
                show: true,
                counts: false,
                censored,
                delegate: None,
                error: None,
                task_origin: None,
            })
            .await;
    }

    /// The `META: <what it did>` line a `meta` the playbook wrote prints at `-vv`, measured on
    /// ansible-core 2.19.12: the reason it was skipped, or what it did.
    pub(super) async fn meta_said(&self, index: usize, header: &str) {
        let _ = self
            .tx
            .send(Event::Display {
                host: self.name.to_string(),
                index,
                line: format!("META: {header}"),
                shade: Shade::Verbose(2),
                banner: true,
            })
            .await;
    }

    /// Asks for the banner of the step at `index`.
    pub(super) async fn banner(&self, index: usize) {
        let _ = self
            .tx
            .send(Event::Banner {
                host: self.name.to_string(),
                index,
            })
            .await;
    }
}

/// What a `meta` that ran says it did, in the reference's words.
pub(super) fn meta_done(action: &str, host: &str, role: Option<&str>) -> String {
    match action {
        "end_host" => format!("ending play for {host}"),
        "end_batch" => "ending batch".to_string(),
        "end_play" => "ending play".to_string(),
        "clear_facts" => "facts cleared".to_string(),
        "clear_host_errors" => "cleared host errors".to_string(),
        "refresh_inventory" => "inventory successfully refreshed".to_string(),
        "reset_connection" => "reset connection".to_string(),
        "end_role" => format!("ending role {} for {host}", role.unwrap_or_default()),
        other => other.to_string(),
    }
}

/// How the reference's callback cleans this task's result lines.
pub(super) fn dump_of(task: &PlayTask) -> Dump {
    match short_name(&task.module) {
        "debug" => Dump::Debug,
        "setup" | "gather_facts" => Dump::Setup,
        _ => Dump::No,
    }
}
