// SPDX-License-Identifier: GPL-3.0-or-later
//! The `-vv` lines about notifications, measured on ansible-core 2.19.12: `Notification for
//! handler X has been saved.` before a changed task's result, and `NOTIFIED HANDLER X for host`
//! once per handler when a host reaches a flush.

use std::sync::Mutex;

use tokio::sync::mpsc;

use crate::compile::{Compiled, Step, StepKind};
use crate::executor::prepare::host_vars;
use crate::executor::run::handler_names;
use crate::template::Templar;
use crate::vars::VarStore;

use super::super::coordinator::Event;
use super::Item;
use super::host::Driver;

/// What a host notified and has not run yet.
///
/// Measured on ansible-core 2.22.1: a task saves the name it notifies, and the flush looks up the
/// handlers it stands for, so a role an `include_role` brings in between the two has its handler
/// run. A handler that notifies one has it looked up at once.
#[derive(Default)]
pub(super) struct Notified {
    names: Vec<String>,
    /// The handlers of the flush under way, as indices into `compiled.handlers`, in the order
    /// they were found and each once.
    handlers: Vec<usize>,
}

impl Notified {
    pub(super) fn contains(&self, handler: usize) -> bool {
        self.handlers.contains(&handler)
    }

    /// Ends a flush: the handlers it was asked for go, reached or not.
    pub(super) fn end_flush(&mut self) {
        self.handlers.clear();
    }

    /// Takes the names the task at `step` notified.
    pub(super) fn add(
        &mut self,
        names: Vec<String>,
        step: &Step,
        driver: &Driver<'_>,
        c: &Compiled,
        templar: &Templar,
        store: &Mutex<VarStore>,
    ) {
        self.names.extend(names);
        if matches!(step.kind, StepKind::Handler(_)) {
            self.look_up(driver, c, templar, store);
        }
    }

    /// Turns the saved names into the handlers they stand for now.
    pub(super) fn look_up(
        &mut self,
        driver: &Driver<'_>,
        c: &Compiled,
        templar: &Templar,
        store: &Mutex<VarStore>,
    ) {
        if self.names.is_empty() {
            return;
        }
        let (names, _) = driver.handler_names(c, templar, store);
        for name in self.names.drain(..) {
            for handler in crate::compile::resolve_notify(c, &name, &names) {
                if !self.handlers.contains(&handler) {
                    self.handlers.push(handler);
                }
            }
        }
    }
}

impl Driver<'_> {
    /// See [`handler_names`]: each name is rendered with the variables of its own handler, which
    /// are not those of the task that notifies when an `include_role` gave each copy its own.
    pub(super) fn handler_names(
        &self,
        c: &Compiled,
        templar: &Templar,
        store: &Mutex<VarStore>,
    ) -> (Vec<Option<String>>, Vec<String>) {
        handler_names(c, templar, |handler| {
            let live = self.progress.borrow().clone();
            let dir = store
                .lock()
                .expect("vars lock")
                .playbook_dir()
                .to_path_buf();
            host_vars(
                self.name,
                self.plan,
                &handler.task.vars,
                handler.role,
                handler.include_params.as_deref(),
                &live,
                templar,
                store,
                &handler.origin,
                &dir,
            )
        })
    }
}

/// The names a task saved notifications for, one per item and name as rendered, at `-vv` and
/// above; empty when the task notified nothing.
pub(super) fn saved_lines(verbosity: u8, to_notify: &[String], items: &[Item]) -> Vec<String> {
    if verbosity < 2 || to_notify.is_empty() {
        return Vec::new();
    }
    items.iter().flat_map(|i| i.notify.clone()).collect()
}

/// Whether the host sits out the include at `step`: a handler's when it did not notify that
/// handler, any other when it runs for its handlers alone.
pub(super) fn sits_out(step: &Step, notified: &Notified, handlers_only: bool) -> bool {
    match step.kind {
        StepKind::Handler(i) => !notified.contains(i),
        _ => handlers_only,
    }
}

/// Says which handlers `host` has pending, in front of the banner of the first one: each once, in
/// the order the host notified them, a topic standing for each handler that listens to it.
pub(super) async fn announce_notified(
    tx: &mpsc::Sender<Event>,
    host: &str,
    index: usize,
    c: &Compiled,
    notified: &Notified,
) {
    for handler in &notified.handlers {
        let name = &c.handlers[*handler].task.name;
        let _ = tx
            .send(Event::Display {
                host: host.to_string(),
                index,
                line: format!("NOTIFIED HANDLER {name} for {host}"),
                shade: crate::executor::coordinator::Shade::Plain,
                banner: false,
            })
            .await;
    }
}
