// SPDX-License-Identifier: GPL-3.0-or-later
//! The fields of one item rendered: its `when`, its arguments and the keywords read per item.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::value::TaskResult;
use crate::value::{Map, Value, json};
use volant_protocol::modules::short_name;

use crate::playbook::{Flag, PlayTask};
use crate::tags::TagTree;
use crate::template::{RenderedArgs, Templar, TemplateError};
use crate::vars::HostVars;

use super::escalation::remove_omit;
use super::item::{FINALIZING, check_gather_subset, environment_for, item_failure};
use super::keyword::{flag_for, ignore_errors_for};
use super::plan::PlayPlan;

/// What one item renders before it runs.
pub(super) struct Fields {
    /// Set when `when` was false, or when a field failed to render: the result to report.
    pub(super) skipped: Option<TaskResult>,
    /// Set for a later item of a loop `break_when` may end: nothing past its `when` is rendered.
    pub(super) deferred: bool,
    pub(super) args: Map<String, Value>,
    pub(super) args_untrusted: BTreeSet<String>,
    pub(super) args_tags: crate::tags::TagMap,
    pub(super) ignore_errors: Option<bool>,
    pub(super) check_mode: Option<bool>,
    pub(super) diff: Option<bool>,
    pub(super) environment: BTreeMap<String, String>,
}

impl Fields {
    /// An item that failed to render: nothing of it runs, and `result` is what it reports.
    pub(super) fn failed(result: TaskResult) -> Self {
        Self {
            skipped: Some(result),
            deferred: false,
            args: Map::new(),
            args_untrusted: BTreeSet::new(),
            args_tags: crate::tags::TagMap::new(),
            ignore_errors: None,
            check_mode: None,
            diff: None,
            environment: BTreeMap::new(),
        }
    }
}

/// The `when`, the arguments and the per-item keywords of one item, against its variables.
///
/// `loop_error` is a loop error kept until the task's `when` has decided: a conditional that
/// cannot be evaluated yields to it, and it is raised once the task would run. `at` says where
/// the profile notes the texts this item renders.
pub(super) fn render_fields(
    task: &PlayTask,
    plan: &PlayPlan,
    templar: &Templar,
    vars: &HostVars,
    at: &Noting<'_>,
    loop_error: &mut Option<TemplateError>,
    warnings: &mut Vec<String>,
) -> Result<Fields, TemplateError> {
    let mut skipped = None;
    crate::vault::begin_failures();
    for condition in &task.when {
        crate::profile::count(crate::profile::Counter::RenderWhen, 1);
        at.note(templar, condition, true);
        // A conditional that cannot be evaluated yields to a kept loop error, as there.
        let (held, read) = if condition.starts_with(crate::playbook::NOT_A_CONDITION) {
            let sentence = crate::playbook::MUST_BE_STRINGS;
            (
                Err(TemplateError(sentence.into())),
                crate::template::Reads::default(),
            )
        } else {
            crate::template::watch_reads(|| templar.condition(condition, vars))
        };
        if read.play_hosts() && condition.contains("play_hosts") {
            crate::playbook::deprecate_play_hosts(task.value_origins.get("when"));
        }
        if read.injected_fact() {
            crate::playbook::deprecate_injected_fact(task.value_origins.get("when"));
        }
        if read.vars() {
            crate::playbook::deprecate_vars(task.value_origins.get("when"));
        }
        // Measured on ansible-core 2.19.12: a condition that is one template is rendered first,
        // and deprecated when it renders to anything but an expression.
        if held.is_ok()
            && crate::playbook::possibly_all_template(condition.trim())
            && templar
                .render(condition.trim(), vars)
                .is_ok_and(|rendered| !rendered.is_string())
        {
            crate::playbook::deprecate_conditional_template(task.value_origins.get("when"));
        }
        let holds = match held {
            // A condition that reads an unknown value takes the recorded branch.
            Err(e) if crate::template::unknown::reason_in(&e.0).is_some() => {
                match crate::shadow::replay::recorded_skip(task, at.item) {
                    Some(skipped) => !skipped,
                    None => return Err(e),
                }
            }
            held => held.map_err(|e| super::undefined::when_error(e, loop_error.as_ref()))?,
        };
        if !holds {
            let mut r = Map::new();
            r.insert("changed".into(), json!(false));
            r.insert("skipped".into(), json!(true));
            r.insert("skip_reason".into(), json!("Conditional result was False"));
            r.insert(
                "false_condition".into(),
                super::item::false_condition(condition),
            );
            let mut r = TaskResult(r);
            super::mark_unread(task, None, &mut r);
            skipped = Some(r);
            break;
        }
    }
    if skipped.is_none()
        && let Some(e) = loop_error.take()
    {
        return Err(e);
    }
    // An item a `when` left out renders nothing more, and a later item of a loop `break_when`
    // may end renders the rest when the loop reaches it: see `render_deferred`.
    if skipped.is_some() || at.defer {
        return Ok(Fields {
            deferred: skipped.is_none(),
            skipped,
            check_mode: flag_for("check_mode", task.check_mode.as_ref(), vars, templar, true)?,
            diff: flag_for("diff", task.diff.as_ref(), vars, templar, true)?,
            ..Fields::failed(TaskResult::default())
        });
    }
    render_rest(task, plan, templar, vars, at, warnings)
}

