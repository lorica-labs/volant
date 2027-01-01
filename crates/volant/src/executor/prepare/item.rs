// SPDX-License-Identifier: GPL-3.0-or-later
//! One task prepared for one host, and the keywords rendered along the way.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::value::TaskResult;
use crate::value::{Map, Value};

use crate::action_plugins::Kind;
use crate::playbook::{PlayTask, python_repr};
use crate::python::ModulePayload;
use crate::render::ansible_json;
use crate::template::{Templar, TemplateError};
use crate::transport::{ConnectionKeywords, Escalation};
use crate::vars::HostVars;

use super::display;
use super::loops::loop_options;

/// The head of a task whose arguments a plugin failed to render, then the action in quotes:
/// `Finalization of task args for 'ansible.builtin.debug' failed: Error while resolving value
/// for 'msg': The lookup plugin 'x' failed: …`, measured on ansible-core 2.19.12.
pub(in crate::executor) const FINALIZING: &str = "Finalization of task args for ";

/// A task rendered for one host: what to do with it.
pub(in crate::executor) enum Prepared {
    /// Every item (or the single non-loop item) had a false `when`: results are ready. No
    /// delegate travels with it: measured on ansible-core 2.19.12, a task a `when` left out
    /// prints `skipping: [h1]` with no arrow, because it never reached the delegate.
    Skipped(Vec<Item>),
    /// `set_fact` or `debug`: run on the controller. A `delegate_to` changes nothing about
    /// where it runs - measured, a delegated `debug` still runs here - so the delegate travels
    /// only as the name the line shows. A looped `set_fact` whose items render as the loop
    /// reaches them brings what the earlier items set (`carry_on`).
    Local(Vec<Item>, Option<String>, Option<Box<super::carry::Carry>>),
    /// Send to the agent, one `Task` per item, over a link running as this task's escalated
    /// user. Escalation belongs to the task rather than to an item: it decides which agent on
    /// the host the whole task talks to, so every item of a loop shares it.
    ///
    /// The host is the delegate when the task has one, and that is the host the link is opened
    /// to, keyed by, and reused from: measured on ansible-core 2.19.12, a task delegated away
    /// from a host nothing can reach runs perfectly well, so the delegating host's own
    /// connection is never opened for it. The delegate travels with its own effective
    /// variables, which are what its connection is built from; the task's own host needs none
    /// here, since every item already carries them.
    Remote(
        Vec<Item>,
        Option<Box<Escalation>>,
        Option<Box<(String, HostVars)>>,
        /// Present when this task is a Python module: the module's half of the payload every
        /// item of it runs with. One per task rather than one per item, because the module is
        /// the task's, not the item's - a loop varies the arguments, never the module.
        ///
        /// The module's half only. The interpreter is the host's, and this is built before a
        /// link to that host exists, so what would go in that field here is a guess; the wire
        /// payload is assembled where the chosen interpreter is in hand. A payload carrying an
        /// interpreter nobody chose is a module running under something other than what was
        /// asked for, so it is made unrepresentable rather than filled in later.
        ///
        /// `None` for every task this release runs today: a module that needs a payload is
        /// refused before the first connection, so nothing reaches here carrying one until the
        /// driver has a union blob to name.
        ///
        /// Boxed because it is three strings and a map against the two pointers of the variant
        /// beside it, and every `Prepared` a run builds - one per task and per host, payload or
        /// not - would otherwise be that size. Clippy's `large_enum_variant` is denied here and
        /// says so; unboxing it is not a simplification.
        Option<Box<ModulePayload>>,
        /// Present when an action plugin this release runs backs the task. Such a task carries
        /// no payload of its own: the sub-tasks the plugin asks for each carry theirs.
        Option<Kind>,
        /// The task's `remote_user`, `port` and `connection`, rendered: they decide the link
        /// together with the host's own variables, and a task that differs ends the batch.
        Box<ConnectionKeywords>,
    ),
}

impl Prepared {
    /// The items of the task, whichever way it goes.
    pub(in crate::executor) fn items(&self) -> &[Item] {
        match self {
            Self::Skipped(items) | Self::Local(items, ..) | Self::Remote(items, ..) => items,
        }
    }
}

/// The `false_condition` of a skipped task: a literal `when: false` stays the boolean YAML read.
/// A quoted `"False"` cannot be told apart from it, which is the ceiling of this.
pub(super) fn false_condition(condition: &str) -> Value {
    if condition == "False" {
        Value::Bool(false)
    } else {
        Value::from(condition.to_string())
    }
}

