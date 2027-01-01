// SPDX-License-Identifier: GPL-3.0-or-later
//! Native modules. Each one takes Ansible's argument names and returns Ansible's result shape.
//! The list of names lives in `volant_protocol::modules`; this table maps each name to code.

pub mod async_status;
pub mod command;
mod glob;
pub mod raw;
pub mod shell;

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Map, Value};
use volant_protocol::modules::{
    ArgStatus, CHECK_MODE_ARG, DIFF_ARG, INJECT_INVOCATION_ARG, MODULE_TMP_ARG, ModuleSpec,
    NO_LOG_ARG, REMOTE_TMP_ARG, RLIMIT_NOFILE_ARG, SELINUX_SPECIAL_FS_ARG, SOURCE_NAME_ARG,
    SYSLOG_FACILITY_ARG, TRACEBACKS_ARG, arg_bool, short_name,
};
use volant_protocol::{ExecPath, Ran, StagedFile, Task, TaskResult};

use crate::natives::{self, NativeRun};

/// The internal argument a Python module reads its own name from.
const MODULE_NAME_ARG: &str = "_ansible_module_name";

/// Outcome of running one task.
pub enum Run {
    Done(TaskResult),
    /// The controller cancelled the batch while this task was running.
    Cancelled,
}

/// What a module is given besides its own arguments: everything the task keywords decided and
/// the module itself never reads out of `args`.
///
/// One struct rather than a growing argument list, so a keyword added to it reaches every module
/// through one signature instead of touching each of them again.
#[derive(Debug, Default, Clone)]
pub struct Context {
    /// Seconds the module gets before it is killed (Ansible's `timeout`).
    pub timeout: Option<Duration>,
    /// Variables the module's process runs with, added to the ones the agent inherited
    /// (Ansible's `environment`).
    pub environment: BTreeMap<String, String>,
    /// The interpreter the task's Python payload names, for a native that has to run what the
    /// module would have run under it. `None` for a task without a payload.
    pub interpreter: Option<String>,
    /// The agent's `remote_tmp`, where a native keeps whatever the module would keep there.
    pub remote_tmp: String,
    /// The task runs in check mode: report what would change, change nothing.
    pub check_mode: bool,
    /// The soft limit on open files the module starts with, when the task asks for one.
    pub rlimit_nofile: Option<u64>,
    /// The warning the module gives when it needs a temporary directory, as the reference's
    /// would have made `remote_tmp` to hold it: see [`crate::made_tmp`].
    pub made_tmp: Option<String>,
    /// The user to make a missing `remote_tmp` as before the module does: see
    /// [`crate::made_tmp::maker`].
    pub tmp_maker: Option<u32>,
}

impl Context {
    /// The moment the task's `timeout` ends, counted from now. `None` for a task with no
    /// `timeout`, and for one too long for the clock to count to: that never expires.
    pub fn deadline(&self) -> Option<std::time::Instant> {
        self.timeout
            .and_then(|timeout| std::time::Instant::now().checked_add(timeout))
    }
}

/// The function signature every native module implements.
type ModuleFn = fn(&Map<String, Value>, &Context, &dyn Fn() -> bool) -> Run;

/// A native module: its shared spec and the function that runs it.
pub struct Module {
    pub spec: &'static ModuleSpec,
    pub run: ModuleFn,
}

pub const MODULES: &[Module] = &[
    async_status::MODULE,
    command::MODULE,
    raw::MODULE,
    shell::MODULE,
];

/// `args` as a Python module reads them: with the arguments the agent took out for its own
/// modules put back, and the name `AnsibleModule` calls itself in its messages, `Unsupported
/// parameters for (ping) module`. The reference's action sets that to the task's action, and
/// without it the module names its own file, `basic.py`.
fn for_python(
    args: &Map<String, Value>,
    [check_mode, diff, no_log, invocation]: [bool; 4],
    python_only: &[Option<(String, Value)>],
    module: &str,
) -> Map<String, Value> {
    let mut flagged = args.clone();
    for (key, on) in [
        (CHECK_MODE_ARG, check_mode),
        (DIFF_ARG, diff),
        (NO_LOG_ARG, no_log),
        (INJECT_INVOCATION_ARG, invocation),
    ] {
        if on {
            flagged.insert(key.into(), Value::Bool(true));
        }
    }
    flagged.extend(python_only.iter().flatten().cloned());
    flagged
        .entry(MODULE_NAME_ARG)
        .or_insert_with(|| Value::String(module.to_string()));
    flagged
}

