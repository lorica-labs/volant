// SPDX-License-Identifier: GPL-3.0-or-later
//! What each ask of the helper becomes on the host, and what the host answers.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::value::TaskResult;
use crate::value::{Value, json};
use volant_protocol::modules::short_name;

use super::super::wrapper::WRAPPER;
use super::super::{Kind, Step, Sub, is_gone};
use super::helpers::{command_reply, failure_or, plain_path, raw, write_private};
use super::{Bridged, Pending};
use crate::bridge::{Ask, BridgeError, Reply, TmpOp};
use crate::executor::PARSED_KEY;

/// The answer to a plugin that asks for a module the run carries no payload for. The helper's
/// `NOT_CARRIED` is the same text.
const NOT_CARRIED: &str = "\u{0}not carried";

/// `step` as the connection user, as the reference's connection does what a plugin asks of it.
fn plain(step: Step) -> Step {
    Step::Plain(Box::new(step))
}

impl Bridged {
    /// A module run from its wrapper shows what the reference's connection shows of it.
    fn show(&self, text: &str) {
        if Kind::Bridged(self.name) == WRAPPER {
            crate::transport::trace::action_line(&self.remote_addr, text);
        }
    }

    /// The step an ask becomes, or the reply it gets without one.
    #[expect(clippy::too_many_lines)]
    pub(super) fn step_for(&mut self, ask: Ask) -> Result<(Step, Pending), Reply> {
        match ask {
            Ask::Module {
                name,
                args,
                files,
                job,
            } => {
                if !files.is_empty() {
                    return Err(Reply::Error(
                        "a module staging controller files is not supported yet in an action plugin"
                            .into(),
                    ));
                }
                if let Some(reason) = super::super::facts_modules::missing(&name) {
                    return Err(Reply::Error(format!("\u{0}plugin:{reason}")));
                }
                let short = short_name(&name);
                let builtin = !name.contains('.')
                    || name.starts_with("ansible.builtin.")
                    || name.starts_with("ansible.legacy.");
                // A collection plugin's module is named whole; a builtin one by its short name.
                // `async_status` is the agent's own, which any plugin polls the jobs it started
                // with.
                let module = self
                    .modules
                    .iter()
                    .find(|m| **m == name)
                    .or_else(|| {
                        builtin
                            .then(|| self.modules.iter().find(|m| **m == short))
                            .flatten()
                    })
                    .or_else(|| (builtin && short == "async_status").then_some(&"async_status"))
                    // The agent's own modules need no payload, so any plugin may run them:
                    // measured, a local plugin running the `shell` action runs `command`.
                    .or_else(|| {
                        builtin
                            .then(|| volant_protocol::modules::native(short))
                            .flatten()
                            .map(|m| &m.name)
                    })
                    // Its payload was not built before the run: the helper runs it over the
                    // link with ansible-core's own code.
                    .ok_or_else(|| Reply::Error(NOT_CARRIED.into()))?;
                let Value::Object(mut args) = args else {
                    return Err(Reply::Error("the module arguments are not a mapping".into()));
                };
                // The plugin runs the module, not the `async_status` action around it.
                if *module == "async_status" {
                    Arc::make_mut(&mut args).insert("_volant_module_only".into(), Value::Bool(true));
                }
                let sub = Sub {
                    module,
                    args: Arc::unwrap_or_clone(args),
                    files: Vec::new(),
                };
                // The ping of a host that is rebooting is the plugin's to retry: a link that
                // goes under it is an error the plugin sees, as the reference's connection
                // failure is, and the next ask is made over a fresh link.
                let step = match (self.name, self.stale, job) {
                    (_, _, Some(limit)) => Step::RunJob { sub, limit },
                    ("wait_for_connection", true, None) => Step::Reconnect {
                        timeout: Duration::from_secs(60).min(
                            self.deadline.saturating_duration_since(Instant::now()),
                        ),
                        probe: sub,
                        wait: Duration::ZERO,
                        attempt: Some(self.connect_timeout),
                    },
                    ("wait_for_connection", false, None) => Step::RunDropping(sub),
                    _ => Step::Run(sub),
                };
                Ok((step, Pending::Module))
            }
            // A `sudoable` command goes over the task's link, which is the escalated one when the
            // task escalates. A `sudoable=False` one (the plugin's housekeeping) runs as the
            // connection user, over a link that does not escalate.
            Ask::Command {
                cmd,
                stdin,
                sudoable,
            } => {
                if stdin.is_some() {
                    return Err(Reply::Error(
                        "Connection.exec_command with input is not supported yet".into(),
                    ));
                }
                self.show(&format!("EXEC {cmd}"));
                let mut args = raw(cmd);
                // With no stdin and `sudoable`, the reference sends the command through `ssh -tt`.
                if !sudoable {
                    return Ok((plain(Sub::run("raw", args)), Pending::Command));
                }
                args.insert("_volant_tty".into(), Value::Bool(true));
                Ok((Sub::run("raw", args), Pending::Command))
            }
            Ask::PutFile {
                local,
                remote,
                mode,
            } => {
                let shown = local.display().to_string();
                self.show(&format!("PUT {shown} TO {remote}"));
                let bytes = std::fs::read(&local)
                    .map_err(|err| Reply::Error(format!("could not read {shown}: {err}")))?;
                Ok((
                    plain(Step::PutFile {
                        bytes,
                        remote,
                        mode,
                    }),
                    Pending::PutFile,
                ))
            }
            Ask::FetchFile { .. } => Err(Reply::Error(
                "Connection.fetch_file is not supported yet in an action plugin".into(),
            )),
            Ask::Tmp(TmpOp::Make { remote_user: Some(user) }) => Err(Reply::Error(format!(
                "a temporary directory made as the user {user} is not supported yet"
            ))),
            Ask::Tmp(TmpOp::Make { remote_user: None }) => Ok((
                plain(Sub::run(
                    "raw",
                    raw("umask 77 && mkdir -p ~/.ansible/tmp && mktemp -d ~/.ansible/tmp/ansible-tmp-XXXXXXXXXX".into()),
                )),
                Pending::MakeTmp,
            )),
            Ask::Tmp(TmpOp::Remove { path }) => {
                if !self.tmps.contains(&path) {
                    return Err(Reply::Error(format!(
                        "the temporary directory {path} was not made for this action"
                    )));
                }
                Ok((
                    plain(Sub::run("raw", raw(format!("rm -f -r '{path}'")))),
                    Pending::RemoveTmp(path),
                ))
            }
            // The helper renders a variable when the plugin reads it, so it is told whether every
            // template of the host is one a render may take: if not, its variables are only data.
            Ask::HostVar { host } => Err(Reply::Value(self.hostvars.get(&host).map_or(
                Value::Null,
                |entry| {
                    json!({
                        "vars": crate::vars::settled(entry),
                        "trusted": entry.all_templates_trusted(),
                    })
                },
            ))),
            Ask::Vaulted { path } => Err(self.decrypted(&path)),
        }
    }

