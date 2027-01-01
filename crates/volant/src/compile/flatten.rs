// SPDX-License-Identifier: GPL-3.0-or-later
//! Checking a play's keywords and compiling it.

use std::path::Path;
use std::sync::Arc;

use crate::value::{Map, Value};
use anyhow::bail;

use crate::playbook::{Play, PlayTask};
use crate::roles::{RoleEntry, RoleKind, RoleSearch, RoleVars};
use crate::template::Templar;

use super::builder::{Builder, Seen, statically_imported};
use super::include::role_flag;
use super::inherit::{Around, extend, lay_under};
use super::model::{Compiled, Section, Step, StepKind};
use super::tags::TagSelection;
/// The check the reference inserts in front of a role that ships `meta/argument_specs.yml`.
///
/// Measured: the banner reads `TASK [<role> : Validating arguments against arg spec '<entry>']`,
/// the task runs on the controller, and a failure carries `argument_errors`,
/// `argument_spec_data` and a `validate_args_context` naming the role and its absolute path.
/// A spec carrying a `short_description` puts it after the entry name behind a dash, measured
/// through `--list-tasks`: `Validating arguments against arg spec 'main' - The spec role`.
pub(super) fn validation(
    entry: &RoleEntry,
    path: &Path,
    spec: Map<String, Value>,
    description: Option<String>,
) -> PlayTask {
    let name = match description {
        Some(text) => format!(
            "Validating arguments against arg spec '{}' - {text}",
            entry.from.tasks
        ),
        None => format!(
            "Validating arguments against arg spec '{}'",
            entry.from.tasks
        ),
    };
    let mut args = Map::new();
    args.insert("argument_spec".to_string(), Value::from(spec));
    args.insert(
        "provided_arguments".to_string(),
        Value::from(entry.params.as_map().clone()),
    );
    args.insert(
        "validate_args_context".to_string(),
        crate::value::json!({
            "argument_spec_name": entry.from.tasks,
            // `Role._role_name`: the role's own name, without its collection.
            "name": crate::roles::identity(path, &entry.name).0,
            "path": path.display().to_string(),
            "type": "role",
        }),
    );
    PlayTask {
        name,
        named: true,
        module: "validate_argument_spec".to_string(),
        args,
        // Measured on ansible-core 2.19.12: the check lists as
        // `TAGS: [always, <the role entry's tags>]`, so it carries `always` and runs whatever
        // `--tags` asks for - a role's arguments are validated before its tasks or not at all.
        tags: vec!["always".to_string()],
        ..PlayTask::empty()
    }
}

/// The argument check of a play, with the tags and the `when` of its `Gathering Facts`. Without a
/// spec it checks nothing, under the name `--start-at-task` shows in the reference.
fn play_validation(gather: &PlayTask, spec: Option<&crate::playbook::PlaySpec>) -> PlayTask {
    let name = spec.map_or("None", |spec| &spec.name);
    PlayTask {
        name: format!("Validating arguments against arg spec {name}"),
        module: "ansible.builtin.validate_argument_spec".to_string(),
        args: spec
            .map(|spec| {
                Map::from_iter([
                    ("argument_spec".into(), Value::from(spec.options.clone())),
                    (
                        "validate_args_context".into(),
                        crate::value::json!({
                            "argument_spec_name": name,
                            "name": name,
                            "path": spec.path,
                            "type": "play",
                        }),
                    ),
                ])
            })
            .unwrap_or_default(),
        ..gather.clone()
    }
}

/// Refuses an argument the statement does not take.
///
/// Measured on ansible-core 2.22.1: `import_role: { name: x, typo: v }` is refused with
/// `Invalid options for import_role: typo`, exit 4, and `import_tasks` with `apply:` the same
/// way.
pub(super) fn unknown_options(
    statement: &str,
    args: &Map<String, Value>,
    known: &[&str],
) -> anyhow::Result<()> {
    let mut invalid: Vec<&str> = args
        .keys()
        .map(String::as_str)
        .filter(|key| !known.contains(key))
        .collect();
    invalid.sort_unstable();
    if !invalid.is_empty() {
        bail!("Invalid options for {statement}: {}", invalid.join(","));
    }
    Ok(())
}

/// Refuses an `import_role` or `include_role` that names no role, which the reference does
/// before it looks at the other options.
pub(super) fn role_named(statement: &str, args: &Map<String, Value>) -> anyhow::Result<()> {
    let name = args.get("name").or_else(|| args.get("role"));
    if name.is_none_or(Value::is_null) {
        bail!("'name' is a required field for {statement}.");
    }
    Ok(())
}