/// The start of the message a `loop_control` field that fails to render or convert reports.
pub(super) const KEYWORD_ERROR: &str = "Error processing keyword ";

/// The text a task that dies before it runs reports: the reference's `Task failed: ` prefix,
/// except on a keyword error, which it states as it is.
pub(in crate::executor) fn failure_text(err: &TemplateError) -> String {
    // A task keyword read as a boolean is worded with the prefix, measured for `check_mode`.
    let task_keyword = ["check_mode", "diff", "ignore_errors"]
        .iter()
        .any(|key| err.0.starts_with(&format!("{KEYWORD_ERROR}'{key}'")));
    if (err.0.starts_with(KEYWORD_ERROR) && !task_keyword)
        || err.0.starts_with(NOTIFY_FAILED)
        || err.0.starts_with("Task failed: ")
        || err.0 == super::loops::OMIT_SCALAR
        || err.0.starts_with(super::loops::NOT_A_LIST)
        || is_loop_lookup_failure(err)
    {
        err.0.clone()
    } else {
        format!("Task failed: {}", err.0)
    }
}

/// A `with_` loop whose lookup raised. Measured on ansible-core 2.19.12: the message is the
/// plugin's own sentence with no `Task failed: ` in front, and the error block shows
/// `Origin: <unknown>` and the expression `invoke_lookup()` where a task's place would be.
pub(in crate::executor) fn is_loop_lookup_failure(err: &TemplateError) -> bool {
    err.0.starts_with("The lookup plugin '") && err.0.contains("' failed: ")
}

/// The result of a task that dies before it runs, worded as [`failure_text`] words it.
pub(in crate::executor) fn failed_result(task: &PlayTask, err: &TemplateError) -> TaskResult {
    let mut result = TaskResult::failed_with(failure_text(err));
    super::mark_unread(task, Some(err), &mut result);
    if is_loop_lookup_failure(err) {
        result
            .0
            .insert(crate::render::ERROR_KEY.into(), Value::from(err.0.clone()));
        result.0.insert(
            crate::render::UNKNOWN_KEY.into(),
            Value::from("invoke_lookup()"),
        );
    }
    result
}

/// [`failed_result`] with the chain of its error block: `err` failed a task before it ran, and
/// `keyword` says whether it was one of its keywords.
///
/// The reference's own prefix is on the `msg`. Measured: a failing `when` reports `Task failed:
/// Error while evaluating conditional: ...`, so a playbook testing `'Task failed' in result.msg`
/// must still see it. `failed_when` does not get it: there the reference leaves `msg` empty and
/// fills `failed_when_result`.
pub(in crate::executor) fn unrun_result(
    task: &PlayTask,
    err: &TemplateError,
    keyword: bool,
) -> TaskResult {
    use super::undefined::{conditional_causes, mark_keyword};
    let mut result = failed_result(task, err);
    // A keyword that did not render fails the task as an unchanged one, `run_once` apart.
    // Arguments that did not render fail the task as an unchanged one as well.
    if (keyword && !err.0.contains("'run_once'")) || err.0.starts_with(FINALIZING) {
        result.0.insert("changed".into(), Value::Bool(false));
    }
    if let Some(causes) = crate::executor::debugger::causes(task, &err.0)
        .or_else(|| crate::executor::driver::throttle_causes(task, &err.0))
        .or_else(|| conditional_causes(task, &err.0))
        .or_else(|| super::undefined_causes(task, &err.0))
    {
        result.0.insert(crate::render::CHAIN_KEY.into(), causes);
    } else if let Some(detail) = err.0.strip_prefix("Task failed: ")
        && detail.starts_with(NOTIFY_FAILED.trim_start_matches("Task failed: "))
    {
        // Measured: one cause, the keyword's sentence at where its value was written.
        let at = task.value_origins.get("notify");
        result.0.insert(
            crate::render::CHAIN_KEY.into(),
            crate::value::json!([crate::render::cause(detail, at, None)]),
        );
    }
    mark_keyword(task, err, &mut result);
    let traceback = Value::from("(traceback unavailable)");
    result.0.insert("exception".into(), traceback);
    result
}

/// The pause the loop `items` belong to waits between two of them, if it has one.
pub(in crate::executor) fn pause_of(
    task: &PlayTask,
    items: &[Item],
    templar: &Templar,
) -> Option<std::time::Duration> {
    let first = items.first()?;
    loop_options(task, &first.vars, templar).ok()?.pause
}

