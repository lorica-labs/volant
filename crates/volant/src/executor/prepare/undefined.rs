// SPDX-License-Identifier: GPL-3.0-or-later
//! How a task that dies on a name with no value is worded, and the chain and place its error
//! carries: its arguments, its `when` and its `loop_control` fields.

use crate::value::Value;

use crate::playbook::PlayTask;
use crate::template::{Templar, TemplateError};
use crate::value::TaskResult;

/// What the reference puts before the sentence of a condition it cannot evaluate.
pub(in crate::executor) const CONDITIONAL: &str = "Error while evaluating conditional: ";

/// What the reference puts before Python's error in a template, and in a condition.
const RENDERING: &str = "Error rendering template: ";
pub(super) const EXPRESSION: &str = "Error rendering expression: ";

/// What the reference puts in front of the error of a `when` it could not evaluate, since
/// ansible-core 2.22: a link of its own at the condition, merged with the error behind it when
/// the two share their place and help.
const WHEN_FAILED: &str = "A 'when' expression failed.";

/// What a `when` that fails reports: the error a loop kept, which is the loop's to raise, else
/// `err`, worded as the reference words a condition that read a missing name, behind
/// [`WHEN_FAILED`].
pub(super) fn when_error(err: TemplateError, kept: Option<&TemplateError>) -> TemplateError {
    if let Some(kept) = kept {
        return kept.clone();
    }
    let sentence = condition_sentence(err);
    let sentence = sentence
        .0
        .strip_prefix("Task failed: ")
        .unwrap_or(&sentence.0);
    TemplateError(format!(
        "Task failed: {}",
        crate::render::concat_message(WHEN_FAILED, sentence)
    ))
}

/// `err`, the error of one condition, worded as the reference words it.
fn condition_sentence(err: TemplateError) -> TemplateError {
    match err {
        err if err.is_undefined() => TemplateError(format!("{CONDITIONAL}{}", err.0)),
        err if err.0 == crate::template::UNTRUSTED || err.0 == crate::playbook::MUST_BE_STRINGS => {
            TemplateError(format!("Task failed: {}", err.0))
        }
        // A lookup's failure is the reference's `Task failed: <plugin sentence>`, with the
        // sentence again at the `when`; a `with_` loop's lookup has no task around it.
        err if super::item::is_loop_lookup_failure(&err) => {
            TemplateError(format!("Task failed: {}", err.0))
        }
        // A condition is an expression: Python's error in it is worded as one, measured on
        // ansible-core 2.19.12 for `when: 1 + 'a'`.
        err => match err.0.strip_prefix(RENDERING) {
            Some(python) => TemplateError(format!("{EXPRESSION}{python}")),
            None if err.0.starts_with(crate::vault::UNDECRYPTABLE) => {
                TemplateError(format!("{EXPRESSION}{}", err.0))
            }
            None => err,
        },
    }
}

/// `message` without the [`WHEN_FAILED`] in front of it, `Task failed: ` kept, and whether it had
/// one.
fn without_when_failed(message: &str) -> (std::borrow::Cow<'_, str>, bool) {
    let head = format!("Task failed: {}: ", WHEN_FAILED.trim_end_matches('.'));
    match message.strip_prefix(&head) {
        Some(rest) => (format!("Task failed: {rest}").into(), true),
        None => (message.into(), false),
    }
}

/// Whether `err` is the error of a `when` that is no expression.
fn is_broken_when(err: &TemplateError) -> bool {
    without_when_failed(&err.0).0 == format!("Task failed: {}", crate::playbook::MUST_BE_STRINGS)
}

/// The `[ERROR]` of a `meta` whose condition could not be evaluated: the sentence, at where the
/// `when` was written.
pub(in crate::executor) fn meta_error(task: &PlayTask, err: &TemplateError) -> String {
    // The reference's strategy evaluates a `meta`'s condition itself, with no `when` link.
    let (message, _) = without_when_failed(&err.0);
    let sentence = message.strip_prefix("Task failed: ").unwrap_or(&message);
    let origin = task.value_origins.get("when").or(task.origin.as_ref());
    match origin {
        Some(origin) => format!("{sentence}\n{}", crate::render::source_context(origin)),
        None => sentence.to_string(),
    }
}