/// A refusal of a statement's arguments, placed at its task. In a file a dynamic include brings
/// in it ends the run at exit 4, as the reference's loader does.
pub(super) fn at_task(task: &PlayTask, err: anyhow::Error) -> anyhow::Error {
    let Some(origin) = &task.origin else {
        return err;
    };
    let located = crate::playbook::Located {
        help: None,
        message: err.to_string(),
        origin: origin.clone(),
    };
    anyhow::Error::new(crate::playbook::TaskFileRefused(located.text(), true))
}

/// The role one `import_role` task names, read out of its arguments.
pub(super) fn import_role_entry(task: &PlayTask) -> anyhow::Result<RoleEntry> {
    // Measured: the reference takes these nine and refuses anything else, `apply` among them. It
    // looks for a `rescuable` by its value, so a false one passes.
    let mut args = task.args.clone();
    if args.get("rescuable").and_then(Value::as_bool) == Some(false) {
        args.swap_remove("rescuable");
    }
    let options = role_named(&task.module, &args).and_then(|()| {
        unknown_options(
            &task.module,
            &args,
            &[
                "name",
                "role",
                "tasks_from",
                "vars_from",
                "defaults_from",
                "handlers_from",
                "public",
                "allow_duplicates",
                "rolespec_validate",
            ],
        )
    });
    options.map_err(|err| at_task(task, err))?;
    let text = |key: &str| task.args.get(key).and_then(Value::as_str);
    let name = text("name")
        .or_else(|| text("role"))
        .ok_or_else(|| anyhow::anyhow!("'name' is a required field for import_role."))?;
    let from = |key: &str, fallback: &str| text(key).unwrap_or(fallback).to_string();
    Ok(RoleEntry {
        // An `import_role` takes no free keys: everything it says is an argument of the
        // statement, and what it hands the role travels in the task's own `vars:`, which the
        // merge already carries down to every task of the role.
        params: crate::tags::Tagged::default(),
        keywords: PlayTask::empty(),
        // An import lends its variables unless it says otherwise.
        public: role_flag(
            &task.args,
            "public",
            !crate::roles::private_role_vars().unwrap_or(false),
        )?,
        validate: role_flag(&task.args, "rolespec_validate", true)?,
        unique: !role_flag(&task.args, "allow_duplicates", true)?,
        ..RoleEntry::named(
            name,
            crate::roles::RoleFrom {
                tasks: from("tasks_from", "main"),
                vars: from("vars_from", "main"),
                defaults: from("defaults_from", "main"),
                handlers: from("handlers_from", "main"),
            },
        )
    })
}

/// The play's `gather_subset`, `gather_timeout` and `fact_path` as the arguments of its `setup`.
///
/// A `gather_subset` written as one plain string is a one-item list, never split on commas:
/// measured on ansible-core 2.19.12, `"!all,!min,local"` names nothing the module knows and
/// leaves `min`. A template stays as written, and the play start refuses one that renders to a
/// string with a comma in it, which the module would split where the reference does not.
fn gather_args(play: &Play) -> Map<String, Value> {
    let mut args = Map::new();
    if let Some(subset) = &play.gather_subset {
        let subset = match subset {
            Value::String(text) if !Templar::is_template(text) => Value::from(vec![subset.clone()]),
            other => other.clone(),
        };
        args.insert("gather_subset".into(), subset);
    }
    for (name, value) in [
        ("gather_timeout", &play.gather_timeout),
        ("fact_path", &play.fact_path),
    ] {
        if let Some(value) = value {
            args.insert(name.into(), value.clone());
        }
    }
    args
}

/// A play's sections, flattened into one numbered list.
///
/// The order is the reference's own, measured: `pre_tasks`, then the roles with each one's
/// dependencies in front of it, then `tasks`, then `post_tasks`.
///
/// The play's own `become` and `become_user` are deliberately left out of the merge: their
/// precedence against a host variable was measured in an earlier release and lives in the
/// executor, which reads them from the play. A block is a task keyword, so its `become` does
/// come down here.
#[cfg(test)]
pub(crate) fn compile(
    play: &Play,
    search: &RoleSearch,
    selection: &TagSelection,
) -> anyhow::Result<Compiled> {
    compile_with(play, search, selection, &crate::tags::Tagged::default())
}