/// One loop item (or the whole task when there is no loop), rendered.
pub(in crate::executor) struct Item {
    /// The loop element, present only for loops.
    pub(in crate::executor) element: Option<Value>,
    pub(in crate::executor) label: Option<String>,
    pub(in crate::executor) args: Map<String, Value>,
    /// The arguments whose render read a value that came from a managed host. Only the ones the
    /// engine reads back as source text consult it; everything else treats an argument as the
    /// data it is and ships it to the agent.
    pub(in crate::executor) args_untrusted: BTreeSet<String>,
    /// The tags of what each argument rendered to, kept for a `set_fact` only.
    pub(in crate::executor) args_tags: crate::tags::TagMap,
    /// Variables in force for this item, for `changed_when`, `failed_when` and local modules.
    pub(in crate::executor) vars: HostVars,
    /// The variables the module runs with, this item's layers merged and rendered. Per item
    /// rather than per task because a layer's values are templates and may name the loop
    /// variable.
    pub(in crate::executor) environment: BTreeMap<String, String>,
    /// Set when `when` was false: the skip result to report.
    pub(in crate::executor) skipped: Option<TaskResult>,
    /// The task's `ignore_errors` as rendered for this item, when it was written as a template
    /// and the item was not skipped. The readers fall back to the task's keyword without it.
    pub(in crate::executor) ignore_errors: Option<bool>,
    /// The task's `check_mode` and `diff` as rendered for this item: a keyword written as a
    /// template is rendered per item, and an item a `when` left out renders neither.
    pub(in crate::executor) check_mode: Option<bool>,
    pub(in crate::executor) diff: Option<bool>,
    /// A `set_fact`'s keys as rendered, once: see `run::set_fact_names`. Each entry is the key as
    /// written, the name it rendered to, and whether that name holds a managed host's value.
    pub(in crate::executor) set_fact_names: std::sync::OnceLock<Result<Vec<FactName>, TaskResult>>,
    /// The handler names the task's `notify` rendered to for this item, empty for an item a `when`
    /// left out.
    pub(in crate::executor) notify: Vec<String>,
    /// The warning of a `loop_control.label` that failed to render: the reference renders the
    /// label after the item ran, and the item's result carries the warning.
    pub(in crate::executor) label_error: Option<String>,
    /// Set until the loop reaches an item whose arguments and keywords wait for it: see
    /// [`super::render_deferred`].
    pub(in crate::executor) deferred: bool,
    /// The deprecations printed while the item was rendered, which its result registers.
    pub(in crate::executor) deprecations: Vec<Value>,
    /// Set when the item reads the items before it.
    pub(in crate::executor) previous: Option<Arc<super::Previous>>,
    /// How this item escalates, when it differs from the task's: measured on ansible-core
    /// 2.19.12, `become: "{{ item }}"` over `[true, false]` runs the first item as root and the
    /// second as the connecting user, so the item runs over a link of its own.
    pub(in crate::executor) escalation: Option<Option<Escalation>>,
    /// Where this item runs, when that differs from the task's other items: measured on
    /// ansible-core 2.19.12, `delegate_to: "{{ item }}"` over `[h2, h3]` runs each item on its
    /// own host, `changed: [h1 -> h2] => (item=h2)` then `[h1 -> h3]`.
    pub(in crate::executor) delegate: Option<Box<ItemDelegate>>,
}

/// The host one item delegates to when the task's items do not agree on one.
pub(in crate::executor) struct ItemDelegate {
    /// `None` for an item that runs on the task's own host.
    pub(in crate::executor) name: Option<String>,
    /// Whether that name came from a managed host.
    pub(in crate::executor) data: bool,
    /// The host the task runs for, which names the shared connection to the delegate.
    pub(in crate::executor) host: String,
    /// The connection to that host, for an item sent to an agent, or why none was resolved.
    pub(in crate::executor) transport: Option<Result<crate::transport::Transport, String>>,
}

