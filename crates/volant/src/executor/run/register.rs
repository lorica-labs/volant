// SPDX-License-Identifier: GPL-3.0-or-later

use crate::value::TaskResult;
use crate::value::{Map, Value, json};
use std::sync::Arc;
use volant_protocol::modules::short_name;

use crate::compile::{Compiled, Handler};
use crate::executor::prepare::{Item, display};
use crate::playbook::PlayTask;
use crate::tags::{Children, TagSet, TagSetId, TagTree};
use crate::template::Templar;
use crate::vars::HostVars;

use super::judge::{empty_loop_result, loops, task_fails};
use super::output::python_falsy;

/// The key a result of a loop holds the tags of its item under, as JSON: a `_volant_` key, taken
/// off before anything shows or registers the result.
const ITEM_TAGS_KEY: &str = "_volant_item_tags";

/// Keeps the tags of the item in `r`, its result, for what the task registers.
pub(in crate::executor) fn keep_item_tags(task: &PlayTask, item: &Item, r: &mut TaskResult) {
    if task.register.name().is_some()
        && item.element.is_some()
        && let Some(tree) = item.vars.tree(&task.loop_var)
    {
        r.0.insert(ITEM_TAGS_KEY.into(), json!(tree));
    }
}

/// The tags of what [`registered_value`] stores: those of the facts a `set_fact` or an
/// `include_vars` result sets, under `ansible_facts` and, for a loop, under each item, beside
/// those of the item itself.
pub(in crate::executor) fn registered_tree(
    task: &PlayTask,
    results: &[(Option<Value>, TaskResult)],
) -> Option<TagTree> {
    let facts = |r: &TaskResult| {
        let tags = super::include_vars::result_tags(r);
        TagTree::node(TagSetId::NONE, Children::Map(tags.into_iter().collect()))
            .map(|tree| ("ansible_facts".to_string(), tree))
    };
    let item = |r: &TaskResult| {
        let kept = r.0.get(ITEM_TAGS_KEY)?;
        let tree = serde_json::from_value::<TagTree>(serde_json::Value::from(kept.clone())).ok()?;
        tree.is_known().then(|| (task.loop_var.clone(), tree))
    };
    if !loops(task, results.first().map(|(element, _)| element)) {
        let r = &results.first()?.1;
        let children = facts(r)
            .into_iter()
            .chain(super::deprecation::value_tags(r));
        return TagTree::node(TagSetId::NONE, Children::Map(children.collect()));
    }
    let items = results
        .iter()
        .enumerate()
        .filter_map(|(i, (_, r))| {
            let children = facts(r)
                .into_iter()
                .chain(super::deprecation::value_tags(r))
                .chain(item(r))
                .collect();
            Some((i, TagTree::node(TagSetId::NONE, Children::Map(children))?))
        })
        .collect();
    let items = TagTree::node(TagSetId::NONE, Children::Seq(items))?;
    let children = Children::Map(vec![("results".into(), items)].into());
    TagTree::node(TagSetId::NONE, children)
}

/// What `register` stores: the single result, or Ansible's loop aggregate.
pub(in crate::executor) fn registered_value(
    task: &PlayTask,
    results: &[(Option<Value>, TaskResult)],
) -> Value {
    registered(task, results, true)
}

/// [`registered_value`] with a loop's `results` left empty: what its items add up to, for a
/// caller that fills the list in later from the items themselves, with [`registered_item`].
pub(in crate::executor) fn registered_summary(
    task: &PlayTask,
    results: &[(Option<Value>, TaskResult)],
) -> Value {
    registered(task, results, false)
}

/// One item's entry in a loop's registered `results`.
pub(in crate::executor) fn registered_item(
    task: &PlayTask,
    element: Option<&Value>,
    mut r: TaskResult,
) -> Value {
    crate::executor::report::strip_error(&mut r);
    if let Some(el) = element {
        crate::executor::report::item_keys(task, &mut r.0, el);
        // Shown as its text, registered as the date it is.
        if super::typed::holds_date(el) {
            r.0.insert(task.loop_var.clone(), el.clone());
        }
    }
    super::export_order(&mut r.0, Some(task));
    Value::from(r.0)
}