    /// The reply to a plugin that reads the vaulted controller file `path`: a plain copy under the
    /// same file name, in a private directory removed with the action.
    fn decrypted(&mut self, path: &Path) -> Reply {
        let secrets = crate::vault::run_secrets();
        if secrets.is_empty() {
            return Reply::Value(Value::Null);
        }
        let mut copy = || -> std::io::Result<Reply> {
            let Ok(plain) = crate::vault::decrypt(&std::fs::read(path)?, &secrets) else {
                return Ok(Reply::Value(Value::Bool(false)));
            };
            let dir = tempfile::tempdir()?;
            let copy = dir.path().join(path.file_name().unwrap_or_default());
            write_private(&copy, &plain)?;
            let shown = crate::python::crossing::path_in(&copy.display().to_string());
            self.vaulted.push(dir);
            Ok(Reply::Value(Value::from(shown)))
        };
        copy().unwrap_or_else(|err| {
            Reply::Error(format!("could not decrypt {}: {err}", path.display()))
        })
    }

    /// The reply a sub-task's result makes to the ask it answered.
    pub(super) fn reply_for(&mut self, pending: Pending, last: Option<TaskResult>) -> Reply {
        let Some(result) = last else {
            return Reply::Error("the controller lost the host's answer".into());
        };
        match pending {
            Pending::Module if self.name == "wait_for_connection" && is_gone(&result) => {
                self.stale = true;
                failure_or(&result, Value::Null)
            }
            Pending::Module => {
                self.stale = false;
                let mut result = result.0;
                // The plugin reads the key as `_execute_module` names it, and may keep the
                // module's result inside its own.
                if let Some(parsed) = result.shift_remove(PARSED_KEY) {
                    result.insert("ansible_parsed".into(), parsed);
                }
                Reply::Value(Value::from(result))
            }
            Pending::Command => command_reply(&result),
            Pending::PutFile => failure_or(&result, Value::Null),
            Pending::MakeTmp => match command_reply(&result) {
                Reply::Value(value) if value["rc"] == 0 => {
                    let path = value["stdout"]
                        .as_str()
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    if !plain_path(&path) {
                        return Reply::Error(format!(
                            "failed to resolve remote temporary directory: the host answered {path:?}"
                        ));
                    }
                    self.tmps.push(path.clone());
                    Reply::Value(Value::from(path))
                }
                Reply::Value(value) => Reply::Error(format!(
                    "failed to create a remote temporary directory: {}",
                    value["stderr"].as_str().unwrap_or_default().trim()
                )),
                error @ Reply::Error(_) => error,
            },
            Pending::RemoveTmp(path) => match command_reply(&result) {
                Reply::Value(value) if value["rc"] == 0 => {
                    self.tmps.retain(|p| *p != path);
                    Reply::Value(Value::Null)
                }
                Reply::Value(value) => Reply::Error(
                    value["stderr"]
                        .as_str()
                        .unwrap_or_default()
                        .trim()
                        .to_string(),
                ),
                error @ Reply::Error(_) => error,
            },
            Pending::Sweep => Reply::Value(Value::Null),
        }
    }

