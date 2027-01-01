// SPDX-License-Identifier: GPL-3.0-or-later
//! Banners and result lines.

use std::collections::{HashMap, HashSet};

use tokio::sync::watch;

use crate::compile::{IncludeKind, Step, StepKind};
use crate::playbook::Play;
use crate::render::Renderer;
use crate::stats::{Outcome, Stats};

use super::super::report::{no_log_as_read, written_args};
use super::publish::task_name;
use super::types::{Event, Progress, Shade};
use crate::executor::RunState;
use crate::executor::prepare::PlayPlan;
/// The header of step `index`, for the drain paths that reach a banner after the step loop has
/// moved on. The step's name is rendered against the first host of the batch, which is the same
/// choice the step loop makes for a header a later host would have printed - and a host of this
/// batch rather than of the play, so a name naming its own host names one that ran.
pub(super) fn header_for(
    index: usize,
    plan: &PlayPlan,
    play_hosts: &[String],
    progress_tx: &watch::Sender<Progress>,
    state: &RunState,
    names: &HashMap<(String, usize), String>,
    out: &mut Renderer,
) {
    let compiled = plan.steps();
    let Some(step) = compiled.steps.get(index) else {
        return;
    };
    let Some(host) = play_hosts.first() else {
        return;
    };
    let live = progress_tx.borrow().clone();
    let spoken = names.get(&(host.clone(), index));
    let name = task_name(step, host, plan, &live, state, spoken);
    header(step, index, &name, plan, out);
}

/// The banner of a step the batch reaches together, named against `host`, and the lines
/// `show_per_host_start` puts under it: every host of the batch the step is for, or the first of
/// them for a step that runs once. A handler's hosts are the ones notified, so theirs are written
/// as each starts (see [`handler_started`]), and `meta` has none.
#[expect(
    clippy::too_many_arguments,
    reason = "what a banner reads: the step, the hosts it is for and the terminal"
)]
pub(super) fn step_banner(
    step: &Step,
    index: usize,
    host: &str,
    plan: &PlayPlan,
    progress_tx: &watch::Sender<Progress>,
    state: &RunState,
    names: &HashMap<(String, usize), String>,
    play_hosts: &[String],
    gone: &HashSet<String>,
    out: &mut Renderer,
) {
    let live = progress_tx.borrow().clone();
    let spoken = names.get(&(host.to_string(), index));
    let name = task_name(step, host, plan, &live, state, spoken);
    header(step, index, &name, plan, out);
    if !out.says_host_starts()
        || matches!(step.kind, StepKind::Handler(_))
        || step.task.module.rsplit('.').next() == Some("meta")
    {
        return;
    }
    let running = play_hosts.iter().filter(|host| {
        !gone.contains(*host)
            && !state.failed_hosts.contains(*host)
            && step.hosts.as_ref().is_none_or(|only| only.contains(host))
    });
    let count = if step.task.bypasses_host_loop() {
        1
    } else {
        play_hosts.len()
    };
    for host in running.take(count) {
        out.host_started(false, &name, host);
    }
}

/// `show_per_host_start` for a host that starts the handler `step`.
#[expect(
    clippy::too_many_arguments,
    reason = "what a handler's name reads, and the terminal"
)]
pub(super) fn handler_started(
    step: &Step,
    index: usize,
    host: &str,
    plan: &PlayPlan,
    progress_tx: &watch::Sender<Progress>,
    state: &RunState,
    names: &HashMap<(String, usize), String>,
    out: &mut Renderer,
) {
    if matches!(step.kind, StepKind::Handler(_)) && out.says_host_starts() {
        let live = progress_tx.borrow().clone();
        let spoken = names.get(&(host.to_string(), index));
        let name = task_name(step, host, plan, &live, state, spoken);
        out.host_started(true, &name, host);
    }
}

/// The banner one step gets: a handler says so, measured - `RUNNING HANDLER [second handler]`
/// where an ordinary task says `TASK [...]`.
pub(super) fn header(step: &Step, index: usize, name: &str, plan: &PlayPlan, out: &mut Renderer) {
    announce(step, index, name, false, plan, out);
}

/// [`header`], with `once` for a banner that comes back as hosts take turns.
fn announce(
    step: &Step,
    index: usize,
    name: &str,
    once: bool,
    plan: &PlayPlan,
    out: &mut Renderer,
) {
    out.set_action(&step.task.module);
    out.task_started(name, &step.task.module, step.task.origin.as_ref());
    let args = written_args(&step.task);
    out.task_args(args.as_deref());
    out.task_check_mode(step.task.check_mode.as_ref());
    match step.kind {
        StepKind::Handler(_) => out.handler(name),
        _ => out.task(name),
    }
    if let Some(origin) = &step.task.origin {
        out.task_path(origin);
    }
    // `profile_tasks` keys a task by its uuid, which a later `serial` batch runs again: the
    // step's place in the play stands for it.
    let path = path_of(step);
    out.task_began(&crate::render::Begun {
        key: &format!("{}#{name}", path.as_deref().unwrap_or("")),
        name,
        path,
        args: args.as_deref(),
        action: &step.task.module,
    });
    if out.hears_python() {
        out.hear_task(python_task(step, index, name, plan), once);
    }
}