/// Runs a task, and says which code ran it. `Ran::micros` is left at 0 for the caller, which
/// times the whole of this call.
pub fn run(task: &Task, cancelled: &dyn Fn() -> bool) -> (Run, Ran) {
    let name = short_name(&task.module);
    let mut args = task.args.clone();
    let check_mode = args.remove(CHECK_MODE_ARG) == Some(Value::Bool(true));
    let diff = args.remove(DIFF_ARG) == Some(Value::Bool(true));
    let no_log = args.remove(NO_LOG_ARG) == Some(Value::Bool(true));
    let invocation = args.remove(INJECT_INVOCATION_ARG) == Some(Value::Bool(true));
    let pipelined = args.remove(MODULE_TMP_ARG) == Some(Value::Bool(true));
    let python_only = [
        REMOTE_TMP_ARG,
        SYSLOG_FACILITY_ARG,
        SELINUX_SPECIAL_FS_ARG,
        TRACEBACKS_ARG,
    ]
    .map(|key| args.remove(key).map(|value| (key.to_string(), value)));
    let rlimit_nofile = args
        .remove(RLIMIT_NOFILE_ARG)
        .and_then(|n| n.as_u64())
        .filter(|n| *n > 0);
    let mut context = Context {
        // `timeout: 0` sets no deadline, as the reference's alarm does.
        timeout: task.timeout.filter(|t| *t > 0).map(Duration::from_secs),
        environment: task.environment.clone(),
        check_mode,
        rlimit_nofile,
        ..Context::default()
    };
    let mut ran = ran_natively();
    // A task that carries a payload is a Python module, and the name it goes by is the
    // reference's rather than this table's: `ping` is a module here and a payload there, so the
    // payload decides before the name is looked up at all.
    if let Some(payload) = &task.payload {
        context.interpreter = Some(payload.interpreter.clone());
        context.remote_tmp = crate::blobs::remote_tmp();
        if task.job.is_none() {
            context.made_tmp = crate::made_tmp::warning(&context.remote_tmp, pipelined);
        }
        context.tmp_maker = crate::made_tmp::maker(pipelined);
        ran.path = ExecPath::Python;
        // The module the payload resolved to, not the name the playbook wrote: a bare `stat`
        // under a play's `collections:` can be another collection's module, and only the
        // reference's own builtin has a native.
        let native = payload
            .module_fqn
            .strip_prefix("ansible.modules.")
            .and_then(natives::find)
            .filter(|native| native.enabled && !task.force_python);
        // The Python module shows its arguments itself, without the secret ones.
        let native = native.filter(|_| !invocation);
        // A native that changes the host hands a task in check or diff mode back to its Python
        // module, which says what it would change and how, as the reference's does.
        let native = match native.and_then(|n| natives::mode_hand_back(n, check_mode, diff)) {
            Some(reason) => {
                ran.path = ExecPath::Fallback;
                ran.reason = Some(reason.to_string());
                None
            }
            None => native,
        };
        let run = staged(args, &task.files, |args| {
            if let Some(native) = native {
                // A plugin's sub-task says what name the Python module reports, which is no
                // argument of a native's.
                let mut own = args.clone();
                own.remove(MODULE_NAME_ARG);
                match natives::run(native, &own, &context, cancelled) {
                    NativeRun::Done(mut result) => {
                        ran.path = ExecPath::Native;
                        result.0.shift_remove("invocation");
                        return Run::Done(module_result(result.0));
                    }
                    NativeRun::Cancelled => return Run::Cancelled,
                    NativeRun::Fallback(reason) => {
                        ran.path = ExecPath::Fallback;
                        ran.reason = Some(reason);
                    }
                }
            }
            let flagged = for_python(
                args,
                [check_mode, diff, no_log, invocation],
                &python_only,
                &task.module,
            );
            let (run, timing) = crate::python::run(payload, &flagged, &context, cancelled);
            ran.fork_micros = timing.fork;
            ran.import_micros = timing.import;
            ran.module_micros = timing.module;
            run
        });
        crate::made_tmp::settle(&run, context.made_tmp.as_deref());
        return (run, ran);
    }
    if !task.files.is_empty() {
        return (
            Run::Done(TaskResult::failed_with(format!(
                "the module {name} cannot take staged files"
            ))),
            ran,
        );
    }
    let mut run = of_the_agent(name, &args, &context, cancelled);
    if let Run::Done(result) = &mut run
        && !invocation
    {
        result.0.shift_remove("invocation");
    }
    (run, ran)
}