fn registered(task: &PlayTask, results: &[(Option<Value>, TaskResult)], items: bool) -> Value {
    if !loops(task, results.first().map(|(element, _)| element)) {
        return results.first().map_or(Value::Null, |(_, r)| {
            Value::from(crate::executor::report::without_error(r).0)
        });
    }
    if results.is_empty() {
        let mut agg = empty_loop_result().0;
        // Measured on ansible-core 2.22.1: the reason under both names.
        agg.insert("failed".into(), json!(false));
        agg.insert("skip_reason".into(), json!("No items in the list"));
        agg.insert("results".into(), Value::Array(Arc::default()));
        return Value::from(agg);
    }
    let list = results
        .iter()
        .filter(|_| items)
        .map(|(element, r)| registered_item(task, element.as_ref(), r.clone()))
        .collect::<Vec<_>>()
        .into();
    let mut agg = Map::new();
    agg.insert("results".into(), Value::Array(list));
    agg.insert(
        "changed".into(),
        json!(results.iter().any(|(_, r)| r.changed())),
    );
    // Measured on ansible-core 2.19.12: a loop with a failed item registers `One or more items
    // failed`, `ignore_errors` or not, and one whose every item was skipped `All items skipped`.
    // Measured on ansible-core 2.22.1: `failed` is always there, `skipped` only when it is true.
    let failed = results.iter().any(|(_, r)| r.failed());
    agg.insert("failed".into(), json!(failed));
    let skipped = results.iter().all(|(_, r)| r.skipped());
    if skipped {
        agg.insert("skipped".into(), json!(true));
    }
    let msg = if skipped {
        "All items skipped"
    } else if failed {
        "One or more items failed"
    } else {
        "All items completed"
    };
    agg.insert("msg".into(), json!(msg));
    let deprecations: Vec<Value> = results
        .iter()
        .flat_map(|(_, r)| super::noted::deprecations_of(&r.0))
        .cloned()
        .collect();
    if !deprecations.is_empty() {
        agg.insert("deprecations".into(), Value::from(deprecations));
    }
    super::export_order(&mut agg, None);
    Value::from(agg)
}

/// What one finished task notifies, see [`notified_handlers`].
#[derive(Default)]
pub(in crate::executor) struct Notices {
    pub names: Vec<String>,
    /// What looking the names up warned of.
    pub warnings: Vec<String>,
    /// Why the run ends: a name no handler answers to.
    pub missing: Option<String>,
}

/// The names one finished task notifies, if it changed anything and did not fail. Which handlers they stand for is settled at the flush, see
/// `Notified` in the driver.
///
/// Measured on ansible-core 2.19.12 and each half worth stating: a task that came back `ok`
/// notifies nothing, a name notified twice runs its handler once, and for a loop it is the
/// **aggregate** that decides - one changed item is a changed task, and then every item's
/// rendered names are notified, the unchanged ones' included. A failed task notifies nothing,
/// `ignore_errors` or not: the reference files a notification from the ok branch of
/// `_process_pending_results` alone. Notifications live in the driver and nowhere else: they are
/// one host's business, and the flush the coordinator opens is the same flush whether this host
/// has anything to run in it or not.
///
/// The names come from [`Item::notify`], rendered before the task ran, and are looked up among
/// `names`, what [`handler_names`] gives. What a host's variables render to is only ever compared
/// with the handler names, never templated again. A name no handler answers to is `missing`:
/// the reference raises it from its strategy (`ERROR_ON_MISSING_HANDLER`, on by default), so it ends
/// the run rather than failing the task - no `ignore_errors` and no `rescue` can take it, and it is
/// measured to come after the notifying task's banner and before its result line. A handler whose
/// name does not render is warned of when the search gets to it, so in front of that error too,
/// and not at all when the handler looked for comes first.
pub(in crate::executor) fn notified_handlers(
    compiled: &Compiled,
    task: &PlayTask,
    items: &[Item],
    names: impl FnOnce() -> (Vec<Option<String>>, Vec<(usize, String)>),
    results: &[(Option<Value>, TaskResult)],
) -> Notices {
    let mut out = Notices::default();
    if task.notify.is_empty() || task_fails(results) || !results.iter().any(|(_, r)| r.changed()) {
        return out;
    }
    let (names, mut unusable) = names();
    for name in items.iter().flat_map(|i| &i.notify) {
        let searched = crate::compile::resolve_notify(compiled, name, &names);
        for handler in searched.passed {
            if let Some(at) = unusable.iter().position(|(i, _)| *i == handler) {
                out.warnings.push(unusable.remove(at).1);
            }
        }
        if searched.found.is_empty() {
            let missing = format!(
                "The requested handler '{name}' was not found in either the main handlers list nor in the listening handlers list"
            );
            if crate::config::run().error_on_missing_handler {
                out.missing = Some(missing);
                break;
            }
            out.warnings.push(missing);
        } else if !out.names.contains(name) {
            out.names.push(name.clone());
        }
    }
    out
}