/// What an item whose fields failed to render reports once the loop reaches it. Measured on
/// ansible-core 2.19.12, the message always opens with `Task failed: `, a keyword's included,
/// and an argument's error block opens with the finalization itself rather than with `Task
/// failed.`: `Task failed: Finalization of task args for 'ansible.builtin.debug' failed.` at the
/// task, then the value's own error at the value.
pub(super) fn item_failure(task: &PlayTask, err: &TemplateError) -> TaskResult {
    let message = if err.0.starts_with("Task failed: ") {
        err.0.clone()
    } else {
        format!("Task failed: {}", err.0)
    };
    let mut result = TaskResult::failed_with(message);
    super::mark_unread(task, Some(err), &mut result);
    result.0.insert("changed".into(), Value::Bool(false));
    result
        .0
        .insert("exception".into(), "(traceback unavailable)".into());
    use crate::executor::prepare::undefined::{conditional_causes, finalization_causes};
    // A `when` or a keyword that failed is chained as for a task with no loop: `Task failed.` at
    // the task, then the sentence at the value.
    if let Some(causes) = conditional_causes(task, &err.0) {
        result.0.insert(crate::render::CHAIN_KEY.into(), causes);
    } else if let Some(Value::Array(mut causes)) = finalization_causes(task, &err.0) {
        // A head that already leads the block stays; a plain one becomes the lead.
        if let Some(head) = Arc::make_mut(&mut causes).first_mut()
            && head.get("lead").is_none()
            && let Some(text) = head.get("msg").and_then(Value::as_str)
        {
            *head = crate::render::lead(&format!("Task failed: {text}"));
        }
        result
            .0
            .insert(crate::render::CHAIN_KEY.into(), Value::Array(causes));
    }
    result
}

/// One rendered `set_fact` key: the key as written, the name it rendered to, and whether that
/// name holds a managed host's value.
pub(super) type FactName = (String, String, bool);

/// One task's `environment`, layer by layer: the play's, then each block's, then the task's,
/// each rendered against this item's variables and merged over the ones before it.
///
/// Measured on ansible-core 2.19.12: a layer that does not render to a mapping warns on stderr
/// and is skipped while the task still runs, and the layers around it stay in force. Values are
/// what Python's `str()` makes of them - `42` is `"42"`, `true` is `"True"`, `null` is `"None"`.
///
/// The warning goes into `warnings` rather than onto the terminal: `prepare` runs inside a host
/// driver, and every line a task puts on the terminal belongs on the coordinator's queue, where
/// the `no_log` policy can see it.
pub(super) fn environment_for(
    task: &PlayTask,
    vars: &HostVars,
    templar: &Templar,
    warnings: &mut Vec<String>,
) -> Result<BTreeMap<String, String>, TemplateError> {
    let mut out = BTreeMap::new();
    for layer in &task.environment {
        // The reference's own prefix for a keyword that cannot be rendered, measured: an
        // undefined variable in an `environment:` fails the task with
        // `Task failed: Error processing keyword 'environment': ...`.
        let keyword = |e: TemplateError| {
            TemplateError(format!("Error processing keyword 'environment': {}", e.0))
        };
        // A mapping's values are rendered one by one, and one that reads an undefined
        // `ansible_env` is left out, as `Task._post_validate_environment` leaves it for any task.
        let rendered = match layer {
            Value::Object(map) => {
                let mut kept = Map::new();
                for (key, value) in map.iter() {
                    let written = |_: &str| crate::template::written_at(key, value.as_str()?);
                    match crate::template::placing(value.as_str(), &written, || {
                        templar.render_value(value, vars)
                    }) {
                        Ok(value) => drop(kept.insert(key.clone(), value)),
                        Err(e) if e.is_undefined() && e.0.contains("ansible_env") => {}
                        Err(e) => return Err(keyword(e)),
                    }
                }
                Value::from(kept)
            }
            _ => templar.render_value(layer, vars).map_err(keyword)?,
        };
        // A list of mappings is merged in order, as the reference merges its layers. Measured on
        // ansible-core 2.19.12: an entry or a value that is `omit` is left out.
        let omit = crate::vars::omit_token();
        let maps: Option<Vec<Map<String, Value>>> = match rendered {
            Value::Object(map) => Some(vec![Arc::unwrap_or_clone(map)]),
            Value::Array(items)
                if items
                    .iter()
                    .all(|item| item.is_object() || item.as_str() == Some(omit)) =>
            {
                Some(
                    Arc::unwrap_or_clone(items)
                        .into_iter()
                        .filter_map(|item| match item {
                            Value::Object(map) => Some(Arc::unwrap_or_clone(map)),
                            _ => None,
                        })
                        .collect(),
                )
            }
            _ => None,
        };
        let Some(maps) = maps else {
            // The raw stack of layers, not the rendered one. Measured on ansible-core 2.19.12
            // with a `no_log` task whose `environment` is `"{{ secret }}"`: the warning reads
            // `could not parse environment value, skipping: ['{{ secret }}']` - brackets
            // included, because the whole list is reported, and unrendered, so the secret never
            // reaches the line. Reporting the rendered value instead put it there.
            warnings.push(format!(
                "could not parse environment value, skipping: {}",
                python_repr(&Value::from(task.environment.clone()))
            ));
            continue;
        };
        for (k, v) in maps.into_iter().flatten() {
            if v.as_str() != Some(omit) {
                out.insert(k, environment_value(&v));
            }
        }
    }
    Ok(out)
}