    /// The item's result from what the helper ended with.
    pub(super) fn result_of(&self, outcome: Result<Value, BridgeError>) -> TaskResult {
        match outcome {
            Ok(Value::Object(map)) => {
                // The helper's marks of a raised skip or failure, which the judge reads, and of
                // an unreachable result the plugin returned rather than raised.
                // And `_ansible_no_log`, which an action plugin sets on its own result to have it
                // shown censored, and `_ansible_verbose_always`, which has its body shown at every
                // verbosity as `debug`'s: measured, the reference honours both.
                let raised: Vec<&str> = [
                    crate::executor::RAISED_SKIP,
                    crate::executor::RAISED_FAIL,
                    "_volant_returned",
                    "_ansible_no_log",
                    crate::render::VERBOSE_ALWAYS,
                ]
                .into_iter()
                .filter(|key| map.get(*key).is_some_and(|v| v != &Value::Bool(false)))
                .collect();
                // The helper's own keys: the text the driver shows after the task's warnings, the
                // error that gathers others, which the error block frames (see `settle_failure`),
                // and the variables the plugin gave its host.
                let kept: Vec<(String, Value)> = [
                    crate::executor::DEPRECATION_TEXT,
                    "_volant_cause",
                    crate::executor::HOST_VARIABLES_KEY,
                ]
                .into_iter()
                .filter_map(|key| Some((key.to_string(), map.get(key)?.clone())))
                .collect();
                // What `Display` said over a link the helper owns, which the driver shows.
                let display = map.get("_volant_display").cloned();
                // Over a link the helper owns, ansible-core discovered the interpreter itself and
                // its action put the fact on the result, as under `TaskExecutor`.
                let discovered = display
                    .as_ref()
                    .and_then(|_| map.get("ansible_facts")?.as_object())
                    .map(|facts| {
                        facts
                            .iter()
                            .filter(|(key, _)| key.starts_with("discovered_interpreter_"))
                            .map(|(key, value)| (key.clone(), value.clone()))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let mut result = TaskResult(Arc::unwrap_or_clone(map));
                crate::executor::drop_internal_keys(&mut result);
                if let Some(parsed) = result.0.shift_remove("ansible_parsed") {
                    result.0.insert(PARSED_KEY.into(), parsed);
                }
                if let Some(Value::Object(facts)) = result.0.get_mut("ansible_facts") {
                    Arc::make_mut(facts).extend(discovered);
                }
                for key in raised {
                    result.0.insert(key.into(), Value::Bool(true));
                }
                result.0.extend(kept);
                if let Some(display) = display {
                    result.0.insert("_volant_display".into(), display);
                }
                result
            }
            Ok(other) => TaskResult::failed_with(format!(
                "the action plugin '{}' answered {other} rather than a result",
                self.name
            )),
            Err(BridgeError::Helper(_)) if Instant::now() >= self.deadline => {
                TaskResult::timed_out(self.timeout.unwrap_or(0))
            }
            Err(err) => TaskResult::failed_with(err.to_string()),
        }
    }

    /// One removal of a directory left behind, as the connection user that made it.
    pub(super) fn sweep_step(path: &str) -> Step {
        plain(Step::Run(Self::sweep(path)))
    }

    /// One removal of a directory left behind, as a sub-task.
    pub(super) fn sweep(path: &str) -> Sub {
        Sub {
            module: "raw",
            args: raw(format!("rm -f -r '{path}'")),
            files: Vec::new(),
        }
    }
}