/// What the name of each handler renders to, with the variables `vars` gives for the handler, and
/// the warnings of those that do not render, each with its handler. A handler's `name` may be a template; `listen` never
/// is. One that does not render answers to nothing by name and warns, as the reference does,
/// unless it listens for a topic.
pub(in crate::executor) fn handler_names(
    compiled: &Compiled,
    templar: &Templar,
    vars: impl Fn(&Handler) -> HostVars,
) -> (Vec<Option<String>>, Vec<(usize, String)>) {
    let mut warnings = Vec::new();
    let names = compiled
        .handlers
        .iter()
        .enumerate()
        .map(|(i, h)| {
            // A handler written without a name answers to its topics alone.
            if !h.task.named {
                return None;
            }
            let name = &h.task.name;
            if !Templar::is_template(name) {
                return Some(name.clone());
            }
            match templar.render(name, &vars(h)) {
                Ok(Value::String(rendered)) => Some(rendered.to_string()),
                Ok(other) => Some(display(&other)),
                Err(e) => {
                    if h.listen.is_empty() {
                        warnings.push((i, format!(
                            "Handler '{name}' is unusable because it has no listen topics and the name could not be templated (host-specific variables are not supported in handler names). The error: {}",
                            e.0
                        )));
                    }
                    None
                }
            }
        })
        .collect();
    (names, warnings)
}

/// What the reference's `raw` action warns of a task that sets `environment`, which it does not
/// read: one warning on each result that ran.
pub(super) fn warn_raw_environment(task: &PlayTask, results: &mut [(Option<Value>, TaskResult)]) {
    if short_name(&task.module) != "raw" || task.environment.iter().all(python_falsy) {
        return;
    }
    for (_, result) in results.iter_mut().filter(|(_, r)| !r.skipped()) {
        if let Value::Array(list) = result
            .0
            .entry("warnings".into())
            .or_insert_with(|| Value::Array(Arc::default()))
        {
            Arc::make_mut(list).push("raw module does not support the environment keyword".into());
        }
    }
}

/// Takes the `warnings` off every result of a task, in item order, for the driver to show as
/// `[WARNING]:` lines under it and for [`super::record::record_registered`] to put back where the reference
/// registers them. Off the results, because no line the reference prints shows the key: its
/// callback pops it before it dumps a result.
///
/// A warning a module sent with its traceback is shown with it, unless the task is `censored`.
pub(in crate::executor) fn take_warnings(
    results: &mut [(Option<Value>, TaskResult)],
    censored: bool,
) -> Vec<String> {
    let mut out = Vec::new();
    for (_, result) in results.iter_mut() {
        if let Some(Value::Array(list)) = result.0.shift_remove("warnings") {
            let said: Vec<String> = list
                .iter()
                .map(|warning| shown_warning(warning, censored))
                .collect();
            let kept = registered_warnings(&said);
            if !kept.is_empty() {
                result.0.insert(super::WARNINGS_KEY.into(), json!(kept));
            }
            out.extend(said);
        }
        // A bridged plugin's deprecation, after its warnings: measured on ansible-core 2.19.12.
        // A module's own are drawn from its result, one line each, unless deprecations are off.
        if let Some(Value::String(text)) = result.0.shift_remove(super::DEPRECATION_TEXT) {
            let text = super::deprecation::rc_once(&text);
            let text = crate::playbook::deprecation_header_once(&text);
            out.push(format!("{}{text}", crate::render::RAW_WARNING));
        } else {
            out.extend(super::deprecation::module_deprecation_warnings(
                result, censored,
            ));
        }
    }
    out
}

/// What the shown `warnings` are registered as. A deprecation's text is only shown: the result
/// keeps it in `deprecations`. A shown text with a NUL in it registers what follows the NUL.
pub(super) fn registered_warnings(warnings: &[String]) -> Vec<&str> {
    warnings
        .iter()
        .filter_map(|w| match w.strip_prefix(crate::render::RAW_WARNING) {
            Some(raw) => raw.split_once('\0').map(|(_, kept)| kept),
            None => Some(w.as_str()),
        })
        .collect()
}

/// What is printed for a warning of a result.
fn shown_warning(warning: &Value, censored: bool) -> String {
    let text = warning_text(warning);
    match warning.get("event").and_then(event_traceback) {
        Some(traceback) if !censored => {
            let raw = crate::render::RAW_WARNING;
            format!("{raw}[WARNING]: {text}\n\n{traceback}\n\n\0{text}")
        }
        _ => text,
    }
}