/// The arguments and the keywords of an item that runs, rendered after its `when` held.
pub(super) fn render_rest(
    task: &PlayTask,
    plan: &PlayPlan,
    templar: &Templar,
    vars: &HostVars,
    at: &Noting<'_>,
    warnings: &mut Vec<String>,
) -> Result<Fields, TemplateError> {
    crate::profile::count(crate::profile::Counter::RenderArgs, 1);
    if crate::profile::tracks_repeats() {
        for value in task.args.values() {
            note_texts(at, templar, value);
        }
    }
    // The reference warns once for each template that renders to arguments, at the template.
    for (_, at, _) in &task.splats {
        let place = at
            .as_ref()
            .map(|at| {
                format!(
                    "
{}
",
                    crate::render::source_context(at)
                )
            })
            .unwrap_or_default();
        warnings.push(format!(
            "Using a template for task args is unsafe in some situations (see https://docs.ansible.com/ansible/devel/reference_appendices/faq.html#argsplat-unsafe).{place}"
        ));
    }
    crate::template::take_markup_keys();
    let (mut args, args_untrusted, args_tags) = render_args(task, plan, templar, vars)?;
    // Sorted by name, as the reference's `ChainTemplar` hands them to a module or an action:
    // measured on ansible-core 2.19.12, `{zeta: 1, alpha: 2}` reaches a module as `alpha`, `zeta`.
    args.sort_keys();
    for key in crate::template::take_markup_keys() {
        warnings.push(markup_warning(
            task.value_origins.get(&format!("args.{key}")),
        ));
    }
    // Per item, against the item's own variables: the reference evaluates the conditional
    // before it renders the task's keywords.
    let ignore_errors = match &task.ignore_errors {
        // An `omit` leaves the keyword unset, measured.
        Some(Flag::Template(raw)) if super::keyword::omitted(raw, vars, templar) => None,
        Some(Flag::Template(raw)) => Some(ignore_errors_for(raw, vars, templar)?),
        _ => None,
    };
    let check_mode = flag_for("check_mode", task.check_mode.as_ref(), vars, templar, false)?;
    let diff = flag_for("diff", task.diff.as_ref(), vars, templar, false)?;
    Ok(Fields {
        skipped: None,
        deferred: false,
        args,
        args_untrusted,
        args_tags,
        ignore_errors,
        check_mode,
        diff,
        environment: environment_for(task, vars, templar, warnings)?,
    })
}

/// Where the profile notes what one item renders.
pub(super) struct Noting<'a> {
    /// This item's prepare, numbered across the run: see [`crate::profile::next_prepare`].
    pub(super) prepare: u64,
    pub(super) host: &'a str,
    /// A loop item after the first.
    pub(super) later_item: bool,
    /// The item's index, 0 for a task with no loop.
    pub(super) item: usize,
    /// The names an item binds: a text that reads none of them renders alike for every item.
    pub(super) loop_names: [&'a str; 3],
    /// A later item of a loop `break_when` may end: see [`Fields::deferred`].
    pub(super) defer: bool,
}

impl Noting<'_> {
    /// Notes that this item renders `text`, a bare condition when `condition`.
    fn note(&self, templar: &Templar, text: &str, condition: bool) {
        if !crate::profile::tracks_repeats() {
            return;
        }
        crate::profile::note_render(self.prepare, self.host, text);
        if self.later_item {
            let source = if condition && !Templar::is_template(text) {
                std::borrow::Cow::Owned(format!("{{{{ {text} }}}}"))
            } else {
                std::borrow::Cow::Borrowed(text)
            };
            if !templar.may_read(&source, &self.loop_names) {
                crate::profile::note_invariant(text);
            }
        }
    }
}

/// Notes every template in `value` as a text this item renders, for the profile.
fn note_texts(at: &Noting<'_>, templar: &Templar, value: &Value) {
    match value {
        Value::String(text) if Templar::is_template(text) => at.note(templar, text, false),
        Value::Array(items) => items.iter().for_each(|item| note_texts(at, templar, item)),
        Value::Object(map) => map.values().for_each(|item| note_texts(at, templar, item)),
        _ => {}
    }
}