/// A play's sections flattened into one numbered list, as `compile` does, with the run's extra
/// variables for the paths an import renders.
#[expect(clippy::too_many_lines)]
pub(crate) fn compile_with(
    play: &Play,
    search: &RoleSearch,
    selection: &TagSelection,
    extra: &crate::tags::Tagged,
) -> anyhow::Result<Compiled> {
    let mut static_vars = play.vars.clone();
    static_vars.overlay(extra);
    static_vars.insert(
        "playbook_dir".into(),
        Value::String(play.dir.display().to_string().into()),
        None,
    );
    let mut builder = Builder {
        static_vars,
        steps: Vec::new(),
        unselected: Vec::new(),
        blocks: Vec::new(),
        roles: Vec::new(),
        handlers: Vec::new(),
        own_handlers: Vec::new(),
        search,
        file_dir: play.dir.clone(),
        role_dir: None,
        parent_roles: Vec::new(),
        depth: 0,
        include_depth: 0,
        selection,
        exporting: true,
        imported: Vec::new(),
        role_chain: Vec::new(),
        outer_role: None,
        exports: Vec::new(),
        played: Vec::new(),
        announced: Vec::new(),
    };
    // The play's own tags are the outermost layer of the merge, so every task under it - in a
    // role, in an imported file, at any block depth - carries them for the selection and for
    // the listing. Measured: `--skip-tags <play tag>` leaves a play with nothing to do.
    // `no_log`, `environment`, `check_mode`, `diff` and `run_once` join the play's tags here: all
    // are task keywords a play may also carry, so putting them in the outermost layer of the
    // merge is what
    // makes a play-wide `environment` reach a task inside a role inside a block, with no second
    // path to keep in step with this one.
    let run = crate::config::run();
    let empty = PlayTask {
        tags: play.tags.clone(),
        when: play.import_when.clone(),
        no_log: play.no_log,
        environment: play.environment.clone(),
        module_defaults: play.module_defaults.clone(),
        collections: play.collections.clone(),
        check_mode: play.check_mode.clone(),
        diff: play.diff.clone(),
        run_once: play.run_once,
        timeout: play
            .timeout
            .or(run.timeout_default(play.deferred.timeout.is_some())),
        throttle: play.throttle.clone(),
        debugger: play.debugger.clone(),
        any_errors_fatal: play
            .any_errors_fatal
            .or(run.fatal_default(play.deferred.any_errors_fatal.is_some())),
        ignore_errors: play.ignore_errors.clone(),
        ignore_unreachable: play.ignore_unreachable,
        connect: play.connect.clone(),
        // The templates a play wrote for the same keywords. Its `become` stays out, like the
        // literal one, and `gather_facts` and `force_handlers` are read when the play starts.
        deferred: crate::playbook::Deferred {
            r#become: None,
            gather_facts: None,
            force_handlers: None,
            ..play.deferred.clone()
        },
        ..PlayTask::empty()
    };
    // `gather_facts` is the play's own first task and nothing else: the reference's `setup`
    // module, run through the ordinary Python path, whose `ansible_facts` the driver writes as a
    // managed host's own words. Laid out here, as `steps[0]`, rather than run beside the play:
    // the pre-flight then reads it, the run builds it a payload with every other module the play
    // names, and its result comes back through the one road a result becomes a variable by.
    //
    // `always` is what the reference tags it when the play has no tags of its own, so `--tags
    // deploy` still gathers and `--skip-tags always` still does not. The play's own keywords come
    // down through `empty` like any other task's, except `run_once`: facts are the host's own, and
    // gathering them once for the batch would write one host's hostname onto every host of it.
    //
    // Named `ansible.legacy.setup`, as the reference's `gather_facts` plugin runs it: a
    // `library/setup.py` beside the playbook answers the gathering there, measured on
    // ansible-core 2.19.12, where `ansible.builtin.setup` would never find it.
    // A play that names fact modules besides `setup` gathers through the reference's own plugin.
    let module = if crate::action_plugins::facts_modules::extra().is_empty() {
        "ansible.legacy.setup"
    } else {
        "ansible.legacy.gather_facts"
    };
    let gather = PlayTask {
        name: "Gathering Facts".to_string(),
        named: true,
        implicit: true,
        module: module.to_string(),
        // Measured on ansible-core 2.19.12: `always` only when the play has no tags. A tagged
        // play gathers when its own tags are selected, and `--tags always` or `--tags other`
        // leaves it alone.
        tags: if empty.tags.is_empty() {
            vec!["always".to_string()]
        } else {
            empty.tags.clone()
        },
        run_once: None,
        when: play.gather_when.clone(),
        deferred: crate::playbook::Deferred {
            run_once: None,
            ..empty.deferred.clone()
        },
        args: gather_args(play),
        origin: play.origin.clone(),
        ..empty.clone()
    };
    let spec = builder.play_spec(play)?;
    let check = play_validation(&gather, spec.as_ref());
    let selected = selection.selects(&gather.tags);
    let gathers = play.gather_facts && selected;
    let validates = spec.is_some() && selected;
    let mut setup = Vec::new();
    if selected {
        for (task, runs) in [(gather, gathers), (check, validates)] {
            let step = Step {
                kind: StepKind::Task,
                task,
                block: None,
                section: Section::Body,
                role: None,
                origin: builder.origin(),
                include_params: None,
                hosts: None,
            };
            if runs {
                builder.steps.push(step.clone());
            }
            setup.push(step);
        }
    }
    // A flush point closes each of the three sections. Measured on ansible-core 2.19.12: the
    // implicit ones are after `pre_tasks`, after the roles and `tasks` **together**, and after
    // `post_tasks`, and what they run counts `ok`/`changed` in the recap like any other task.
    //
    // Laid out here, as the walk reaches each boundary, rather than inserted afterwards: a step
    // put into the finished list would grow the span of a block that happens to end exactly
    // there, and a host draining that block's `always` after a failure would then walk into a
    // flush it has no business in. Whether the play has a handler at all is not known yet - a
    // role read below contributes its own - so all three are always there. A play with nothing
    // to flush pays three steps that report and show nothing.
    let around = Around::new(&empty, &empty, None);
    let mut mark = builder.steps.len();
    builder.items(&play.pre_tasks, &around, None, Section::Body, None)?;
    builder.flush_point(mark);
    mark = builder.steps.len();
    let pre_tasks_read = builder.announced.len();
    let mut brought = vec![builder.handlers.len()];
    let mut seen: Seen = Vec::new();
    for entry in &play.roles {
        builder.role(
            entry,
            &around,
            &mut seen,
            None,
            Section::Body,
            RoleKind::Entry,
        )?;
    }
    let roles_read = builder.announced.len();
    brought.push(builder.handlers.len());
    builder.items(&play.tasks, &around, None, Section::Body, None)?;
    builder.flush_point(mark);
    mark = builder.steps.len();
    brought.push(builder.handlers.len());
    builder.items(&play.post_tasks, &around, None, Section::Body, None)?;
    builder.flush_point(mark);
    // The play's own handlers run behind those of the `roles:` list, measured. Every
    // keyword the play carries in `empty` reaches a handler as it reaches a task, the way it
    // reaches a handler out of a role: `no_log`, `environment`, `timeout`, the play's check and diff modes (`--check` and
    // `--diff` among them: a handler that ran for real under `--check` would change the host)
    // and the rest.
    let tasks_read = builder.announced.len();
    builder.push_handlers(&play.handlers, &empty, &play.dir, None)?;
    // `-vv` names the files the static imports read in the reference's load order, measured on
    // ansible-core 2.19.12: the `roles:` list, each role's tasks then its handlers, then the
    // play's handlers, then `pre_tasks`, `tasks` and `post_tasks`.
    let files = &builder.announced;
    for file in files[pre_tasks_read..roles_read]
        .iter()
        .chain(&files[tasks_read..])
        .chain(&files[..pre_tasks_read])
        .chain(&files[roles_read..tasks_read])
    {
        crate::transport::trace::line_from(2, &statically_imported(file));
    }

    // Every role lends its `defaults` and its `vars` to the whole play, so the two layers are
    // folded once here rather than accumulated as the list is walked, and each role's own values
    // are laid back over them for its own steps. Measured both ways: a role sees a variable only
    // a later role sets, and a role whose own `vars` name it keeps its own value.
    // Only a public role lends: an `import_role` that says `public: false` keeps its variables
    // to its own tasks, measured.
    let mut exported = RoleVars::default();
    for role in builder.roles.iter().filter(|role| role.public) {
        extend(&mut exported.defaults, &role.defaults);
    }
    for role in builder.roles.iter().filter(|role| role.public) {
        extend(&mut exported.vars, &role.vars);
    }
    let mut roles = builder.roles;
    for role in &mut roles {
        lay_under(role, &exported, None);
    }
    let mut steps = builder.steps;
    // Then those of the imports, in the reference's load order: see [`Compiled::handlers`].
    let mut handlers = builder.own_handlers;
    let imported = &builder.handlers;
    for part in [
        &imported[brought[0]..brought[1]],
        &imported[..brought[0]],
        &imported[brought[2]..],
        &imported[brought[1]..brought[2]],
    ] {
        handlers.extend_from_slice(part);
    }
    crate::collection::resolve_all(&mut steps, &mut handlers, search);
    let mut unselected = builder.unselected;
    crate::collection::resolve_all(&mut unselected, &mut [], search);
    Ok(Compiled {
        steps: steps.into_iter().map(Arc::new).collect(),
        unselected: unselected.into_iter().map(|step| step.task).collect(),
        blocks: builder.blocks,
        roles,
        exported,
        handlers,
        inherited: empty,
        search: search.clone(),
        selection: selection.clone(),
        gathers,
        validates,
        setup,
        crosses: Vec::new(),
        resolved: Arc::default(),
        start_at: None,
        announced: Vec::new(),
    })
}
