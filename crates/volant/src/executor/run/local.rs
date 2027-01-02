// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::BTreeSet;
use std::io::IsTerminal as _;
use std::sync::Mutex;

use crate::value::TaskResult;
use crate::value::{Map, Value, json};
use tokio::sync::watch;
use volant_protocol::modules::{FAIL, short_name};

use crate::compile::Step;
use crate::executor::prepare::Item;
use crate::playbook::PlayTask;
use crate::template::Templar;
use crate::vars::VarStore;

use super::argspec::{
    action_name, int_argument, unchanged_failure, unknown_args, validate_argument_spec,
};
use super::controller::{assert_module, pause};
use super::include_vars::run_include_vars;
use super::marked::{
    OMITTED, debug_refusal, encountered, literal_only, mark_failed, placed_warning,
    undecryptable_in,
};
use super::output::summarise_exception;
use super::retry::raised;

/// What a `debug: var:` naming a value that came from a managed host reports. The reference's
/// own sentence, measured on ansible-core 2.19.12 against `var: "{{ r.stdout }}"` and against
/// `var: "{{ item }}"` over a registered list: both fail the task with this `msg`, the second
/// once per item.
const UNTRUSTED_VAR: &str = "Task failed: Error while resolving `var` expression: Encountered untrusted template or expression.";

/// The modules in `LOCAL_MODULES` never leave the controller. `stop` is the run's interruption,
/// which a `pause` waits on beside its timer: `None` is a pause the run's stop ended, which the
/// driver answers the way it answers every other wait the stop ends, with no task line and no
/// count.
pub(in crate::executor) async fn run_local(
    task: &PlayTask,
    item: &Item,
    step: &Step,
    templar: &Templar,
    store: &Mutex<VarStore>,
    verbosity: u8,
    stop: &mut watch::Receiver<bool>,
) -> Option<TaskResult> {
    let result = if short_name(&task.module) == "pause" {
        pause(
            &task.module,
            &task.name,
            item,
            std::io::stdin().is_terminal(),
            stop,
        )
        .await?
    } else if crate::action_plugins::controller_side(&task.module) {
        let mut result = controller_side(task, item, step, templar, stop).await?;
        super::record::foresee_inventory(&mut result, task, item, store);
        // An ansible-core plugin's result goes through the reference's `_parse_returned_data`,
        // which turns the `exception` it sent into a summary.
        summarise_exception(&mut result);
        result
    } else {
        let run = || local_result(task, item, step, templar, store, verbosity);
        super::typed::answered(task, || super::noted::noting(run))
    };
    // The other actions get their `exception` from `settle_failure` once `failed_when` has
    // spoken, as the reference's `maybe_raise_on_result` adds it to the final result. Measured on
    // ansible-core 2.19.12: `fail` under `failed_when: false` registers no exception of any kind.
    Some(result)
}

/// An action plugin that never touches the host (`add_host`, `group_by`, `set_stats`), run as
/// ansible-core's own with no link: the reference runs these on the controller and never
/// connects. What the plugin asks of a host is answered with a failure it reports itself.
/// `None` when the run's stop came first.
async fn controller_side(
    task: &PlayTask,
    item: &Item,
    step: &Step,
    templar: &Templar,
    stop: &mut watch::Receiver<bool>,
) -> Option<TaskResult> {
    use crate::action_plugins::{Context, Step as Next, kind, start};
    let Some(kind) = kind(&task.module) else {
        return Some(TaskResult::failed_with(format!(
            "no action plugin runs '{}'",
            task.module
        )));
    };
    let mut warnings = Vec::new();
    let link = crate::action_plugins::LinkFacts::default();
    // These plugins pick no module, so no `module_defaults` is looked up for one.
    let resolved = crate::collection::Resolved::default();
    let mut plugin = start(
        kind,
        Context {
            link: &link,
            args: &item.args,
            args_untrusted: &item.args_untrusted,
            running_vars: item.action_vars(),
            delegated: false,
            escalated: false,
            local: true,
            item_vars: item.action_vars(),
            templar,
            origin: &step.origin,
            playbook_dir: std::path::Path::new("."),
            // These plugins read no controller file.
            host_named_paths: crate::config::HostNamedPaths::Refuse,
            host_named_dest_dirs: None,
            warnings: &mut warnings,
            environment: Some(&item.environment),
            timeout: task.timeout,
            check_mode: item.check_mode == Some(true),
            diff: item.diff == Some(true),
            no_log: task.censors(),
            async_val: task.async_val,
            action: &task.module,
            module_defaults: &task.module_defaults,
            resolved: &resolved,
        },
    );
    let mut last = None;
    loop {
        match plugin.next(last.take()) {
            Next::Done(result) => return Some(result),
            Next::Wait(ready) => {
                tokio::select! {
                    () = ready.notified() => {}
                    stopped = stop.wait_for(|stopped| *stopped) => {
                        if stopped.is_ok() {
                            return None;
                        }
                    }
                }
            }
            _ => {
                last = Some(TaskResult::failed_with(format!(
                    "'{}' runs on the controller and cannot reach a host",
                    task.module
                )));
            }
        }
    }
}