/// The arguments of one item, rendered argument by argument rather than as one value, because a
/// few arguments are read back as engine input rather than as data - the name a `debug: var:`
/// compiles - and the render is the only place that can say which of them came from a host.
/// The reference's warning at each argument whose template passes a lookup a constant string
/// that holds a template.
fn warn_embedded(task: &PlayTask, raw: &Map<String, Value>) {
    for (key, value) in raw {
        if value.as_str().is_some_and(crate::template::embeds) {
            let place = task
                .value_origins
                .get(&format!("args.{key}"))
                .map(|origin| {
                    format!(
                        "{}

",
                        crate::render::source_context(origin)
                    )
                })
                .unwrap_or_default();
            crate::render::warn_once(&format!(
                "[WARNING]: {}
{place}{}

",
                crate::template::EMBEDDED_WARNING,
                crate::template::EMBEDDED_HELP
            ));
        }
    }
}

/// A render error of a task's arguments, in the reference's words when it failed resolving a
/// value: `Finalization of task args for '<action>' failed: ...`.
fn finalizing(task: &PlayTask, err: TemplateError) -> TemplateError {
    if err.0.starts_with(crate::template::RESOLVING) {
        TemplateError(format!(
            "{FINALIZING}'{}' failed: {}",
            crate::executor::run::action_fqcn(&task.module),
            err.0
        ))
    } else {
        err
    }
}

/// The arguments as written, rendered. Only a `set_fact` keeps the tags of what they rendered
/// to: the facts it sets carry them.
fn render_written(
    task: &PlayTask,
    templar: &Templar,
    raw: &Map<String, Value>,
    vars: &HostVars,
) -> Result<RenderedArgs, TemplateError> {
    let origin_of = |key: &str| {
        let at = task.value_origins.get(&format!("args.{key}"))?;
        let number = |n: usize| u32::try_from(n).unwrap_or(0);
        Some(crate::tags::origin_at(
            &at.path,
            number(at.line),
            number(at.col),
        ))
    };
    if short_name(&task.module) != "set_fact" {
        let (map, untrusted) = templar.render_map_placed(raw, vars, &origin_of)?;
        return Ok((map, untrusted, crate::tags::TagMap::new()));
    }
    templar.render_map_tagged(raw, vars, &origin_of)
}

fn render_args(
    task: &PlayTask,
    plan: &PlayPlan,
    templar: &Templar,
    vars: &HostVars,
) -> Result<RenderedArgs, TemplateError> {
    // `assert` reads `that` off the task as written and evaluates it the way `when` is
    // evaluated, so it is not rendered here: a render error in it would fail the task in the
    // render's words before the conditional could report it, which the reference's
    // `finalize_task_arg` for `assert` does not do.
    // `ansible._protomatter.debug` evaluates its `expression` the same way.
    let unrendered = match short_name(&task.module) {
        "assert" => Some("that"),
        crate::executor::run::PROTOMATTER_DEBUG => Some("expression"),
        _ => None,
    };
    let raw = if let Some(key) = unrendered {
        let mut raw = task.args.clone();
        raw.swap_remove(key);
        std::borrow::Cow::Owned(raw)
    } else {
        std::borrow::Cow::Borrowed(&task.args)
    };
    let finalizing = |err| finalizing(task, err);
    let (rendered, read) =
        crate::template::watch_reads(|| render_written(task, templar, &raw, vars));
    crate::playbook::deprecate_arg_reads(task, &raw, read);
    warn_embedded(task, &raw);
    let (mut map, mut untrusted, mut tags) = rendered.map_err(finalizing)?;
    // The splats lie under the arguments written as such, each over the one before it.
    let mut splatted: BTreeMap<String, (Value, bool, Option<TagTree>)> = BTreeMap::new();
    for (template, _, own) in &task.splats {
        let (value, tainted, tree) = templar
            .render_value_tagged(&Value::from(template.clone()), vars)
            .map_err(|err| splat_failure(task, &super::undefined_name(template, err.0)))?;
        // A plugin that takes raw parameters keeps the action's own value, rendered, as them.
        if *own && crate::action_plugins::takes_raw_params(&task.module) {
            splatted.insert("_raw_params".into(), (value, tainted, tree));
            continue;
        }
        // A splat that is `omit` as a whole is left out, measured.
        if value.as_str() == Some(crate::vars::omit_token()) {
            continue;
        }
        let Value::Object(fields) = value else {
            return Err(splat_failure(
                task,
                &format!(
                    "Task args must resolve to a 'dict' not '{}'.",
                    crate::executor::python_type(&value)
                ),
            ));
        };
        for (key, value) in Arc::unwrap_or_clone(fields) {
            let tree = tree.as_ref().and_then(|tree| tree.at(&key)).cloned();
            splatted.insert(key, (value, tainted, tree));
        }
    }
    for (key, (value, tainted, tree)) in splatted {
        if !map.contains_key(&key) {
            if tainted {
                untrusted.insert(key.clone());
            }
            if let Some(tree) = tree {
                tags.insert(key.clone(), tree);
            }
            map.insert(key, value);
        }
    }
    if task.name == "Gathering Facts" && task.module == "ansible.legacy.setup" {
        check_gather_subset(raw.get("gather_subset"), map.get("gather_subset"))?;
    }
    super::keyword::check_rlimit(vars, templar)?;
    // The task's `module_defaults` lie under its own arguments, each rendered once on its own: a
    // default is a template like an argument, and may be a whole template that renders to a
    // mapping. A task's argument wins, `omit` included.
    if !task.module_defaults.is_empty() {
        let mut from_default = BTreeSet::new();
        let resolved = &plan.steps().resolved;
        let resolve = |name: &str| {
            resolved
                .action(name)
                .or_else(|| plan.python.as_deref().and_then(|u| u.resolved_fqcn(name)))
        };
        let mut defaults = crate::collection::defaults_for(
            &task.module,
            &resolve,
            &task.module_defaults,
            &resolved.groups(),
            &mut |key, value| {
                render_default(templar, vars, key, value, &mut from_default)
                    .map_err(|err| finalizing(err).0)
            },
        )
        .map_err(TemplateError)?;
        from_default.retain(|name| !map.contains_key(name));
        untrusted.extend(from_default);
        defaults.extend(std::mem::take(&mut map));
        map = defaults;
    }
    let mut rendered = Value::from(map);
    remove_omit(&mut rendered);
    let Value::Object(map) = rendered else {
        unreachable!("an object renders to an object")
    };
    Ok((Arc::unwrap_or_clone(map), untrusted, tags))
}