/// `format_event_traceback`: the traceback of `event` behind those of its causes, the deepest
/// first, or `None` when the module sent none.
pub(super) fn event_traceback(event: &Value) -> Option<String> {
    let text = |value: &Value, key: &str| Some(value.get(key)?.as_str()?.to_string());
    text(event, "formatted_traceback")?;
    let mut segments = Vec::new();
    let mut next = Some(event);
    while let Some(event) = next {
        let own = text(event, "formatted_traceback");
        segments.push(own.unwrap_or_else(|| "(traceback missing)\n".into()));
        let chain = event.get("chain").filter(|chain| !chain.is_null());
        if let Some(chain) = chain {
            let reason = text(chain, "traceback_reason").unwrap_or_default();
            segments.push(format!("\n{reason}\n\n"));
        }
        next = chain.and_then(|chain| chain.get("event"));
    }
    segments.reverse();
    Some(segments.concat().trim().to_string())
}

/// A warning as the reference registers and shows it. A string is kept as it is. A module of
/// ansible-core 2.19 answers a `WarningSummary` object, rendered as `format_event_brief_message`
/// renders it: the event's `msg`, then each cause its chain follows, joined by `concat_message`
/// (`left.rstrip(". ") + ": " + right`), a part that already ends with what follows it kept
/// alone. Anything else is shown as its JSON.
pub(super) fn warning_text(warning: &Value) -> String {
    if let Value::String(text) = warning {
        return text.to_string();
    }
    let mut parts = Vec::new();
    let mut event = warning.get("event");
    while let Some(msg) = event.and_then(|e| e.get("msg")).and_then(Value::as_str) {
        parts.push(msg);
        event = event
            .and_then(|e| e.get("chain"))
            .filter(|chain| chain.get("follow") == Some(&Value::Bool(true)))
            .and_then(|chain| chain.get("event"));
    }
    let Some((deepest, outer)) = parts.split_last() else {
        return warning.to_string();
    };
    let mut message = (*deepest).to_string();
    for part in outer.iter().rev() {
        message = if part.ends_with(&message) {
            (*part).to_string()
        } else {
            format!("{}: {message}", part.trim_end_matches(['.', ' ']))
        };
    }
    message
}

/// `tree` with the masks of the objects ansible-core keeps in a registered result: each item of
/// `deprecations` is a `DeprecationSummary` with a `PluginInfo` as its `deprecator`, which a
/// template reads as mappings. Measured on ansible-core 2.22.1: each item of `warnings` is a plain
/// string, which `ansible._protomatter.unmask(['WarningSummary'])` leaves a string, unless
/// `warnings` says the value is the task's own result (`_task.result`), where each is a
/// `WarningSummary`.
pub(in crate::executor) fn with_masks(
    value: &Value,
    tree: Option<TagTree>,
    warnings: bool,
) -> Option<TagTree> {
    let mask = |class| {
        crate::tags::intern(TagSet {
            masked: Some(class),
            ..TagSet::default()
        })
    };
    let list = |key| value.get(key).and_then(Value::as_array);
    let mut masks = Vec::new();
    if let Some(deprecations) = list("deprecations") {
        let items = deprecations
            .iter()
            .enumerate()
            .filter(|(_, item)| item.is_object())
            .map(|(i, item)| {
                let deprecator = item
                    .get("deprecator")
                    .filter(|d| d.is_object())
                    .map(|_| ("deprecator".to_string(), TagTree::Leaf(mask("PluginInfo"))));
                let own = mask("DeprecationSummary");
                let tree = TagTree::node(own, Children::Map(deprecator.into_iter().collect()));
                (i, tree.unwrap_or(TagTree::Leaf(own)))
            })
            .collect();
        masks.extend(
            TagTree::node(TagSetId::NONE, Children::Seq(items)).map(|t| ("deprecations", t)),
        );
    }
    if warnings && let Some(list) = list("warnings") {
        let items = (0..list.len())
            .filter(|&i| list[i].as_str().is_some())
            .map(|i| (i, TagTree::Leaf(mask("WarningSummary"))))
            .collect();
        masks.extend(TagTree::node(TagSetId::NONE, Children::Seq(items)).map(|t| ("warnings", t)));
    }
    if masks.is_empty() {
        return tree;
    }
    let (own, mut children) = match tree {
        Some(TagTree::Node(own, Children::Map(entries))) => (own, entries.into_iter().collect()),
        Some(tree) => (tree.own(), Vec::new()),
        None => (TagSetId::NONE, Vec::new()),
    };
    children.retain(|(key, _): &(String, TagTree)| masks.iter().all(|(masked, _)| key != masked));
    children.extend(masks.into_iter().map(|(key, tree)| (key.to_string(), tree)));
    TagTree::node(own, Children::Map(children.into()))
}
