// SPDX-License-Identifier: GPL-3.0-or-later
//! The keywords the strategy reads once for the batch, when they are written as templates.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tokio::sync::watch;

use super::Progress;
use crate::compile::{Compiled, Step};
use crate::executor::prepare::{PlayPlan, host_vars, strategy_reads_as_true};
use crate::executor::{Abort, RunOptions, RunState};
use crate::template::Templar;
use crate::vars::VarStore;

/// What the coordinator needs to render a template for a host: the same pieces a driver renders
/// with, and the list of steps to publish again once the answer is known.
pub(in crate::executor::coordinator) struct Rendering<'a> {
    plan: Arc<PlayPlan>,
    steps: &'a watch::Sender<Arc<Compiled>>,
    templar: Arc<Templar>,
    store: Arc<Mutex<VarStore>>,
    playbook_dir: PathBuf,
    abort: Arc<Abort>,
}

impl<'a> Rendering<'a> {
    pub(in crate::executor::coordinator) fn new(
        plan: &Arc<PlayPlan>,
        steps: &'a watch::Sender<Arc<Compiled>>,
        state: &RunState,
        options: &RunOptions,
    ) -> Self {
        let playbook_dir = state
            .vars
            .lock()
            .expect("vars lock")
            .playbook_dir()
            .to_path_buf();
        Self {
            plan: Arc::clone(plan),
            steps,
            templar: Arc::clone(&state.templar),
            store: Arc::clone(&state.vars),
            playbook_dir,
            abort: Arc::clone(&options.abort),
        }
    }

    /// Reads the `run_once` template of step `at` and publishes the step list again with the
    /// answer written into that step, so every driver and every reader of the list sees one
    /// settled value and the index of no step moves. Returns the step as it now stands, and the
    /// host that runs it when the answer is yes.
    ///
    /// Measured on ansible-core 2.19.12: the linear strategy renders the keyword for each host in
    /// turn and stops at the first host for which it is true, which then runs the task for the
    /// batch. A text that is not a boolean is true there, since only Python's truthiness reads
    /// it; the host that runs the task is the one that fails on it. A template that does not
    /// render answers no here, and fails the task on each host that renders it again.
    ///
    /// The hosts in front of the one that answers yes run the task themselves in the reference,
    /// which this release cannot do: a template that answers differently for the hosts of a batch
    /// ends the run, rather than run the task for hosts the reference runs it for in another way.
    pub(in crate::executor::coordinator) fn settle(
        &self,
        at: usize,
        live: &Progress,
    ) -> Option<(Step, Option<String>)> {
        // The list as it stands now, which another publish may have settled since `step` was read.
        let step = self.steps.borrow().steps.get(at)?.clone();
        let template = step.task.deferred.run_once.as_deref()?;
        if step.task.run_once.is_some() {
            return None;
        }
        let answers = self.answers(&step, "run_once", template, live)?;
        if let Some((host, yes)) = answers
            .iter()
            .find(|(_, yes)| Some(*yes) != answers.first().map(|(_, first)| *first))
        {
            self.abort.raise_with(
                4,
                format!(
                    "'run_once' renders to {} on {} and to {} on {}: a value that differs between the hosts of a batch is not supported yet",
                    !yes, answers[0].0, yes, host
                ),
            );
        }
        let runner = answers
            .iter()
            .find(|(_, yes)| *yes)
            .map(|(host, _)| (*host).clone());
        let settled = self.put(at, |step| step.task.run_once = Some(runner.is_some()))?;
        Some((settled, runner))
    }

    /// Reads the `any_errors_fatal` template of step `at` as [`Self::settle`] reads `run_once`.
    ///
    /// Measured on ansible-core 2.22.1: the first host of the batch decides for all of them, by
    /// Python's truthiness, and a host that reads something else is only warned about.
    pub(in crate::executor::coordinator) fn settle_fatal(&self, at: usize, live: &Progress) {
        let Some(step) = self.steps.borrow().steps.get(at).cloned() else {
            return;
        };
        let Some(template) = step.task.deferred.any_errors_fatal.as_deref() else {
            return;
        };
        if step.task.any_errors_fatal.is_some() {
            return;
        }
        let Some(answers) = self.answers(&step, "any_errors_fatal", template, live) else {
            return;
        };
        let Some(&(_, first)) = answers.first() else {
            return;
        };
        // The strategy stops at the runner of a step that runs once.
        if !step.task.bypasses_host_loop() && answers.iter().any(|(_, answer)| *answer != first) {
            let place = step.task.origin.as_ref().map(crate::render::source_context);
            crate::render::warn_once(&format!(
                "[WARNING]: The value of any_errors_fatal changed on a subsequent host and will be ignored.\n{}\n\nThe value of any_errors_fatal must not change between hosts for the same task.\n\n",
                place.unwrap_or_default()
            ));
        }
        self.put(at, |step| step.task.any_errors_fatal = Some(first));
    }

    /// What `template`, the value of the keyword `key`, is read as for each live host `step` runs
    /// on, in the order of the batch.
    ///
    /// Measured on ansible-core 2.19.12: a template that does not render ends the whole run with
    /// exit 1 and the error at the value, before the task runs for any host.
    fn answers<'l>(
        &self,
        step: &Step,
        key: &str,
        template: &str,
        live: &'l Progress,
    ) -> Option<Vec<(&'l String, bool)>> {
        let rendered: Result<Vec<_>, _> = live
            .live_hosts
            .iter()
            .filter(|host| {
                step.hosts
                    .as_ref()
                    .is_none_or(|only| only.iter().any(|m| m == *host))
            })
            .map(|host| {
                let vars = host_vars(
                    host,
                    &self.plan,
                    &step.task.vars,
                    step.role,
                    step.include_params.as_deref(),
                    live,
                    &self.templar,
                    &self.store,
                    &step.origin,
                    &self.playbook_dir,
                );
                let value = self.templar.render(template, &vars)?;
                Ok((host, strategy_reads_as_true(&value)))
            })
            .collect();
        match rendered {
            Ok(answers) => Some(answers),
            Err(crate::template::TemplateError(why)) => {
                let at = step.task.deferred.origins.get(key);
                let place = at.map(crate::render::source_context).unwrap_or_default();
                self.abort.raise_plain_with(1, format!("{why}\n{place}\n"));
                None
            }
        }
    }

    /// Publishes the step list again with step `at` changed, and returns that step.
    fn put(&self, at: usize, change: impl FnOnce(&mut Step)) -> Option<Step> {
        let mut list = (**self.steps.borrow()).clone();
        let settled = Arc::make_mut(list.steps.get_mut(at)?);
        change(settled);
        let settled = settled.clone();
        self.steps.send_replace(Arc::new(list));
        Some(settled)
    }
}
