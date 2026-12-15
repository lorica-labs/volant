// SPDX-License-Identifier: GPL-3.0-or-later
//! `unarchive`: an archive read on the controller, or already on the host, extracted by the
//! `unarchive` module.
//!
//! Read off `plugins/action/unarchive.py` of ansible-core 2.19.12 and measured against it:
//! `copy:` is translated to `remote_src` (the two together refused); `src` and `dest` are
//! required; a `creates` that already exists on the host skips the task before anything else is
//! touched; the destination must exist and be a directory; the source is searched, refused if a
//! host named it and `host_named_paths` says so, and read, unless `remote_src`; the module then
//! runs with the task's arguments, `decrypt` removed, and the transferred source in `src`.
//!
//! `creates` and `dest` are host paths the reference expands with a leading `~` before it asks
//! the host anything. Volant refuses one by name instead of expanding it: no measured role writes
//! one, and expanding it correctly needs the host's effective user, a fact this dispatch does not
//! have at hand. `creates`'s existence, a shell test in the reference, is asked with a `stat`
//! here, since a sub-task in this dispatch is always a module of the run's union: a `stat` that
//! fails is read the way that shell test would be, as "not there", never as a task failure.

use std::collections::BTreeSet;

use crate::value::TaskResult;
use crate::value::{Map, Value};

use super::copy::{failing_with, stat, stat_of};
use super::files::{Payload, ansible_bool, check_host_named, not_found, search_paths};
use super::{Context, Plugin, Step, Sub, lost};
use crate::compile::Origin;
use crate::config::HostNamedPaths;
use crate::executor::as_bool_value;

fn flag(args: &Map<String, Value>, name: &str, default: bool) -> bool {
    args.get(name).and_then(as_bool_value).unwrap_or(default)
}

fn text<'a>(args: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    args.get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

pub(super) fn start(ctx: Context<'_>) -> Box<dyn Plugin> {
    match Unarchive::new(&ctx) {
        Ok(plugin) => Box::new(plugin),
        Err(msg) => failing_with(raised(msg)),
    }
}

/// A refusal the plugin raises before the module runs: `changed: false`, and an error block that
/// says `Task failed: ` and the message, with no `Action failed: ` between.
pub(super) fn raised(msg: String) -> TaskResult {
    let mut failed = TaskResult::failed_with(msg.clone());
    failed.0.insert("changed".into(), Value::Bool(false));
    failed.0.insert(
        crate::render::ERROR_KEY.into(),
        Value::from(crate::render::task_failed(&msg)),
    );
    failed
}

enum State {
    Start,
    Creates,
    Dest,
    Module,
}

struct Unarchive {
    /// The task's arguments, `copy` folded into `remote_src` when it was given.
    args: Map<String, Value>,
    dest: String,
    creates: Option<String>,
    remote_src: bool,
    untrusted: BTreeSet<String>,
    host_named_paths: HostNamedPaths,
    origin: Origin,
    playbook_dir: std::path::PathBuf,
    state: State,
}

/// Whether `dest` or `creates` starts with `~`, which this plugin does not expand and
/// ansible-core's does on the host.
pub(super) fn unwritten(ctx: &Context<'_>) -> bool {
    ["dest", "creates"]
        .iter()
        .any(|arg| text(ctx.args, arg).is_some_and(|path| path.starts_with('~')))
}

impl Unarchive {
    fn new(ctx: &Context<'_>) -> Result<Self, String> {
        let mut args = ctx.args.clone();
        let mut remote_src = args.get("remote_src").is_some_and(ansible_bool);
        // The reference's checks, in its order and in its words.
        if let Some(copy) = args.swap_remove("copy") {
            if args.contains_key("remote_src") {
                return Err("parameters are mutually exclusive: ('copy', 'remote_src')".into());
            }
            remote_src = !ansible_bool(&copy);
            args.insert("remote_src".into(), Value::Bool(remote_src));
        }
        let (Some(_), Some(dest)) = (text(&args, "src"), text(&args, "dest")) else {
            return Err("src (or content) and dest are required".into());
        };
        let dest = dest.to_string();
        let creates = text(&args, "creates").map(str::to_string);
        if dest.starts_with('~') || creates.as_deref().is_some_and(|c| c.starts_with('~')) {
            return Err("a '~' path is not supported yet on 'unarchive'".into());
        }
        Ok(Unarchive {
            args,
            dest,
            creates,
            remote_src,
            untrusted: ctx.args_untrusted.clone(),
            host_named_paths: ctx.host_named_paths,
            origin: ctx.origin.clone(),
            playbook_dir: ctx.playbook_dir.to_path_buf(),
            state: State::Start,
        })
    }

    /// The `stat` of `dest`, once the source is known to be there: the reference looks for it after
    /// `creates` and before it asks the host about `dest`.
    fn ask_dest(&mut self) -> Step {
        if !self.remote_src
            && let Err(failure) = self.locate()
        {
            return Step::Done(failure);
        }
        self.state = State::Dest;
        stat(&self.dest, true, true)
    }

