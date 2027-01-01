// SPDX-License-Identifier: GPL-3.0-or-later
//! The `-vv` lines about notifications, measured on ansible-core 2.19.12: `Notification for
//! handler X has been saved.` before a changed task's result, and `NOTIFIED HANDLER X for host`
//! once per handler when a host reaches a flush.

use std::sync::Mutex;

use crate::compile::{Compiled, Handler, Step, StepKind};
use crate::executor::Abort;
use crate::executor::prepare::host_vars;
use crate::executor::run::{handler_names, notified_handlers};
use crate::playbook::PlayTask;
use crate::template::Templar;
use crate::value::{TaskResult, Value};
use crate::vars::VarStore;

use super::super::coordinator::{Event, Shade};
use super::Item;
use super::host::Driver;

/// What a host notified and has not run yet.
///
/// Measured on ansible-core 2.22.1: a task saves the name it notifies, and the flush looks up the
/// handlers it stands for, so a role an `include_role` brings in between the two has its handler
/// run. A handler that notifies one has it looked up at once.
///
/// A flush goes over the handlers once, in order, so one that a handler behind it notifies, or
/// that notifies itself, is left for the next flush. So is every handler behind one that failed
/// where a `rescue` took the failure, and that next flush starts behind the failed one: what is in
/// front of it waits for the flush after.
#[derive(Default)]
pub(super) struct Notified {
    names: Vec<String>,
    /// The handlers to run, as indices into `compiled.handlers`, each once.
    handlers: Vec<usize>,
    /// Those the flush under way already went past when they were notified.
    left: Vec<usize>,
    /// The handler that failed in the last flush.
    failed: Option<usize>,
    /// Set while the host goes over the handlers of a flush, to whether the playbook wrote it.
    flush: Option<bool>,
}

impl Notified {
    /// Whether the flush under way runs `handler` on this host.
    pub(super) fn contains(&self, handler: usize) -> bool {
        self.flush.is_some() && self.handlers.contains(&handler) && !self.waits(handler)
    }

    fn waits(&self, handler: usize) -> bool {
        self.failed.is_some_and(|failed| handler <= failed)
    }

    /// Ends the flush under way in front of a step that is no handler's. One that ran `last`
    /// leaves nothing: the host failed before it, and `force_handlers` gives it no other.
    pub(super) fn end_flush(&mut self, step: &Step, last: bool) {
        if matches!(step.kind, StepKind::Handler(_)) || self.flush.take().is_none() {
            return;
        }
        let failed = self.failed.take();
        self.handlers
            .retain(|handler| failed.is_some_and(|failed| *handler <= failed));
        self.handlers.append(&mut self.left);
        if last {
            self.handlers.clear();
        }
    }

    /// Ends the flush under way, if any, at the step that failed. Whether that was the flush that
    /// ends a section: measured on ansible-core 2.22.1, it leaves the host no other,
    /// `force_handlers` or not.
    pub(super) fn failed_at(&mut self, step: &Step) -> bool {
        if let StepKind::Handler(failed) = step.kind {
            let waited = self.failed.replace(failed);
            self.handlers
                .retain(|h| *h > failed || waited.is_some_and(|waited| *h <= waited));
            self.handlers.append(&mut self.left);
        }
        self.flush.take() == Some(false)
    }

    /// Takes what the task at `step` notified.
    pub(super) fn add(&mut self, heard: Heard, step: &Step) {
        match step.kind {
            StepKind::Handler(running) => {
                for handler in heard.handlers {
                    if handler > running {
                        self.handlers.push(handler);
                    } else {
                        self.left.push(handler);
                    }
                }
            }
            _ => self.names.extend(heard.names),
        }
    }

    /// Whether `handler` is notified already, for the one `running` if any.
    fn holds(&self, handler: usize, running: Option<usize>) -> bool {
        let passed = running.is_some_and(|running| handler <= running);
        self.left.contains(&handler)
            || self.handlers.contains(&handler) && (!passed || self.waits(handler))
    }

    /// The handlers `names` stand for that are not notified yet, each once.
    fn look_up(
        &self,
        names: &[String],
        rendered: &[Option<String>],
        running: Option<usize>,
        c: &Compiled,
    ) -> Vec<usize> {
        let mut found = Vec::new();
        for name in names {
            for handler in crate::compile::resolve_notify(c, name, rendered).found {
                if !found.contains(&handler) && !self.holds(handler, running) {
                    found.push(handler);
                }
            }
        }
        found
    }
}