/// The names a `set_fact` sets, each with its value and whether it is data from a managed host.
///
/// Its keys are rendered, as ansible-core's `set_fact` action renders them ("a rare case where
/// key templating is allowed"), and each rendered name must be a variable name: a string that
/// is an ASCII identifier and not one of Jinja's `true`/`false`/`none` (either case) or `not`.
/// Measured on ansible-core 2.19.12: `{"k_{{ n }}": 1}` sets `k_dyn`; a name rendering to
/// `bad-name`, `''` or a literal `bad-lit` fails with `Task failed: Invalid variable name
/// 'bad-name'.`; one rendering to `1` with `Invalid variable name '1' of type 'int'.`; an
/// undefined name with `Task failed: ` and the render's error; `if` is a valid name; and nothing
/// but `cacheable` fails with `No key/value pairs provided, at least one is required for this
/// action to succeed`, without the prefix. A name is data when its value was, or when its own
/// render read a managed host.
///
/// Rendered once per item and kept on it, so that every reader - the module itself, the
/// conditions, the facts written after the task - sees the same names with the same trust: a key
/// built from `random` or a `lookup('pipe', ...)` renders differently each time, and matching a
/// second render against the first would lose which name holds a managed host's value.
pub(in crate::executor) fn set_fact_names<'a>(
    item: &'a Item,
    templar: &Templar,
) -> Result<Vec<(String, &'a Value, bool)>, TaskResult> {
    let rendered = item.set_fact_names.get_or_init(|| {
        let mut names = Vec::new();
        for key in item.args.keys().filter(|k| *k != "cacheable") {
            let (name, tainted) = templar
                .render_value_tainted(&Value::from(key.clone()), &item.vars)
                .map_err(|e| raised(&format!("Task failed: {}", e.0), Vec::new()))?;
            if let Some(why) = crate::playbook::invalid_variable_name(&name) {
                return Err(raised(&format!("Task failed: {why}"), Vec::new()));
            }
            let Value::String(name) = name else {
                unreachable!("a valid variable name is a string")
            };
            names.push((
                key.clone(),
                name.to_string(),
                tainted || item.args_untrusted.contains(key),
            ));
        }
        if names.is_empty() {
            return Err(unchanged_failure(
                "No key/value pairs provided, at least one is required for this action to succeed",
            ));
        }
        Ok(names)
    });
    let names = rendered.as_ref().map_err(Clone::clone)?;
    Ok(names
        .iter()
        .map(|(key, name, data)| (name.clone(), &item.args[key], *data))
        .collect())
}

/// The names a `set_fact` item sets that are data, as [`set_fact_names`] renders them; empty for
/// any other module.
pub(super) fn set_fact_data(task: &PlayTask, item: &Item, templar: &Templar) -> BTreeSet<String> {
    if short_name(&task.module) != "set_fact" {
        return BTreeSet::new();
    }
    set_fact_names(item, templar)
        .unwrap_or_default()
        .into_iter()
        .zip(written_keys(item))
        .filter(|((_, _, data), key)| *data && vaulted_fact(task, item, key).is_none())
        .map(|((name, _, _), _)| name)
        .collect()
}

/// The tags of the values a `set_fact` item sets, by the names it sets: those its arguments
/// rendered to.
fn set_fact_tags(task: &PlayTask, item: &Item) -> crate::tags::TagMap {
    let Some(Ok(names)) = item.set_fact_names.get() else {
        return crate::tags::TagMap::new();
    };
    names
        .iter()
        .filter_map(|(key, name, _)| {
            let tree = match vaulted_fact(task, item, key) {
                Some(wrapper) => crate::tags::uniform(
                    &Value::from(wrapper),
                    crate::tags::origin_described("set_fact"),
                    true,
                )?,
                None => item.args_tags.get(key)?.clone(),
            };
            Some((name.clone(), tree))
        })
        .collect()
}

/// The keys of a `set_fact` as written, in the order [`set_fact_names`] gives the names.
fn written_keys(item: &Item) -> Vec<String> {
    item.set_fact_names
        .get()
        .and_then(|names| names.as_ref().ok())
        .map(|names| names.iter().map(|(key, _, _)| key.clone()).collect())
        .unwrap_or_default()
}