    /// The controller file `src` names, or the refusal.
    fn locate(&self) -> Result<std::path::PathBuf, TaskResult> {
        let src = self.args.get("src").and_then(Value::as_str).unwrap_or("");
        if src.contains("://") {
            return Err(raised(format!(
                "Unsupported option, an URI src ({}) is only supported when remote_src is True",
                mask_url(src)
            )));
        }
        check_host_named(
            self.host_named_paths,
            &self.untrusted,
            "src",
            src,
            "files",
            &self.origin,
            &self.playbook_dir,
        )
        .map_err(TaskResult::failed_with)?;
        let searched = search_paths(&self.origin, &self.playbook_dir, "files", src);
        searched
            .iter()
            .find(|p| p.exists())
            .cloned()
            .ok_or_else(|| {
                // Measured on ansible-core 2.22.1: the sentence, then a chain to it with its help.
                let why = not_found(src, &searched);
                let mut failed = TaskResult::failed_with(format!("Task failed: {why}"));
                failed.0.insert(
                    crate::render::CHAIN_KEY.into(),
                    crate::value::json!([crate::render::cause(
                        &why,
                        None,
                        Some(super::files::NOT_FOUND_HELP)
                    )]),
                );
                failed
                    .0
                    .insert(crate::executor::RAISED_KEY.into(), Value::Bool(true));
                failed
            })
    }

    /// The source read locally and staged, or `remote_src` handed the task's `src` as it is.
    fn source_and_send(&mut self) -> Step {
        let mut args = self.args.clone();
        let decrypt = flag(&args, "decrypt", true);
        args.swap_remove("decrypt");
        if self.remote_src {
            self.state = State::Module;
            return Sub::run("unarchive", args);
        }
        let found = match self.locate() {
            Ok(found) => found,
            Err(failure) => return Step::Done(failure),
        };
        let found = &found;
        let src = self.args.get("src").and_then(Value::as_str).unwrap_or("");
        // Named, as `copy` names it, rather than left to the read's own `Is a directory`.
        if found.is_dir() {
            return Step::Done(TaskResult::failed_with(format!(
                "src is a directory, not an archive: {src}"
            )));
        }
        let unreadable =
            |err: std::io::Error| format!("could not read src={}: {err}", found.display());
        let mut payload = match Payload::read(found) {
            Ok(payload) => payload,
            Err(err) => return Step::Done(TaskResult::failed_with(unreadable(err))),
        };
        // A vaulted archive is sent as plain bytes unless `decrypt: false` asks for it as is.
        if let Payload::Bytes(bytes) = &mut payload
            && decrypt
            && crate::vault::is_encrypted(bytes)
        {
            match crate::vault::decrypt(bytes, &crate::vault::run_secrets()) {
                Ok(plain) => *bytes = plain,
                Err(err) => {
                    return Step::Done(TaskResult::failed_with(format!(
                        "could not read src={}: {err}",
                        found.display()
                    )));
                }
            }
        }
        let blob = match payload.blob() {
            Ok(blob) => blob,
            Err(err) => return Step::Done(TaskResult::failed_with(unreadable(err))),
        };
        args.swap_remove("src");
        self.state = State::Module;
        Step::Run(Sub {
            module: "unarchive",
            args,
            files: vec![("src".into(), blob)],
        })
    }
}

/// `url` with its user and password hidden, as ansible-core's `mask_url` prints it.
fn mask_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let (host, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let Some((login, host)) = host.rsplit_once('@') else {
        return url.to_string();
    };
    let hidden = match login.split_once(':') {
        Some(_) => "****:****",
        None => "****",
    };
    format!("{}://{hidden}@{host}{path}", scheme.to_lowercase())
}

/// `{"changed": false, "msg": ..., "skipped": true}`, measured: the reference's
/// `AnsibleActionSkip` registers exactly these three keys.
fn skip(msg: String) -> TaskResult {
    let mut map = Map::new();
    map.insert("changed".into(), Value::Bool(false));
    map.insert("msg".into(), Value::from(msg));
    map.insert("skipped".into(), Value::Bool(true));
    TaskResult(map)
}

impl Plugin for Unarchive {
    fn next(&mut self, last: Option<TaskResult>) -> Step {
        match self.state {
            State::Start => {
                if let Some(creates) = self.creates.clone() {
                    self.state = State::Creates;
                    // Existence only: no sum, no size, the way a shell "does this exist" would
                    // ask for none either.
                    stat(&creates, true, false)
                } else {
                    self.ask_dest()
                }
            }
            State::Creates => {
                let Some(result) = last else {
                    return Step::Done(lost("stat"));
                };
                let exists = !result.failed()
                    && result
                        .0
                        .get("stat")
                        .and_then(|s| s.get("exists"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                if exists {
                    let creates = self.creates.clone().unwrap_or_default();
                    return Step::Done(skip(format!("skipped, since {creates} exists")));
                }
                self.ask_dest()
            }
            State::Dest => {
                let Some(result) = last else {
                    return Step::Done(lost("stat"));
                };
                match stat_of(&self.dest, result) {
                    Ok(found) => {
                        let is =
                            |key: &str| found.get(key).and_then(Value::as_bool).unwrap_or(false);
                        if !is("exists") || !is("isdir") {
                            return Step::Done(raised(format!(
                                "dest '{}' must be an existing dir",
                                self.dest
                            )));
                        }
                        self.source_and_send()
                    }
                    Err(failure) => Step::Done(failure),
                }
            }
            State::Module => Step::Done(last.unwrap_or_else(|| lost("unarchive"))),
        }
    }
}

#[cfg(test)]
mod tests;
