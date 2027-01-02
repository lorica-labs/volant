// SPDX-License-Identifier: GPL-3.0-or-later
//! Rendering one task for one host: variables, escalation, environment and loop items.

use std::sync::Mutex;

use crate::value::TaskResult;
use crate::value::{Map, Value};
use volant_protocol::modules::short_name;

use crate::compile::Step;
use crate::playbook::python_repr;
use crate::template::{ALLITEMS_KEY, Templar, TemplateError};
use crate::transport::ConnectionDefaults;
use crate::vars::VarStore;

use super::coordinator::Progress;

mod carry;
mod connect;
mod escalation;
mod fields;
mod item;
mod keyword;
mod label;
mod late;
mod loops;
mod plan;
mod play_context;
mod plugin_vars;
mod previous;
pub(in crate::executor) mod undecryptable;
pub(in crate::executor) mod undefined;
mod vars;

pub(in crate::executor) use escalation::retry_name;
pub(in crate::executor) use item::{
    FINALIZING, Item, NOTIFY_FAILED, Prepared, failed_result, failure_text, pause_of,
    undefined_name,
};
pub(crate) use keyword::command_line_modes;
pub(in crate::executor) use keyword::strict_boolean;
pub(in crate::executor) use label::*;
pub(in crate::executor) use late::{
    hide_after_failure, item_ignores_unreachable, item_no_log, mark_unread, resolve,
    strategy_reads_as_true, warn_of_skipped,
};
pub(in crate::executor) use plan::{Gate, Kept, PlayPlan, Strategy};
pub(in crate::executor) use plugin_vars::{before_batch, hear_vars};
pub(in crate::executor) use previous::{Previous, lay_before, lay_received, results_of};
pub(in crate::executor) use vars::host_vars;
use vars::{Named, delegate_host_vars, merged_vars, resolved};

use carry::{Carry, defers};
pub(in crate::executor) use carry::{carry_on, render_deferred};
use connect::{
    connect_for, delegate_for, delegate_of_item, item_transports, refuse_item_delegates, unplugged,
};
use escalation::{escalation_for, plugin_kind};
pub(crate) use fields::render_default;
use fields::{failed_fields, render_fields};
use item::notify_for;
pub(in crate::executor) use loops::extended;
pub(in crate::executor) use loops::undefined_causes;
use loops::{LoopOptions, loop_list, loop_options, named_undefined, with_lookup_items};
pub(crate) use play_context::is_connection_name;