/// `file:line` of the step, absolute.
fn path_of(step: &Step) -> Option<String> {
    step.task.origin.as_ref().map(|origin| {
        let file = std::path::absolute(&*origin.path)
            .unwrap_or_else(|_| std::path::PathBuf::from(&*origin.path));
        format!("{}:{}", file.display(), origin.line)
    })
}

/// The step as a Python plugin reads it, its arguments hidden when the task is `no_log`. A task
/// of a role carries the role, and its own name without the role's in front: `Task.get_name`
/// puts it back.
fn python_task(
    step: &Step,
    index: usize,
    name: &str,
    plan: &PlayPlan,
) -> crate::render::PythonTask {
    let task = &step.task;
    let path = path_of(step);
    let mut fields = crate::value::Map::new();
    let compiled = plan.steps();
    let role = step.role.and_then(|i| compiled.roles.get(i));
    let mut name = name;
    if let Some(role) = role {
        // `IncludeRole.get_name` never puts its role in front, and neither did the banner.
        if !matches!(step.kind, StepKind::Include(IncludeKind::Role)) {
            name = name
                .strip_prefix(&format!("{} : ", role.name))
                .unwrap_or(name);
        }
        let dir = &step.origin.role_dir;
        let role = crate::value::json!({"name": role.role_name, "collection": role.collection, "path": dir});
        fields.insert("role".into(), role);
    }
    fields.insert("name".into(), name.into());
    fields.insert("action".into(), task.module.clone().into());
    fields.insert("no_log".into(), no_log_as_read(task));
    fields.insert("tags".into(), task.tags.clone().into());
    fields.insert("path".into(), path.clone().into());
    let handler = matches!(step.kind, StepKind::Handler(_));
    fields.insert("handler".into(), handler.into());
    if !task.censors() {
        fields.insert("args".into(), task.args.clone().into());
    }
    if let Some(connection) = &task.connect.connection {
        fields.insert("connection".into(), connection.clone().into());
    }
    if task.register.is_some() {
        fields.insert("register".into(), task.register.to_value());
    }
    crate::render::PythonTask {
        uuid: path.unwrap_or_else(|| name.to_string()),
        meta: task.module.rsplit('.').next() == Some("meta"),
        fields,
        step: Some(index),
    }
}

/// What Python plugins hear of the sections around step `index`: a flush point the compiler put
/// in, and the `noop` that `force_handlers` fills an empty section with, which has no step here.
pub(super) fn hear_section(
    play: &Play,
    step: &Step,
    index: usize,
    plan: &PlayPlan,
    out: &mut Renderer,
) {
    let implicit = |step: &Step| matches!(step.kind, StepKind::Flush { explicit: false });
    if !out.hears_python() || !(implicit(step) || index == 0) {
        return;
    }
    if implicit(step) {
        out.hear_flush_point();
    }
    if !plan.force_handlers {
        return;
    }
    let closed = plan.steps().steps[..=index]
        .iter()
        .filter(|step| implicit(step))
        .count();
    let mut laid_out = 0;
    for empty in [
        play.pre_tasks.is_empty(),
        play.roles.is_empty() && play.tasks.is_empty(),
        play.post_tasks.is_empty(),
    ] {
        if !empty {
            laid_out += 1;
        } else if laid_out == closed {
            out.hear_implicit("noop");
        }
    }
}

/// The banner of step `index`, unless the last line printed already belonged to it: under `free`
/// and `host_pinned` a banner marks a switch from one task to another, and a run of lines for the
/// same task share the one.
#[expect(
    clippy::too_many_arguments,
    reason = "what a banner reads: the step, the host it is named against, the batch and the terminal"
)]
pub(super) fn switch_header(
    last: &mut Option<usize>,
    index: usize,
    host: &str,
    plan: &PlayPlan,
    progress_tx: &watch::Sender<Progress>,
    state: &RunState,
    names: &HashMap<(String, usize), String>,
    out: &mut Renderer,
) {
    if *last == Some(index) {
        return;
    }
    *last = Some(index);
    let compiled = plan.steps();
    let Some(step) = compiled.steps.get(index) else {
        return;
    };
    let live = progress_tx.borrow().clone();
    let spoken = names.get(&(host.to_string(), index));
    let name = task_name(step, host, plan, &live, state, spoken);
    announce(step, index, &name, true, plan, out);
}

/// Files what the coordinator learns from a result when it reads it, and hands the event back: a
/// failed task that counts fails the host for the exit code. Done on arrival, not when the line
/// is shown, so that a `clear_host_errors` read in between forgives it. A result held at the
/// prompt counts nothing here, and the answer does it.
pub(super) fn arrived(event: Event, stats: &mut Stats) -> Event {
    if let Event::Result {
        host,
        outcome: Outcome::Failed,
        counts: true,
        result,
        ..
    } = &event
        && !result.0.contains_key(crate::stats::RESCUED)
    {
        stats.fail(host);
    }
    event
}