/// Runs the agent's own module `name`.
fn of_the_agent(
    name: &str,
    args: &Map<String, Value>,
    context: &Context,
    cancelled: &dyn Fn() -> bool,
) -> Run {
    match MODULES.iter().find(|m| m.spec.name == name) {
        Some(module) => {
            if let Some(msg) = unsupported_parameters(module.spec, args) {
                // `AnsibleModule` fails it with `changed: false`, measured.
                let mut failed = TaskResult::failed_with(msg);
                failed.0.insert("changed".into(), Value::Bool(false));
                Run::Done(failed)
            } else if let Some(msg) = refused_argument(module.spec, args) {
                Run::Done(TaskResult::failed_with(msg))
            } else {
                (module.run)(args, context, cancelled)
            }
        }
        None => Run::Done(TaskResult::failed_with(format!(
            "The module {name} is not available on the agent yet"
        ))),
    }
}

/// What a task the agent answered by itself reports: no Python, no time measured yet.
pub fn ran_natively() -> Ran {
    Ran {
        path: ExecPath::Native,
        reason: None,
        micros: 0,
        fork_micros: None,
        import_micros: None,
        module_micros: None,
    }
}

/// A module's own result as the task's: ansible-core's `TaskExecutor._execute` fills in a
/// missing `changed` and nothing more, whichever code wrote the result, the Python module or
/// the native standing in for it.
pub fn module_result(mut result: Map<String, Value>) -> TaskResult {
    result.shift_remove(crate::python::AS_TEXT);
    if !AS_WRITTEN.load(std::sync::atomic::Ordering::Relaxed) && !result.contains_key("changed") {
        result.insert(volant_protocol::MODULE_END.into(), Value::Bool(true));
        result.insert("changed".into(), Value::Bool(false));
    }
    TaskResult(result)
}

/// Set in the process that runs an `async` job: the reference's wrapper writes the module's
/// output to the status file as it is, with no `changed` added, measured on ansible-core 2.19.12.
pub static AS_WRITTEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Runs `module` with each of the task's files taken out of the connection's staging directory
/// and named in its
/// arguments, then removes whatever the module left of them.
///
/// A file that cannot be staged fails the task before the module starts, and the files already
/// staged are removed all the same. Removal runs whatever the module did - succeeded, failed or
/// was cancelled - and a file that is already gone is the ordinary case, since `copy` moves its
/// source.
///
/// Written for a list, used with one: every action plugin sub-task stages a single `src`. With
/// several, a refusal stops at the first file it cannot take, and the files after it stay
/// untaken in the connection's own directory, which goes when the connection does.
fn staged(
    mut args: Map<String, Value>,
    files: &[StagedFile],
    module: impl FnOnce(&Map<String, Value>) -> Run,
) -> Run {
    let remote_tmp = crate::blobs::remote_tmp();
    // The controller's, which no module takes: what the staged `src` is to be called.
    let source_name = args.remove(SOURCE_NAME_ARG);
    let source_name = source_name.as_ref().and_then(Value::as_str);
    let mut paths = Vec::new();
    let mut refused = None;
    for file in files {
        let taken = crate::blobs::take(&remote_tmp, &file.blob).and_then(|at| {
            match source_name.filter(|_| file.arg == "src") {
                Some(name) => crate::blobs::named(at, name),
                None => Ok(at),
            }
        });
        match taken {
            Ok(path) => {
                args.insert(
                    file.arg.clone(),
                    Value::String(path.to_string_lossy().into_owned()),
                );
                paths.push(path);
            }
            Err(err) => {
                refused = Some(format!(
                    "staging file {} for '{}': {err}",
                    file.blob, file.arg
                ));
                break;
            }
        }
    }
    let mut run = match refused {
        Some(msg) => Run::Done(TaskResult::failed_with(msg)),
        None => module(&args),
    };
    for path in paths {
        let removed = std::fs::remove_file(&path);
        // The directory `named` made, once it is empty; the connection's end removes the rest.
        if let Some(dir) = path
            .parent()
            .filter(|dir| dir.extension() == Some("d".as_ref()))
        {
            let _ = std::fs::remove_dir(dir);
        }
        match removed {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                // A staged file that outlives its task may hold a rendered secret, so failing to
                // remove it is the task's failure rather than a note nobody reads. A cancelled
                // task has no result left to carry it, so it goes to stderr, which the agent
                // inherits from the controller's terminal.
                let msg = format!("removing staged file {}: {err}", path.display());
                match &mut run {
                    Run::Done(result) => *result = TaskResult::failed_with(msg),
                    Run::Cancelled => eprintln!("volant-agent: {msg}"),
                }
            }
            _ => {}
        }
    }
    run
}

