// SPDX-License-Identifier: GPL-3.0-or-later
//! `package`: the host's package manager names the module that runs.
//!
//! Read off `plugins/action/package.py` of ansible-core 2.19.12 and measured against it. The
//! manager is `use:` unless it is `auto`, then the `ansible_package_use` variable, then
//! `ansible_facts.pkg_mgr` of the host the module runs on, then a `setup` filtered to that one
//! fact, run again for every task and never kept.
//!
//! The name a host reports is engine input and is never compiled: it is only looked up in
//! [`modules_for`]'s closed list. The worst a host can do is have another builtin backend run,
//! which the reference lets it do as well, and never a module the run did not put in its union.

use std::collections::BTreeSet;

use crate::value::TaskResult;
use crate::value::{Map, Value};
use volant_protocol::modules::short_name;

use super::{
    Context, Kind, Plugin, Step, Sub, fact, gathered, lost, modules_for, setup_failed, setup_for,
};
use crate::collection::{Resolved, defaults_for};
use crate::template::Templar;
use crate::vars::{HostVars, host_setting};

/// The `module_defaults` of the module `package` or `service` picks on the host. The task's
/// arguments were laid over those of the action it names, not of this module.
pub(super) struct Chosen<'a> {
    layers: &'a [Value],
    resolved: &'a Resolved,
    templar: &'a Templar,
    vars: &'a HostVars,
}

impl<'a> Chosen<'a> {
    pub(super) fn of(ctx: &Context<'a>) -> Self {
        Chosen {
            layers: ctx.module_defaults,
            resolved: ctx.resolved,
            templar: ctx.templar,
            vars: ctx.item_vars,
        }
    }

    /// Lays `args` over the defaults of `module`, as `_apply_action_arg_defaults` does in
    /// ansible-core 2.22.1. A default that does not render fails the task.
    pub(super) fn under(
        &self,
        module: &str,
        args: &mut Map<String, Value>,
    ) -> Result<(), TaskResult> {
        if self.layers.is_empty() {
            return Ok(());
        }
        // The values go to the module and are rendered here only, whatever they read.
        let mut untrusted = BTreeSet::new();
        let mut defaults = defaults_for(
            module,
            &|name| self.resolved.action(name),
            self.layers,
            &self.resolved.groups(),
            &mut |key, value| {
                crate::executor::render_default(self.templar, self.vars, key, value, &mut untrusted)
                    .map_err(|err| err.0)
            },
        )
        .map_err(TaskResult::failed_with)?;
        defaults.extend(std::mem::take(args));
        *args = defaults;
        Ok(())
    }
}

enum State {
    Start,
    Setup,
    Module(&'static str),
}

pub(super) struct Package<'a> {
    args: &'a Map<String, Value>,
    running_vars: &'a HostVars,
    defaults: Chosen<'a>,
    state: State,
}

impl<'a> Package<'a> {
    pub(super) fn new(ctx: Context<'a>) -> Self {
        Package {
            defaults: Chosen::of(&ctx),
            args: ctx.args,
            running_vars: ctx.running_vars,
            state: State::Start,
        }
    }

    /// The module a manager's name picks, with the arguments less `use`, or the reference's own
    /// refusal when no module of the union carries that name.
    fn dispatch(&mut self, name: &str) -> Step {
        // `setup` is in the union for the question, and is never an answer to it.
        let Some(module) = modules_for(Kind::Package)
            .iter()
            .copied()
            .find(|m| *m != "setup" && *m == short_name(name))
        else {
            return Step::Done(super::unarchive::raised(format!(
                "Could not find a matching action for the \"{name}\" package manager."
            )));
        };
        let mut args = self.args.clone();
        args.swap_remove("use");
        if let Err(failed) = self.defaults.under(module, &mut args) {
            return Step::Done(failed);
        }
        self.state = State::Module(module);
        Sub::run(module, args)
    }
}

/// A value that names a manager, which `auto` does not.
fn named(value: Option<&str>) -> Option<&str> {
    value.filter(|v| *v != "auto")
}

impl Plugin for Package<'_> {
    fn next(&mut self, last: Option<TaskResult>) -> Step {
        match self.state {
            State::Start => {
                let chosen = named(self.args.get("use").and_then(Value::as_str))
                    .or_else(|| {
                        named(
                            host_setting(self.running_vars, "ansible_package_use")
                                .and_then(Value::as_str),
                        )
                    })
                    .or_else(|| named(fact(self.running_vars, "pkg_mgr")));
                if let Some(name) = chosen {
                    self.dispatch(name)
                } else {
                    self.state = State::Setup;
                    setup_for("ansible_pkg_mgr")
                }
            }
            State::Setup => {
                let Some(facts) = last else {
                    return Step::Done(lost("setup"));
                };
                if facts.failed() {
                    return Step::Done(setup_failed(facts, "package"));
                }
                match named(gathered(&facts, "ansible_pkg_mgr")) {
                    Some(name) => self.dispatch(name),
                    None => Step::Done(TaskResult::failed_with(
                        "Could not detect a package manager. Try using the \"use\" option.",
                    )),
                }
            }
            // The module's result is the task's, as it is: measured, a `package` task registers
            // exactly what `apt` returned.
            State::Module(module) => Step::Done(last.unwrap_or_else(|| lost(module))),
        }
    }
}