/// The `!vault` value a `set_fact` key takes as it is, when its value is `{{ x }}` or
/// `{{ x | string }}` of a vaulted `x`. Measured on ansible-core 2.19.12: the fact keeps the vault
/// mark, so `is vault_encrypted` holds for it, where a concatenation drops it.
fn vaulted_fact(task: &PlayTask, item: &Item, key: &str) -> Option<String> {
    let text = task.args.get(key)?.as_str()?;
    // A `!vault` value written in the task itself stays one: measured on ansible-core 2.19.12,
    // `set_fact: {x: !vault ...}` then `x is vault_encrypted` holds.
    if crate::yaml::vault_text(text).is_some() {
        return Some(text.to_string());
    }
    let inner = text.trim().strip_prefix("{{")?.strip_suffix("}}")?.trim();
    let name = inner
        .strip_suffix("string")
        .and_then(|rest| rest.trim_end().strip_suffix('|'))
        .map_or(inner, str::trim_end);
    if name.is_empty() || !name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric()) {
        return None;
    }
    if let Some(wrapper) = item.vars.get(name).and_then(Value::as_str)
        && crate::yaml::vault_text(wrapper).is_some()
    {
        return Some(wrapper.to_string());
    }
    let ciphertext = crate::tags::get(item.vars.tree(name)?.own()).vaulted?;
    Some(crate::yaml::vault_data(&ciphertext))
}