/// The chain of a task whose `when` could not be evaluated, the condition's sentence at where the
/// `when` was written, or whose keyword did not render ([`keyword_causes`]).
pub(in crate::executor) fn conditional_causes(task: &PlayTask, message: &str) -> Option<Value> {
    when_causes(task, message).or_else(|| keyword_causes(task, message))
}

/// Where the first condition of `list` that is no expression was written, when `sentence` is the
/// error it raises: the conditions are evaluated in order, so it is the one that failed.
pub(in crate::executor) fn broken_at(
    list: &[String],
    sentence: &str,
) -> Option<crate::playbook::Origin> {
    if sentence != crate::playbook::MUST_BE_STRINGS {
        return None;
    }
    list.iter()
        .find_map(|c| crate::playbook::broken_condition(c))?
        .1
}

fn when_causes(task: &PlayTask, message: &str) -> Option<Value> {
    let (message, wrapped) = without_when_failed(message);
    let chain = condition_causes(task, &message)?;
    if !wrapped {
        return Some(chain);
    }
    // `format_event_verbose_message` merges the `when` link with the condition's own when they
    // share their place and carry no help; the link is at the condition's place either way.
    let Value::Array(mut chain) = chain else {
        return Some(chain);
    };
    let links = std::sync::Arc::make_mut(&mut chain);
    let first = links.first()?.clone();
    if first.get("help").is_some() {
        let mut link = first;
        if let Value::Object(map) = &mut link {
            let map = std::sync::Arc::make_mut(map);
            map.insert("msg".into(), WHEN_FAILED.into());
            map.swap_remove("help");
        }
        links.insert(0, link);
    } else if let Value::Object(map) = &mut links[0] {
        let map = std::sync::Arc::make_mut(map);
        let msg = map.get("msg").and_then(Value::as_str).unwrap_or_default();
        let merged = crate::render::concat_message(WHEN_FAILED, msg);
        map.insert("msg".into(), merged.into());
    }
    super::undecryptable::behind(links);
    Some(Value::Array(chain))
}

fn condition_causes(task: &PlayTask, message: &str) -> Option<Value> {
    let sentence = message.strip_prefix("Task failed: ").unwrap_or(message);
    // A lookup's sentence without `Task failed: ` is a `with_` loop's, shown with no task around it.
    let lookup = message.starts_with("Task failed: The lookup plugin '");
    // A syntax error in the condition is its own sentence at the condition, as Jinja words it.
    let syntax = sentence.starts_with("Syntax error in ");
    let help = match sentence {
        crate::template::UNTRUSTED => Some(crate::template::UNTRUSTED_HELP),
        crate::playbook::MUST_BE_STRINGS => Some(crate::playbook::MUST_BE_STRINGS_HELP),
        text => crate::template::broken_help(text),
    };
    if sentence.starts_with(CONDITIONAL)
        || sentence.starts_with(EXPRESSION)
        || lookup
        || syntax
        || help.is_some()
    {
        // A condition that is no expression is placed where it was written, whichever layer.
        let broken = broken_at(&task.when, sentence);
        let at = broken.as_ref().or(task.value_origins.get("when"));
        return Some(crate::value::json!([crate::render::cause(
            sentence, at, help
        )]));
    }
    // A plugin's own failure stands as the condition's error, with the causes it has behind it.
    // (a `with_` loop's lookup has no task around it, so it is not this chain)
    if (message.starts_with("Task failed: ") || !sentence.starts_with("The lookup plugin '"))
        && sentence.starts_with("The ")
        && crate::template::is_plugin_failure(sentence)
    {
        let (sentence, behind) = split_plugin_failure(sentence);
        let mut chain = vec![crate::render::cause(
            &sentence,
            task.value_origins.get("when"),
            None,
        )];
        chain.extend(behind);
        return Some(Value::from(chain));
    }
    None
}

