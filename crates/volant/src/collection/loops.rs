// SPDX-License-Identifier: GPL-3.0-or-later
//! The `with_<lookup>` loops whose lookup only the controller's ansible-core can place.

use std::sync::{Arc, PoisonError};

use volant_protocol::modules::include_module;

use super::{Resolved, canonical};
use crate::bridge::{Bridge, BridgeError, PluginKind};
use crate::compile::Compiled;
use crate::playbook::{Located, PlayTask};

/// Where a task's `with_<lookup>` key was written, among its `value_origins`.
pub(crate) const LOOP_KEY: &str = "loop.key";

/// The name after the `with_` of `task`, unless it is a lookup `ansible.builtin` ships, which has
/// a row in the keyword table. A collection's lookup, one a `lookup_plugins/` directory holds and
/// a name that is none of them look alike until ansible-core is asked.
pub(super) fn lookup_named(task: &PlayTask) -> Option<&str> {
    task.loop_with.as_deref().filter(|name| {
        crate::keywords::task_keyword(&format!("with_{}", canonical(name))).is_none()
    })
}

/// The reference's error for the `with_<name>` of `task` when no lookup has that name: the key is
/// read as an attribute of the task, and the task has none of that name. Measured on ansible-core
/// 2.22.1: an include names its own class and points at the statement, any other task points at
/// the key.
fn invalid_attribute(task: &PlayTask, name: &str, handler: bool) -> anyhow::Error {
    let include = include_module(&task.module);
    let class = match (include, handler) {
        (Some(true), true) => "HandlerTaskInclude",
        (Some(true), false) => "TaskInclude",
        (Some(false), _) => "IncludeRole",
        (None, true) => "Handler",
        (None, false) => "Task",
    };
    let mut message = format!("'with_{name}' is not a valid attribute for a {class}");
    let origin = if include.is_some() {
        task.origin.as_ref()
    } else {
        message.push_str("\nThis error can be suppressed as a warning using the \"invalid_task_attribute_failed\" configuration");
        task.value_origins.get(LOOP_KEY)
    };
    match origin {
        Some(origin) => anyhow::Error::new(Located {
            message,
            origin: origin.clone(),
            help: None,
        }),
        None => anyhow::anyhow!(message),
    }
}

impl Resolved {
    /// Asks `bridge` about the lookup of each `with_<lookup>` loop of `play` that has not been
    /// asked about yet. With `invalid_task_attribute_failed` off a name nothing answers to leaves
    /// its task without the loop, and a warning.
    ///
    /// # Errors
    /// The reference's error for the first name that is no lookup, or the helper's own.
    pub(crate) fn settle_loops(
        &self,
        play: &mut Compiled,
        bridge: Option<&Bridge>,
    ) -> anyhow::Result<()> {
        // The reference loads a play's handlers in front of its tasks.
        for handler in &mut play.handlers {
            if !self.names_a_lookup(&handler.task, true, bridge)? {
                drop_loop(&mut handler.task);
            }
        }
        for step in &mut play.steps {
            if !self.names_a_lookup(&step.task, false, bridge)? {
                drop_loop(&mut Arc::make_mut(step).task);
            }
        }
        Ok(())
    }

    fn names_a_lookup(
        &self,
        task: &PlayTask,
        handler: bool,
        bridge: Option<&Bridge>,
    ) -> anyhow::Result<bool> {
        let Some(name) = lookup_named(task) else {
            return Ok(true);
        };
        let known = || self.lookups.lock().unwrap_or_else(PoisonError::into_inner);
        if known().contains(name) {
            return Ok(true);
        }
        match bridge.map(|bridge| bridge.resolve(PluginKind::Lookup, name)) {
            Some(Ok(())) => {
                known().insert(name.to_string());
                Ok(true)
            }
            Some(Err(BridgeError::NotFound(_))) | None => {
                if crate::playbook::invalid_attribute_failed() {
                    return Err(invalid_attribute(task, name, handler));
                }
                crate::render::warn_once(&format!(
                    "[WARNING]: Ignoring invalid attribute: with_{name}\n"
                ));
                Ok(false)
            }
            Some(Err(err)) => Err(anyhow::anyhow!(err.to_string())),
        }
    }
}

fn drop_loop(task: &mut PlayTask) {
    task.loop_with = None;
    task.loop_items = None;
}