/// Every controller-side module but `pause`, none of which waits.
#[expect(clippy::too_many_lines)]
fn local_result(
    task: &PlayTask,
    item: &Item,
    step: &Step,
    templar: &Templar,
    store: &Mutex<VarStore>,
    verbosity: u8,
) -> TaskResult {
    if task.module == super::protomatter::DEBUG {
        return TaskResult(super::protomatter::debug(task, item, templar));
    }
    let mut r = Map::new();
    match short_name(&task.module) {
        "assert" => return assert_module(task, item, templar),
        "fail" => {
            let unknown = unknown_args(&FAIL, &item.args);
            if !unknown.is_empty() {
                return unchanged_failure(format!(
                    "Invalid options for {}: {}",
                    action_name(&task.module, "ansible.builtin.fail"),
                    unknown.join(", ")
                ));
            }
            r.insert("changed".into(), json!(false));
            r.insert("failed".into(), json!(true));
            r.insert(
                "msg".into(),
                item.args
                    .get("msg")
                    .cloned()
                    .unwrap_or_else(|| json!("Failed as requested from task")),
            );
        }
        "include_vars" => return run_include_vars(item, step, store),
        "set_fact" => {
            // Written by `record_local_facts` once the task is judged.
            let names = match set_fact_names(item, templar) {
                Ok(names) => names,
                Err(failed) => return failed,
            };
            let facts: Map<String, Value> = names
                .into_iter()
                .zip(written_keys(item))
                .map(|((name, value, _), key)| {
                    let at = task.value_origins.get(&format!("args.{key}:key"));
                    crate::vars::reserved::warn_if_reserved(&name, at);
                    let value =
                        vaulted_fact(task, item, &key).map_or_else(|| value.clone(), Value::from);
                    (name, value)
                })
                .collect();
            r.insert("ansible_facts".into(), Value::from(facts));
            super::include_vars::put_tags(&mut r, set_fact_tags(task, item));
            r.insert("changed".into(), json!(false));
            r.insert("failed".into(), json!(false));
        }
        "debug" => {
            if let Some(refused) = debug_refusal(task, item) {
                return refused;
            }
            let above = |v| int_argument("verbosity", v).is_ok_and(|v| v > verbosity.into());
            if item.args.get("verbosity").is_some_and(above) {
                let why = json!("Verbosity threshold not met.");
                r.insert("skipped".into(), json!(true));
                r.insert("skipped_reason".into(), why.clone());
                r.insert("changed".into(), json!(false));
                r.insert("msg".into(), why);
                return TaskResult(r);
            }
            if let Some(var) = item.args.get("var").and_then(Value::as_str) {
                // `var` is the one argument this engine reads back as source text: it names an
                // expression and that expression is compiled here. A value a managed host put
                // there is data, and compiling data is how a remote string runs code on the
                // controller. Refused with the reference's own sentence, measured on
                // ansible-core 2.19.12 for both the plain form and the loop form.
                let written_unsafe = task
                    .args
                    .get("var")
                    .and_then(Value::as_str)
                    .is_some_and(literal_only);
                if written_unsafe || item.args_untrusted.contains("var") {
                    let at = task.value_origins.get("var");
                    let mut refused = TaskResult::failed_with(UNTRUSTED_VAR);
                    refused.0.insert(
                        crate::render::CHAIN_KEY.into(),
                        json!([
                            crate::render::cause(
                                "Error while resolving `var` expression.",
                                at,
                                None
                            ),
                            crate::render::cause(
                                crate::template::UNTRUSTED,
                                at,
                                Some(crate::template::UNTRUSTED_HELP),
                            ),
                        ]),
                    );
                    return refused;
                }
                crate::vault::begin_failures();
                crate::template::take_markup();
                let (evaluated, read) = crate::template::watch_reads(|| {
                    crate::template::placed(task.value_origins.get("var"), || {
                        templar.evaluate_tagged(var, item.action_vars())
                    })
                });
                let markup = crate::template::take_markup();
                if read.play_hosts() {
                    crate::playbook::deprecate_play_hosts(task.value_origins.get("var"));
                }
                if read.injected_fact() {
                    crate::playbook::deprecate_injected_fact(task.value_origins.get("var"));
                }
                if read.vars() {
                    crate::playbook::deprecate_vars(task.value_origins.get("var"));
                }
                let render = |text: &str| templar.render(text, item.action_vars());
                let evaluated = evaluated.and_then(|(v, tree)| match crate::vault::unread(&v) {
                    Some(failed) => Err(crate::template::TemplateError(failed)),
                    None => undecryptable_in(&v, tree.as_ref(), &render).map_or(Ok((v, tree)), Err),
                });
                match evaluated {
                    // An item whose template did not render is marked; never one a host wrote.
                    Ok((mut v, tree)) => {
                        let mut warned = Vec::new();
                        if markup {
                            let at = task.value_origins.get("var");
                            warned.push(placed_warning(crate::template::MARKUP_STORED, at));
                        }
                        mark_failed(&mut v, tree.as_ref(), None, &render, &mut 0, &mut warned);
                        if v.as_str() == Some(crate::vars::omit_token()) {
                            v = json!("<<Omit>>");
                            let at = task.value_origins.get("var");
                            warned.push(placed_warning(OMITTED, at));
                        }
                        if !warned.is_empty() {
                            r.insert("warnings".into(), Value::from(warned));
                        }
                        r.insert(var.to_string(), v)
                    }
                    // A vaulted value no secret opens is not an undefined name: it fails the
                    // task, at the value, the value's own place after the expression's.
                    Err(e) if e.0.starts_with(crate::vault::UNDECRYPTABLE) => {
                        let head =
                            "Error while resolving `var` expression: Error rendering expression";
                        let mut failed =
                            TaskResult::failed_with(format!("Task failed: {head}: {}", e.0));
                        failed.0.insert(
                            crate::render::CHAIN_KEY.into(),
                            json!([
                                crate::render::cause(
                                    &format!("{head}."),
                                    task.value_origins.get("var"),
                                    None
                                ),
                                crate::render::cause(
                                    &e.0,
                                    crate::vault::failure_origin(&e.0).as_ref(),
                                    None
                                ),
                            ]),
                        );
                        return failed;
                    }
                    // Measured on ansible-core 2.19.12: only an undefined value is printed as
                    // not defined; any other error fails the task, its chain at the value.
                    Err(e) if !e.is_undefined() => {
                        let said = format!("Error while resolving `var` expression: {}", e.0);
                        let mut failed = TaskResult::failed_with(format!("Task failed: {said}"));
                        failed.0.insert(
                            crate::render::CHAIN_KEY.into(),
                            json!([crate::render::cause(
                                &said,
                                task.value_origins.get("var"),
                                None
                            )]),
                        );
                        return failed;
                    }
                    Err(e) => {
                        // A list or mapping keeps its undefined items, each marked.
                        let (shown, said) = templar
                            .evaluate_marked(var, item.action_vars())
                            .unwrap_or_else(|| {
                                let marker = format!("<< error 1 - {} >>", e.0);
                                (Value::from(marker), vec![e.0.clone()])
                            });
                        // A failure inside a variable's template is placed at that template.
                        let inner = crate::template::inner_origin(&e.0).flatten();
                        let at = inner.as_ref().or(task.value_origins.get("var"));
                        r.insert(
                            "warnings".into(),
                            json!([placed_warning(&encountered(&said), at)]),
                        );
                        r.insert(var.to_string(), shown)
                    }
                };
            } else {
                r.insert(
                    "msg".into(),
                    item.args
                        .get("msg")
                        .cloned()
                        .unwrap_or_else(|| json!("Hello world!")),
                );
            }
            // The reference's callback strips the `_ansible_` keys at every depth of what it shows,
            // and `register` does too: a `var` naming `ansible_failed_result` shows none.
            r.values_mut().for_each(crate::vars::strip_internal_keys);
            // The callback never prints these for a `debug`, but `register` stores them, so a
            // later `when: reg.changed` or `when: not reg.failed` has something to read. The
            // renderer drops them again on the way out.
            r.insert("changed".into(), json!(false));
            r.insert("failed".into(), json!(false));
            r.insert(crate::render::VERBOSE_ALWAYS.into(), json!(true));
        }
        "validate_argument_spec" => return validate_argument_spec(item),
        other => {
            return TaskResult::failed_with(format!("{other} is not a controller-side module"));
        }
    }
    TaskResult(r)
}