/// The chain of a task keyword that failed to render: measured on ansible-core 2.19.12, one cause,
/// the keyword's sentence at where its value was written (`check_mode`, `diff`, `ignore_errors`,
/// `notify`). A keyword whose value has no recorded place has no chain.
fn keyword_causes(task: &PlayTask, message: &str) -> Option<Value> {
    let sentence = message.strip_prefix("Task failed: ").unwrap_or(message);
    let key = keyword_named(sentence)?;
    let flag = task.deferred.origins.get(key);
    let origin = flag.or_else(|| task.value_origins.get(key))?;
    // A literal `timeout` that is no number, and a boolean keyword that does not convert:
    // measured, the keyword's sentence and the value's, both at the value, as for `retries`
    // (`run::retry`). A name with no value is one cause, the whole sentence.
    let literal_timeout = key == "timeout"
        && task
            .deferred
            .timeout
            .as_deref()
            .is_some_and(|raw| !Templar::is_template(raw));
    if let Some(value) = sentence.strip_prefix(&format!("Error processing keyword '{key}': "))
        && (literal_timeout || value.starts_with("The value "))
    {
        return Some(crate::value::json!([
            crate::render::cause(
                &format!("Error processing keyword '{key}'."),
                Some(origin),
                None
            ),
            crate::render::cause(value, Some(origin), None)
        ]));
    }
    Some(crate::value::json!([crate::render::cause(
        sentence,
        Some(origin),
        None
    )]))
}

/// Whether `raw` is the template a number written as is waits as (`playbook::deferred`).
fn written_number(raw: &str) -> bool {
    raw.strip_prefix("{{ ")
        .and_then(|n| n.strip_suffix(" }}"))
        .is_some_and(|n| n.parse::<f64>().is_ok())
}

/// The keyword an `Error processing keyword '...'` sentence names.
fn keyword_named(sentence: &str) -> Option<&str> {
    sentence
        .strip_prefix(super::item::KEYWORD_ERROR)?
        .strip_prefix('\'')?
        .split('\'')
        .next()
}

/// Makes `result` the error of a `loop_control` keyword that read a missing name or rendered a
/// value that does not convert. Measured on ansible-core 2.19.12: the error has no `Task failed: `
/// and points at the value; for a value that does not convert, the keyword's sentence heads the
/// block there and the conversion's follows as its cause, at the same place.
pub(in crate::executor) fn mark_keyword(
    task: &PlayTask,
    err: &TemplateError,
    result: &mut TaskResult,
) {
    // A loop that renders a value no variable can hold: measured, the message has no `Task
    // failed: `, the block starts at the loop with `Error rendering template.`, and the refusal
    // follows with the value.
    if let Some(reason) = err.0.strip_prefix("Error rendering template: ")
        && let Some(repr) = unstored_repr(reason)
        && task.loop_items.as_ref().is_some_and(Value::is_string)
    {
        let at = crate::render::cause("", task.value_origins.get("loop"), None);
        let chain = crate::value::json!([
            crate::render::lead("Error rendering template."),
            unknown_cause(reason, &repr)
        ]);
        result.0.insert("msg".into(), err.0.clone().into());
        result
            .0
            .insert(crate::render::ERROR_KEY.into(), err.0.clone().into());
        result.0.insert(crate::render::AT_KEY.into(), at);
        result.0.insert(crate::render::CHAIN_KEY.into(), chain);
        return;
    }
    // A `loop_var` or `index_var` that names no variable: the block starts at no place.
    if let Some((key, why)) = err
        .0
        .strip_prefix("Invalid '")
        .and_then(|r| r.split_once("': "))
        && let Some(origin) = task.value_origins.get(&format!("loop_control.{key}"))
    {
        let chain = crate::value::json!([
            crate::render::lead(&format!("Invalid '{key}'.")),
            crate::render::cause(why, Some(origin), Some(crate::playbook::NAMES_HELP))
        ]);
        result.0.insert("msg".into(), err.0.clone().into());
        result
            .0
            .insert(crate::render::ERROR_KEY.into(), err.0.clone().into());
        let nowhere = crate::value::json!({ crate::render::NOWHERE: true });
        result.0.insert(crate::render::AT_KEY.into(), nowhere);
        result.0.insert(crate::render::CHAIN_KEY.into(), chain);
        return;
    }
    let not_a_list = err.0.starts_with(super::loops::NOT_A_LIST);
    if err.0 == super::loops::OMIT_SCALAR || not_a_list {
        let help = not_a_list.then_some(super::loops::NOT_A_LIST_HELP);
        let at = crate::render::cause("", task.value_origins.get("loop"), help);
        result
            .0
            .insert(crate::render::ERROR_KEY.into(), err.0.clone().into());
        result.0.insert(crate::render::AT_KEY.into(), at);
        // Measured: the result has no traceback, and the message, which names only a type, is
        // shown under `no_log` too.
        if not_a_list {
            let traceback = "(traceback unavailable)";
            result.0.insert("exception".into(), traceback.into());
            result
                .0
                .insert(crate::render::SHOWN_KEY.into(), Value::Bool(true));
        }
        return;
    }
    // A `become` that does not convert fails the task as an unchanged one, measured.
    if err.0.contains("Error processing keyword 'become': ") {
        result.0.insert("changed".into(), Value::Bool(false));
    }
    // A boolean keyword's word that does not convert is shown under `no_log` too, measured: the
    // message holds the word the playbook wrote, nothing a template or a module produced.
    let sentence = err.0.strip_prefix("Task failed: ").unwrap_or(&err.0);
    if keyword_named(sentence)
        .and_then(|key| task.deferred.text(key))
        .is_some_and(|raw| !Templar::is_template(raw) || written_number(raw))
    {
        result
            .0
            .insert(crate::render::SHOWN_KEY.into(), Value::Bool(true));
    }
    // A `when` that is no expression fails the task as an unchanged one, with no traceback.
    if is_broken_when(err) {
        result.0.insert("changed".into(), Value::Bool(false));
        let traceback = "(traceback unavailable)";
        result.0.insert("exception".into(), traceback.into());
    }
    let Some((key, why, origin)) = loop_keyword(task, err) else {
        return;
    };
    let undefined = TemplateError(why.to_string()).is_undefined();
    if !undefined && !why.starts_with("The value ") {
        return;
    }
    result
        .0
        .insert(crate::render::ERROR_KEY.into(), err.0.clone().into());
    let at = crate::render::cause("", Some(origin), None);
    result.0.insert(crate::render::AT_KEY.into(), at);
    if !undefined {
        let chain = crate::value::json!([
            crate::render::lead(&format!("{}'{key}'.", super::item::KEYWORD_ERROR)),
            crate::render::cause(why, Some(origin), None)
        ]);
        result.0.insert(crate::render::CHAIN_KEY.into(), chain);
    }
}