#[expect(
    clippy::too_many_arguments,
    reason = "the driver's whole context, plus the warnings the render raises on its way"
)]
#[expect(clippy::too_many_lines)]
pub(super) fn prepare(
    step: &Step,
    host: &str,
    plan: &PlayPlan,
    live: &Progress,
    templar: &Templar,
    store: &Mutex<VarStore>,
    defaults: &ConnectionDefaults,
    warnings: &mut Vec<String>,
) -> Result<Prepared, TemplateError> {
    let task = &step.task;
    let _searching = crate::template::InAction::enter(&task.module);
    let playbook_dir = store
        .lock()
        .expect("vars lock")
        .playbook_dir()
        .to_path_buf();
    // A looped `set_fact` hands what it sets to the items after it, so it keeps the variables
    // before they resolve each other: see `carry`.
    // ansible-core 2.22 lays an item's facts over the next item's variables unless they go to
    // the host the task is delegated to.
    let carries = task.loop_items.is_some()
        && short_name(&task.module) == "set_fact"
        && !(task.delegate_to.is_some() && task.delegates_facts());
    let merged = merged_vars(
        host,
        Named::ByTheRun,
        plan,
        &task.vars,
        step.role,
        step.include_params.as_deref(),
        live,
        store,
        &step.origin,
        &playbook_dir,
    );
    let previous = Previous::of(task, &merged, templar);
    let mut carry = carries.then(|| Carry::new(merged.clone()));
    let rebound = loops::built_from_rebound(task, &merged);
    let mut base = resolved(merged, templar);
    // Measured on ansible-core 2.19.12: `environment` reads the task's layers as written,
    // outermost first, whatever a variable of that name holds, and renders their templates.
    let environment = Value::from(task.environment.clone());
    let origin = crate::tags::origin_described("the task's environment");
    let tree = crate::tags::uniform(&environment, origin, true);
    base.insert_tagged("environment".into(), environment, tree);
    // Every item of a loop starts from these variables. They are shared rather than copied
    // into each item, so that the memory of a loop does not grow with the size of what the host
    // holds, a registered result for one.
    let mut base = if task.loop_items.is_some() {
        base.shared_by_items()
    } else {
        base
    };
    // Whether the list this loop walks came from a managed host. A loop over a literal list the
    // playbook wrote binds author content; one over `{{ r.stdout_lines }}` binds data, and the
    // items of such a loop are never rendered again.
    let mut items_from_host = false;
    // The groups and keys of `module_defaults`, and the lookups of a `with_` loop, that an include
    // brought in while the play runs have not been asked about yet. A loop over a lookup nothing
    // answers to is refused before its terms are read.
    if !task.module_defaults.is_empty() || task.loop_with.is_some() {
        plan.steps()
            .resolved
            .ensure([task], templar.bridge().map(|bridge| &**bridge))
            .map_err(TemplateError)?;
    }
    // An undefined variable in the loop is kept rather than raised, the way the reference's
    // `TaskExecutor.run` keeps `_loop_eval_error`: the task's `when`, read without an item,
    // decides first, and the error is raised only if the task would run. Any other loop error
    // is raised at once, as there.
    let mut loop_error = None;
    crate::template::take_markup();
    let listed = match &task.loop_items {
        None => None,
        Some(raw) if let Some(lookup) = &task.loop_with => {
            Some(with_lookup_items(templar, lookup, raw, &base))
        }
        Some(raw) => Some(loop_list(templar, task, raw, &base)),
    };
    if crate::template::take_markup() {
        warnings.push(fields::markup_warning(task.value_origins.get("loop")));
    }
    let mut trees = Vec::new();
    let elements: Vec<Option<Value>> = match listed {
        None => vec![None],
        Some(Ok((list, tainted))) => {
            items_from_host = tainted;
            let (items, item_trees) = list.into_iter().map(|(v, t)| (Some(v), t)).unzip();
            trees = item_trees;
            items
        }
        Some(Err(e)) if e.is_undefined() => {
            loop_error = Some(match &task.loop_items {
                Some(raw) => named_undefined(raw, e),
                None => e,
            });
            vec![None]
        }
        Some(Err(e)) => return Err(e),
    };
    let mut items = Vec::new();
    // What `delegate_to` rendered to for each item, in step with `items`.
    let mut delegates = Vec::new();
    // What `ansible_loop` reads: every item, kept only when the loop asks for `extended`.
    let options = if task.loop_items.is_some() {
        loop_options(task, &base, templar)?
    } else {
        LoopOptions {
            extended: false,
            allitems: true,
            pause: None,
            loop_var: task.loop_var.clone(),
        }
    };
    let list: Vec<&Value> = if options.extended {
        elements.iter().flatten().collect()
    } else {
        Vec::new()
    };
    let list_value = (options.extended && options.allitems)
        .then(|| Value::Array(list.iter().map(|v| (*v).clone()).collect::<Vec<_>>().into()));
    // The list of all the items is one value for the loop: an item reads it through
    // `ansible_loop.allitems`, see `ALLITEMS_KEY`.
    if let Some(all) = &list_value {
        base.base.insert(ALLITEMS_KEY.into(), all.clone(), None);
    }
    let mut notify_failures = 0;
    let mut first_notify_error: Option<TemplateError> = None;
    // A keyword that does not render fails the task further on, with its own message.
    let keywords = connect_for(task, &base, templar).unwrap_or_default();
    let fallbacks = play_context::Fallbacks {
        defaults,
        keywords: &keywords,
        pipelining: crate::executor::run::pipelining_configured(),
    };
    for (index, element) in elements.iter().cloned().enumerate() {
        let mut vars = carry
            .as_ref()
            .map_or_else(|| base.clone(), |c| c.vars(&base));
        if let Some(el) = &element {
            let tree = trees[index].clone();
            let tree = if items_from_host {
                Some(crate::tags::from_host(tree))
            } else {
                tree
            };
            vars.insert_tagged(options.loop_var.clone(), el.clone(), tree);
            vars.insert(
                "ansible_loop_var".into(),
                Value::from(options.loop_var.clone()),
            );
            if let Some(name) = &task.index_var {
                vars.insert(name.clone(), Value::from(index));
                vars.insert("ansible_index_var".into(), Value::from(name.clone()));
            }
            if options.extended {
                let last = list.len() - 1;
                let mut ansible_loop = Map::new();
                ansible_loop.insert("index".into(), Value::from(index + 1));
                ansible_loop.insert("index0".into(), Value::from(index));
                ansible_loop.insert("first".into(), Value::Bool(index == 0));
                ansible_loop.insert("last".into(), Value::Bool(index == last));
                ansible_loop.insert("length".into(), Value::from(list.len()));
                ansible_loop.insert("revindex".into(), Value::from(list.len() - index));
                ansible_loop.insert("revindex0".into(), Value::from(last - index));
                if index < last {
                    ansible_loop.insert("nextitem".into(), list[index + 1].clone());
                }
                if index > 0 {
                    ansible_loop.insert("previtem".into(), list[index - 1].clone());
                }
                // Its items are the loop's, so they are as much a managed host's as the
                // loop variable is.
                if items_from_host {
                    vars.insert_from_host("ansible_loop".into(), Value::from(ansible_loop));
                } else {
                    vars.insert("ansible_loop".into(), Value::from(ansible_loop));
                }
            }
            for (name, template) in &rebound {
                vars.insert_tagged(name.clone(), template.clone(), rebound.tree(name).cloned());
            }
            // Variables naming the loop variable could not resolve before it was bound. One of
            // them may be built from the item, so this pass widens the set the same way.
            crate::profile::count(crate::profile::Counter::RenderVars, 1);
            if let (0, Some(previous)) = (index, &previous) {
                previous.lay(task, &mut vars, &[], templar);
            } else {
                vars.map = templar.resolve_vars(&vars);
            }
        }
        let delegate = delegate_of_item(task, &mut vars, templar);
        let delegate_name = delegate.as_ref().ok().and_then(Option::as_ref);
        play_context::update_vars(
            &mut vars,
            delegate_name.map(|(n, _)| n.as_str()),
            &fallbacks,
        );
        delegates.push(delegate);
        let (label, label_error) = label_for(task, element.as_ref(), &vars, templar);
        // A field of a loop item that fails to render fails that item alone, when the loop
        // reaches it. Measured on ansible-core 2.19.12: `failed: [h] (item=2)` between two items
        // that ran, then `One or more items failed`; an item behind a `break_when` that ended
        // the loop shows nothing. A task with no item fails as a whole.
        let (rendered, deprecations) = if index > 0 && previous.is_some() {
            (Ok(previous::waiting()), Vec::new())
        } else {
            crate::playbook::shown_by(|| {
                render_fields(
                    task,
                    plan,
                    templar,
                    &vars,
                    &fields::Noting {
                        prepare: crate::profile::next_prepare(),
                        host,
                        later_item: index > 0,
                        item: index,
                        loop_names: [
                            options.loop_var.as_str(),
                            task.index_var.as_deref().unwrap_or_default(),
                            "ansible_loop",
                        ],
                        defer: index > 0 && defers(task, &options, carry.as_ref()),
                    },
                    &mut loop_error,
                    warnings,
                )
            })
        };
        let fields = match rendered {
            Ok(fields) => fields,
            Err(err) if element.is_some() => failed_fields(task, &err),
            Err(err) => return Err(err),
        };
        // As `environment`: a keyword the reference renders before the module runs, so an
        // undefined name fails the task even when nothing changes, and a skipped item renders none.
        // In a loop a `notify` that fails to render fails that item only, and the other items
        // run: measured, `failed: [h] (item=2)` between two `changed` items.
        let (notify, skipped) = if fields.skipped.is_some() {
            (Vec::new(), fields.skipped)
        } else {
            match notify_for(task, &vars, templar) {
                Ok(names) => (names, None),
                Err(err) if task.loop_items.is_some() => {
                    notify_failures += 1;
                    first_notify_error.get_or_insert_with(|| err.clone());
                    (
                        Vec::new(),
                        Some(TaskResult::failed_with(failure_text(&err))),
                    )
                }
                Err(err) => return Err(err),
            }
        };
        let mut item = Item {
            element,
            label,
            args: fields.args,
            args_untrusted: fields.args_untrusted,
            args_tags: fields.args_tags,
            vars,
            environment: fields.environment,
            skipped,
            ignore_errors: fields.ignore_errors,
            check_mode: fields.check_mode,
            diff: fields.diff,
            action_vars: std::sync::OnceLock::new(),
            set_fact_names: std::sync::OnceLock::new(),
            notify,
            label_error,
            deferred: fields.deferred,
            deprecations,
            previous: previous.clone(),
            escalation: None,
            delegate: None,
        };
        if let Some(carry) = &mut carry
            && !item.deferred
        {
            carry.take(&item, templar);
        }
        settle_label(task, &mut item);
        items.push(item);
    }
    // Every item failing to render its `notify` is the task's own failure.
    if let Some(err) = first_notify_error.filter(|_| notify_failures == items.len()) {
        return Err(err);
    }
    // Only when every item was left out: an item that failed to render fails the task.
    if items
        .iter()
        .all(|i| i.skipped.as_ref().is_some_and(|r| !r.failed()))
    {
        return Ok(Prepared::Skipped(items));
    }
    let delegate = delegate_for(host, &mut items, delegates)?;
    // A word that names no action fails on the controller before any link is opened.
    if carry::is_local(&task.module)
        || crate::action_plugins::controller_side(&task.module)
        || crate::playbook::names_no_action(&task.module)
    {
        late::check_become(task, plan, &base, templar)?;
        if delegate.is_none() {
            unplugged(task, host, (&base, templar, defaults), &mut items, warnings);
        }
        let carry = carry.map(Box::new);
        return Ok(Prepared::Local(
            items,
            delegate.map(|(name, _)| name),
            carry,
        ));
    }
    let connect = Box::new(connect_for(task, &base, templar)?);
    // A delegate's variables come back merged under the full precedence, like any host's: its
    // connection is decided by `-e ansible_connection=local`, by a `group_vars` file and by the
    // task's own `vars:` exactly as the delegating host's is. Measured on ansible-core 2.19.12:
    // a `delegate_to` naming a host the inventory has never heard of is connected to rather than
    // refused - `delegate_to: nosuch` reports `fatal: [h1 -> nosuch]: UNREACHABLE!` with ssh's
    // own resolution error and exits 4 - so an unknown name is an ssh target of that name, not a
    // load-time error. The implicit spellings get their local connection from
    // `VarStore::for_host`, which is where every host's view is built and where the delegating
    // host's own implicit `localhost` gets it too.
    let delegate_vars = |name: &str, data| {
        delegate_host_vars(
            name,
            Named::ByDelegate { data },
            plan,
            &task.vars,
            step.role,
            step.include_params.as_deref(),
            live,
            templar,
            store,
            &step.origin,
            &playbook_dir,
        )
    };
    let delegate =
        delegate.map(|(name, data)| Box::new((name.clone(), delegate_vars(&name, data))));
    // From the delegating host's own variables, measured on ansible-core 2.19.12:
    // `ansible_become_user` under a `delegate_to` still reads the value the **delegating**
    // host carries, while `ansible_host` and `ansible_connection` read the delegate's. So the
    // link goes to the delegate and escalates to the user the task's own host asked for.
    let escalation = escalation_for(task, plan, (&base, &mut items), defaults, templar)?;
    let keywords = (defaults, &*connect);
    let escalation = item_transports(
        &mut items,
        (host, &base),
        keywords,
        (escalation, delegate.as_deref()),
        delegate_vars,
    )
    .map(Box::new);
    if let Some(kind) = plugin_kind(task, &base, templar, escalation.as_deref())? {
        refuse_item_delegates(task, &mut items);
        return Ok(Prepared::Remote(
            items,
            escalation,
            delegate,
            None,
            Some(kind),
            connect,
        ));
    }
    // The module's half of the payload, when this module is one the run built one for. The
    // interpreter is not here: it is the host's, and no link to it exists yet.
    //
    // A Python module the union does not hold is one nothing could have named when the union was
    // built - a dynamic include resolves its file while the play runs - and it travels with no
    // payload, which the batch refuses by name rather than sending.
    let payload = plan
        .python
        .as_ref()
        .and_then(|union| union.payload(&task.module))
        .map(Box::new);
    Ok(Prepared::Remote(
        items, escalation, delegate, payload, None, connect,
    ))
}

/// The `(item=...)` label: Python's `str` of the item, which is a string as it is and anything
/// else as its `repr`. Measured on ansible-core 2.19.12: `(item={'r': 1, 'd': 'nan'})` in the
/// playbook's key order, `(item=[1, 'a', True, None])`, and bytes as `(item=b'abc')`.
pub(crate) fn display(v: &Value) -> String {
    match v {
        Value::String(s) => crate::template::kept_repr(s).unwrap_or_else(|| s.to_string()),
        other => python_repr(other),
    }
}

#[cfg(test)]
mod tests;