/// The handler names one item's `notify` renders to. Measured on ansible-core 2.19.12: a template
/// that fails fails the task with `Error processing keyword 'notify': ...` before the module
/// runs; a rendered list notifies each of its names; a number or boolean is looked up as the text
/// `str()` makes of it, so `{{ 5 }}` finds no handler called `5`. A mapping makes the reference
/// crash, and is refused here.
/// The reference names the variable a keyword template read and found missing, bare. The engine
/// cannot say which one, so a template that is nothing but `{{ name }}` is worded here and any
/// other keeps the engine's sentence.
pub(in crate::executor) fn undefined_name(template: &str, detail: String) -> String {
    let inner = template
        .trim()
        .strip_prefix("{{")
        .and_then(|t| t.strip_suffix("}}"))
        .map(str::trim);
    match inner {
        Some(name)
            if detail.starts_with("The task includes an option with an undefined variable.")
                && !name.is_empty()
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') =>
        {
            format!("'{name}' is undefined")
        }
        _ => detail,
    }
}

/// How the message of a `notify` that fails to render starts: the reference's `Task failed: ` and
/// the keyword, which [`failure_text`] leaves alone.
pub(in crate::executor) const NOTIFY_FAILED: &str =
    "Task failed: Error processing keyword 'notify': ";

pub(super) fn notify_for(
    task: &PlayTask,
    vars: &HostVars,
    templar: &Templar,
) -> Result<Vec<String>, TemplateError> {
    let keyword = |detail: String| TemplateError(format!("{NOTIFY_FAILED}{detail}"));
    let mut names = Vec::new();
    for entry in &task.notify {
        let rendered = if Templar::is_template(entry) {
            templar
                .render(entry, vars)
                .map_err(|e| keyword(undefined_name(entry, e.0)))?
        } else {
            Value::from(entry.clone())
        };
        let list = match rendered {
            Value::Array(list) => Arc::unwrap_or_clone(list),
            one => vec![one],
        };
        for name in list {
            names.push(match name {
                Value::String(s) => s.to_string(),
                Value::Bool(_) | Value::Number(_) | Value::Null => display(&name),
                other => {
                    return Err(keyword(format!(
                        "{} is not a handler name",
                        python_repr(&other)
                    )));
                }
            });
        }
    }
    Ok(names.iter().map(ToString::to_string).collect())
}

/// One environment value as the process sees it, which is what `str()` makes of the Python
/// object the reference hands to `os.environ`. Measured: `{B: true, N: null, S: plain}` reaches
/// the shell as `True`, `None` and `plain`, and `{N: 42}` as `42`.
///
/// A list or a mapping is not measured and is written as JSON here rather than as Python's own
/// repr; nothing in ansible's documentation suggests writing one.
pub(super) fn environment_value(value: &Value) -> String {
    match value {
        Value::String(s) => s.to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Null => "None".to_string(),
        other => ansible_json(other),
    }
}

/// The play's `gather_subset` as this host renders it: items must be strings, and a template
/// that renders to a string with a comma is refused, since the module would split it where the
/// reference lists it whole. A failure here is the host's own task failure.
pub(super) fn check_gather_subset(
    raw: Option<&Value>,
    rendered: Option<&Value>,
) -> Result<(), TemplateError> {
    let Some(rendered) = rendered else {
        return Ok(());
    };
    let items = match rendered {
        Value::Array(items) => items.as_slice(),
        one => std::slice::from_ref(one),
    };
    if let Some(bad) = items.iter().find(|item| !item.is_string()) {
        return Err(TemplateError(format!(
            "Keyword 'gather_subset' items must be of type 'str', not '{}'.",
            crate::executor::python_type(bad)
        )));
    }
    if let (Some(Value::String(text)), Value::String(out)) = (raw, rendered)
        && Templar::is_template(text)
        && out.contains(',')
    {
        return Err(TemplateError(
            "a gather_subset template that renders to a string with a comma in it is not supported yet"
                .to_string(),
        ));
    }
    Ok(())
}