/// The `loop_control` keyword a failure names, the sentence after it, and where its value was
/// written.
fn loop_keyword<'a>(
    task: &'a PlayTask,
    err: &'a TemplateError,
) -> Option<(&'a str, &'a str, &'a crate::playbook::Origin)> {
    let rest = err.0.strip_prefix(super::item::KEYWORD_ERROR)?;
    let (key, why) = rest.strip_prefix('\'')?.split_once("': ")?;
    let origin = task.value_origins.get(&format!("loop_control.{key}"))?;
    Some((key, why, origin))
}

/// The chain of a task whose arguments a plugin failed to render, as the reference prints it:
/// `Finalization of task args for '<action>' failed.` at the action's key, then the value it was
/// resolving at that value.
pub(in crate::executor) fn finalization_causes(task: &PlayTask, message: &str) -> Option<Value> {
    let rest = message.strip_prefix(super::item::FINALIZING)?;
    // A splat that did not render to arguments: its sentence at the template.
    if !rest.contains(&format!(": {}", crate::template::RESOLVING))
        && let Some((_, splat_at, _)) = task.splats.last()
        && let Some(cut) = rest.find(" failed: ")
    {
        let head = format!("{}{} failed.", super::item::FINALIZING, &rest[..cut]);
        let why = &rest[cut + " failed: ".len()..];
        let action = task.value_origins.get("action");
        let resolved = crate::render::cause(why, splat_at.as_ref(), None);
        return Some(Value::from(
            if task.origin.is_some() && task.origin.as_ref() == action {
                vec![
                    crate::render::lead(&format!("Task failed: {head}")),
                    resolved,
                ]
            } else {
                vec![crate::render::cause(&head, action, None), resolved]
            },
        ));
    }
    let at = rest.find(&format!(": {}", crate::template::RESOLVING))?;
    let head = format!("{}{}.", super::item::FINALIZING, &rest[..at]);
    let resolving = &rest[at + 2..];
    let key = resolving[crate::template::RESOLVING.len()..]
        .strip_prefix('\'')?
        .split('\'')
        .next()?;
    let origin = |name: &str| task.value_origins.get(name);
    // A vaulted value no secret opens is a third link, at the value: the argument's own link
    // ends at `Error rendering template.`.
    let (resolving, vaulted) = match resolving.split_once(": Error rendering template: ") {
        Some((before, reason)) if reason.starts_with(crate::vault::UNDECRYPTABLE) => (
            format!("{before}: Error rendering template."),
            Some(crate::render::cause(
                reason,
                crate::vault::failure_origin(reason).as_ref(),
                None,
            )),
        ),
        // A value no variable can hold: the argument's link ends at `Error rendering template.`,
        // and the refusal is a link of its own, with the value under `Origin: <unknown>`.
        Some((before, reason)) if let Some(repr) = unstored_repr(reason) => (
            format!("{before}: Error rendering template."),
            Some(unknown_cause(reason, &repr)),
        ),
        // An include a file of `lookup('template')` asked for: the argument's link ends at its
        // key, and the refusal is a link at that file.
        Some((before, reason))
            if crate::template::asked_in(&format!("Error rendering template: {reason}"))
                .is_some() =>
        {
            let said = format!("Error rendering template: {reason}");
            let file = crate::template::asked_in(&said).map(|f| crate::playbook::Origin {
                path: f.display().to_string().into(),
                line: 0,
                col: 0,
            });
            (
                format!("{before}."),
                Some(crate::render::cause(&said, file.as_ref(), None)),
            )
        }
        _ => (resolving.to_string(), None),
    };
    // A failure inside the template of a variable the value read is a third link, at that
    // template: the argument's own link ends at its key. So is one of a template inside a list or
    // a mapping, at that template, unless a plugin failed there.
    let said = format!("{}'{key}': ", crate::template::RESOLVING);
    let (resolving, inner) = match resolving.strip_prefix(&said).and_then(|reason| {
        let at = crate::template::inner_origin(reason).or_else(|| {
            let path = crate::template::nested_path(reason)?;
            let at = origin(&format!("args.{key}{path}"))?;
            (!crate::template::is_plugin_failure(reason)).then(|| Some(at.clone()))
        })?;
        Some((reason, at))
    }) {
        Some((reason, at)) => (
            format!("{}'{key}'.", crate::template::RESOLVING),
            Some(crate::render::cause(reason, at.as_ref(), None)),
        ),
        None => (resolving, None),
    };
    // A plugin that failed on an exception of its own is a block of its sentence, then one bare
    // block per cause.
    let (resolving, behind) = split_plugin_failure(&resolving);
    let resolved = crate::render::cause(&resolving, origin(&format!("args.{key}")), None);
    // A task with no name of its own starts where its action does, and the reference puts the
    // two links in one: the block opens with the finalization's sentence.
    // A syntax error is the head of the block itself, not a link behind it: measured on
    // ansible-core 2.19.12, `No filter named` prints one `caused by`, the value.
    let mut chain = if resolving.contains(crate::template::NO_FILTER)
        || (task.origin.is_some() && task.origin.as_ref() == origin("action"))
    {
        vec![
            crate::render::lead(&format!("Task failed: {head}")),
            resolved,
        ]
    } else {
        vec![
            crate::render::cause(&head, origin("action"), None),
            resolved,
        ]
    };
    chain.extend(vaulted);
    chain.extend(inner);
    chain.extend(behind);
    Some(Value::from(chain))
}

/// The `repr` of the value the refusal to store `reason` was about, when it is that refusal.
fn unstored_repr(reason: &str) -> Option<String> {
    crate::template::unstored(&format!("Error rendering template: {reason}"))
}

/// A link with no place in a file: its sentence, then `Origin: <unknown>` and `shown`, the way the
/// reference prints a value it cannot place.
fn unknown_cause(sentence: &str, shown: &str) -> Value {
    crate::render::cause(&format!("{sentence}\nOrigin: <unknown>"), None, Some(shown))
}

/// `text`, a message that ends with the failure of a bridged plugin, as the sentence of its own
/// block, and the bare blocks of its causes behind it.
fn split_plugin_failure(text: &str) -> (String, Vec<Value>) {
    let (sentence, behind) = crate::bridge::split_failure(text);
    (
        sentence,
        behind
            .iter()
            .map(|block| {
                crate::render::cause(block, crate::vault::failure_origin(block).as_ref(), None)
            })
            .collect(),
    )
}