/// One `module_defaults` value as the mapping it stands for: a mapping with each of its values
/// rendered, or a whole template that renders to one. The names that read something a managed
/// host wrote go into `untrusted`, so the arguments they become are never rendered again.
fn render_default(
    templar: &Templar,
    vars: &HostVars,
    key: &str,
    value: &Value,
    untrusted: &mut BTreeSet<String>,
) -> Result<Map<String, Value>, TemplateError> {
    let not_a_mapping = || TemplateError(format!("module_defaults for '{key}' must be a mapping"));
    match value {
        Value::Null => Ok(Map::new()),
        Value::Object(map) => {
            let (map, tainted) = templar.render_map_tainted(map, vars)?;
            untrusted.extend(tainted);
            Ok(map)
        }
        other => {
            let mut wrapped = Map::new();
            wrapped.insert("value".into(), other.clone());
            let (mut rendered, tainted) = templar.render_map_tainted(&wrapped, vars)?;
            match rendered.swap_remove("value") {
                Some(Value::Object(map)) => {
                    if tainted.contains("value") {
                        untrusted.extend(map.keys().cloned());
                    }
                    Ok(Arc::unwrap_or_clone(map))
                }
                Some(Value::Null) => Ok(Map::new()),
                _ => Err(not_a_mapping()),
            }
        }
    }
}

/// The reference's error for an argument splat that did not render to arguments: the
/// finalization of the task's arguments failed, for the sentence given.
fn splat_failure(task: &PlayTask, why: &str) -> TemplateError {
    TemplateError(format!(
        "{FINALIZING}'{}' failed: {why}",
        crate::executor::run::action_fqcn(&task.module)
    ))
}

/// What an item whose fields failed to render runs with: nothing, and its failure.
pub(super) fn failed_fields(task: &PlayTask, err: &TemplateError) -> Fields {
    let mut failed = Fields::failed(item_failure(task, err));
    // Measured on ansible-core 2.22.1: an item whose `ignore_errors` failed to render does not
    // ignore its failure (an invalid value is false since 2.21).
    if err
        .0
        .starts_with("Error processing keyword 'ignore_errors'")
    {
        failed.ignore_errors = Some(false);
    }
    failed
}

/// ansible-core's warning for a template whose result held a `Markup` value, at the template.
pub(super) fn markup_warning(at: Option<&crate::playbook::Origin>) -> String {
    let place = at
        .map(|at| format!("\n{}\n", crate::render::source_context(at)))
        .unwrap_or_default();
    format!("{}{place}", crate::template::MARKUP_STORED)
}