/// A line a step printed as it ran. The lines under no banner are the `default` callback's own
/// `NOTIFIED HANDLER` lines.
fn display(line: &str, shade: Shade, banner: bool, out: &mut Renderer) {
    if !banner {
        out.hear_notified(line);
        if !out.verbose_at(2) {
            return;
        }
    }
    if !banner && out.shows_every_result() {
        return;
    }
    match shade {
        Shade::Plain => out.display(line),
        Shade::Debug => out.debug(line),
        Shade::Verbose(level) => out.verbose(level, line),
    }
}

/// Puts one result line in the recap and on the terminal. Anything but an `Event::Result` is
/// ignored, so both event loops can hand it whatever they hold.
pub(super) fn report_result(event: Event, stats: &mut Stats, out: &mut Renderer) {
    // Masked with the secrets known when the result was made: the driver may have run ahead.
    let known = match &event {
        Event::Result { secrets, .. } => *secrets,
        _ => usize::MAX,
    };
    crate::secrets::as_of(known, || shown(event, stats, out));
}

#[expect(
    clippy::too_many_lines,
    reason = "one result's whole path to the recap, the callbacks and the terminal, in order"
)]
fn shown(event: Event, stats: &mut Stats, out: &mut Renderer) {
    if let Event::Retrying {
        host,
        name,
        left,
        result,
        censored,
        ..
    } = &event
    {
        let shown = crate::secrets::mask_result(result);
        out.retrying(host, name, *left, &shown, *censored);
        out.hear_retry(host, result, *censored);
        return;
    }
    if let Event::AsyncStatus {
        host,
        method,
        result,
        censored,
        ..
    } = &event
    {
        out.hear_async(host, method, result, *censored);
        return;
    }
    if let Event::Warning {
        message, censored, ..
    } = &event
    {
        // The `oneline` callback shows none of the notes a result carries.
        if !out.is_oneline() {
            out.warning(message, *censored);
        }
        return;
    }
    if let Event::Display {
        line,
        shade,
        banner,
        ..
    } = &event
    {
        display(line, *shade, *banner, out);
        return;
    }
    if let Event::UnreachableIgnored {
        host,
        msg,
        censored,
        delegate,
        origin,
        items,
        ..
    } = &event
    {
        stats.record(host, Outcome::Ignored, false);
        let causes = super::reason::caused(msg);
        let (plain, msg) = super::reason::returned(msg);
        if !plain {
            out.error(&crate::render::ErrorBlock::unreachable(
                msg,
                origin.as_ref(),
                *censored,
                &causes,
            ));
        }
        super::types::show_lost(host, msg, items, *censored, delegate.as_deref(), out);
        out.ignoring();
        return;
    }
    watch(&event, stats);
    let Event::Result {
        host,
        outcome,
        result,
        label,
        dump,
        show,
        counts,
        censored,
        delegate,
        error,
        task_origin,
        ..
    } = event
    else {
        return;
    };
    // The recap counts the host the task was written for, never the delegate: measured on
    // ansible-core 2.19.12, a play over h1 and h2 delegating every task to h3 recaps those two
    // and h3 is not in the recap at all.
    if counts {
        stats.tally(&host, outcome, result.changed());
    }
    let shown = crate::secrets::mask_result(&result);
    let origin = task_origin.as_ref();
    let taken = out.include_line(&host, outcome, &shown, censored, error.as_deref(), origin);
    if shown.0.contains_key(crate::render::OWN_KEY) {
        return;
    }
    out.result_heard(
        &host,
        outcome,
        &shown,
        censored,
        error.as_deref(),
        label.is_some(),
    );
    // `minimal` and `oneline` print every result the task hands over, a loop's aggregate too.
    let line = !taken && (show || (label.is_none() && out.shows_every_result()));
    // A failure with no line of its own can still have its block.
    if let Some(error) = error.as_deref().filter(|_| !taken) {
        out.error(error);
    }
    if line {
        // A loop item has its own `failed:` line and the reference gives it no path.
        if label.is_none()
            && matches!(
                outcome,
                Outcome::Failed | Outcome::Rescued | Outcome::Ignored
            )
        {
            out.failure_path(origin);
        }
        out.result(
            &host,
            outcome,
            &shown,
            label.as_deref(),
            dump,
            censored,
            delegate.as_deref(),
        );
    } else if outcome == Outcome::Ignored {
        // A loop's aggregate prints no line of its own, but says the failure it swallowed.
        out.ignoring();
    }
    out.hear_outcome(&host, outcome, &result, label.as_deref(), censored);
}

/// Shows a result line to the replay this run answers for, under `volant shadow replay`.
fn watch(event: &Event, stats: &Stats) {
    if let (
        Some(replay),
        Event::Result {
            host,
            index,
            outcome,
            result,
            counts,
            task_origin,
            ..
        },
    ) = (&stats.replay, event)
    {
        replay.observe(
            host,
            task_origin.as_ref(),
            *index,
            !counts,
            *outcome,
            result,
        );
    }
}