/// The reference's own answer for an argument it does not have, word for word, or `None` when
/// every argument is one it has.
///
/// This is the second of the two refusals, and the one that belongs to the reference rather than
/// to this engine. An argument the reference has and this release drops is named by the
/// pre-flight, before anything connects; an argument **nobody** has is a mistake the reference
/// already answers, so it is answered here, at the same moment and in the same words - measured
/// on ansible-core 2.19.12 through `args:`, which is the path that validates at all.
///
/// The module is named `ansible.legacy.command` for `shell` too, because the reference executes
/// `shell` with the `command` module. `raw` reaches no module and validates nothing, which is why
/// the name is what decides here rather than the argument list being empty.
fn unsupported_parameters(spec: &ModuleSpec, args: &Map<String, Value>) -> Option<String> {
    let module = spec.validated_as?;
    let mut unknown: Vec<&str> = args
        .keys()
        .map(String::as_str)
        .filter(|key| !spec.args.iter().any(|a| a.name == *key))
        .collect();
    if unknown.is_empty() {
        return None;
    }
    unknown.sort_unstable();
    let supported: Vec<&str> = spec.args.iter().map(|a| a.name).collect();
    Some(format!(
        "Unsupported parameters for ({module}) module: {}. Supported parameters include: {}.",
        unknown.join(", "),
        supported.join(", ")
    ))
}

/// The pre-flight's refusal, arriving late because the value did not exist when the pre-flight
/// ran, or `None` when nothing in the task asks for what this release cannot do.
///
/// This is the **first** of the two refusals, not the second: an argument the reference has and
/// this release does not act on. `check_arguments` names it before the first connection whenever
/// it can read the value, and it cannot read a template - which is rendered per host, long after
/// the pre-flight is over - so it lets one through rather than refusing on a guess. Here the value
/// exists, so the same list gives the same answer, and the argument no longer reaches a module
/// that would drop it and report the task green. It also answers for a task spliced in by a
/// dynamic include, which no pre-flight pass ever sees.
///
/// The sentence says where it came from, so the two refusals stay apart on the operator's screen:
/// this one is a release that is missing something, the other is a name that exists nowhere.
fn refused_argument(spec: &ModuleSpec, args: &Map<String, Value>) -> Option<String> {
    args.iter().find_map(|(key, value)| {
        let ArgStatus::Refused(guard) = spec.args.iter().find(|a| a.name == key.as_str())?.status
        else {
            return None;
        };
        if let Some(refused) = guard
            && arg_bool(value) != Some(refused)
        {
            return None;
        }
        let with = guard.map(|v| format!(" with '{v}'")).unwrap_or_default();
        Some(format!(
            "argument '{key}' is not supported yet{with} on '{}'. The host renders this value, so the check before the run could not read it.",
            spec.name
        ))
    })
}

#[cfg(test)]
mod tests;