/// What one finished task notified.
#[derive(Default)]
pub(super) struct Heard {
    names: Vec<String>,
    /// For a handler's step, the handlers the names stand for.
    handlers: Vec<usize>,
    /// The lines that say so.
    pub(super) lines: Vec<Event>,
}

/// The `NOTIFIED HANDLER` line, which names the handler as its banner does.
fn notified_line(c: &Compiled, names: &[Option<String>], handler: usize, host: &str) -> String {
    let Handler { task, role, .. } = &c.handlers[handler];
    let own = names[handler].as_ref().unwrap_or(&task.name);
    match role.and_then(|role| c.roles.get(role)) {
        Some(role) => format!("NOTIFIED HANDLER {} : {own} for {host}", role.name),
        None => format!("NOTIFIED HANDLER {own} for {host}"),
    }
}

impl Driver<'_> {
    /// See [`handler_names`]: each name is rendered with the variables of its own handler, which
    /// are not those of the task that notifies when an `include_role` gave each copy its own.
    fn handler_names(
        &self,
        c: &Compiled,
        templar: &Templar,
        store: &Mutex<VarStore>,
    ) -> (Vec<Option<String>>, Vec<(usize, String)>) {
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

    fn line(&self, index: usize, line: String, shade: Shade, banner: bool) -> Event {
        Event::Display {
            host: self.name.to_string(),
            index,
            line,
            shade,
            banner,
        }
    }

    /// What the finished task at `index` notifies, its warnings shown. `None` when a name no
    /// handler answers to ends the run.
    #[expect(
        clippy::too_many_arguments,
        reason = "the task and where its names render"
    )]
    pub(super) async fn hear(
        &self,
        notified: &Notified,
        c: &Compiled,
        (index, task): (usize, &PlayTask),
        items: &[Item],
        results: &[(Option<Value>, TaskResult)],
        (templar, store): (&Templar, &Mutex<VarStore>),
        verbosity: u8,
        abort: &Abort,
    ) -> Option<Heard> {
        let names = || self.handler_names(c, templar, store);
        let notices = notified_handlers(c, task, items, names, results);
        if notices.missing.is_some() {
            // The task's banner is the last line the reference prints.
            self.banner(index).await;
        }
        for message in notices.warnings {
            self.warn(index, message).await;
        }
        if let Some(reason) = notices.missing {
            abort.raise(reason);
            return None;
        }
        let names = notices.names;
        let mut heard = Heard::default();
        if names.is_empty() {
            return Some(heard);
        }
        if let StepKind::Handler(running) = c.steps[index].kind {
            let (rendered, _) = self.handler_names(c, templar, store);
            heard.handlers = notified.look_up(&names, &rendered, Some(running), c);
            for handler in &heard.handlers {
                let line = notified_line(c, &rendered, *handler, self.name);
                // Below `-vv` a callback plugin alone hears it, and it opens no banner.
                let line = self.line(index, line, Shade::Notified, verbosity >= 2);
                heard.lines.push(line);
            }
        } else if verbosity >= 2 {
            // One per item and name as rendered.
            for name in items.iter().flat_map(|i| &i.notify) {
                let line = format!("Notification for handler {name} has been saved.");
                heard.lines.push(self.line(index, line, Shade::Plain, true));
            }
        }
        heard.names = names;
        Some(heard)
    }

    /// Turns the names `notified` saved into the handlers they stand for now, at the flush point
    /// `index`, and says which, in front of the banner of the first one: each once, in the order
    /// the host notified them, a topic standing for each handler that listens to it.
    pub(super) async fn open_flush(
        &self,
        notified: &mut Notified,
        index: usize,
        c: &Compiled,
        templar: &Templar,
        store: &Mutex<VarStore>,
    ) {
        let explicit = !matches!(
            c.steps[index].kind,
            StepKind::Flush {
                explicit: false,
                ..
            }
        );
        notified.flush = Some(explicit);
        if notified.names.is_empty() {
            return;
        }
        let (rendered, _) = self.handler_names(c, templar, store);
        let names = std::mem::take(&mut notified.names);
        let found = notified.look_up(&names, &rendered, None, c);
        for handler in &found {
            let line = notified_line(c, &rendered, *handler, self.name);
            let line = self.line(index, line, Shade::Notified, false);
            let _ = self.tx.send(line).await;
        }
        notified.handlers.extend(found);
    }
}

/// Whether the host sits out the include at `step`: a handler's when it did not notify that
/// handler, any other when it runs for its handlers alone.
pub(super) fn sits_out(step: &Step, notified: &Notified, handlers_only: bool) -> bool {
    match step.kind {
        StepKind::Handler(i) => !notified.contains(i),
        _ => handlers_only,
    }
}
