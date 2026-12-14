// SPDX-License-Identifier: GPL-3.0-or-later
//! Privilege escalation for one task on one host.

use crate::value::Value;
use std::sync::Arc;

use crate::playbook::PlayTask;
use crate::template::{Templar, TemplateError};
use crate::transport::{
    BecomeMethod, ConnectionDefaults, Escalation, Transport, first_set, secret_text,
};
use crate::vars::{HostVars, host_setting, omit_token};

use super::late::keyword_bool;
use super::plan::PlayPlan;
use crate::executor::as_bool_value;

/// Drops every value the `omit` variable rendered to, at any depth. Measured against
/// ansible-core 2.19.12, where `omit` is a sentinel the templating engine removes from any
/// container it survives in, sequences included: a mapping loses the key and a list loses the
/// element. Only the value goes, never the container around it, so `{k: omit}` comes back as an
/// empty mapping and `[omit]` as an empty list.
pub(super) fn remove_omit(value: &mut Value) {
    match value {
        Value::Object(map) => {
            Arc::make_mut(map).retain(|_, v| v.as_str() != Some(omit_token()));
            Arc::make_mut(map).values_mut().for_each(remove_omit);
        }
        Value::Array(items) => {
            Arc::make_mut(items).retain(|v| v.as_str() != Some(omit_token()));
            Arc::make_mut(items).iter_mut().for_each(remove_omit);
        }
        _ => {}
    }
}

/// [`become_for`] for a task, read from its items when it loops and the host's variables alone do
/// not render it. Measured on ansible-core 2.19.12: `become: "{{ item }}"` is rendered for each
/// item. The task escalates as its first item does; an item that escalates otherwise carries its
/// own, and runs over a link of its own.
pub(super) fn escalation_for(
    task: &PlayTask,
    play: &PlayPlan,
    (vars, items): (&HostVars, &mut [super::Item]),
    defaults: &ConnectionDefaults,
    templar: &Templar,
) -> Result<Option<Escalation>, TemplateError> {
    let whole = become_for(task, play, vars, defaults, templar);
    if whole.is_ok() || task.loop_items.is_none() {
        return whole;
    }
    let mut chosen: Option<Option<Escalation>> = None;
    for item in items.iter_mut().filter(|item| item.skipped.is_none()) {
        let this = become_for(task, play, &item.vars, defaults, templar)?;
        match &chosen {
            None => chosen = Some(this),
            Some(first) if *first != this => item.escalation = Some(this),
            Some(_) => {}
        }
    }
    Ok(chosen.flatten())
}

/// No escalation in place of one to the user `transport` already logs in as. Measured on
/// ansible-core 2.19.12: such a task runs without `sudo`, so `SUDO_USER` is unset and a host where
/// that user needs a `sudo` password asks for none. `become_allow_same_user` escalates anyway.
/// A connection whose user nobody configured, or that did not resolve, escalates.
pub(super) fn unless_logged_in(
    escalation: Option<Escalation>,
    transport: Option<&Transport>,
    defaults: &ConnectionDefaults,
) -> Option<Escalation> {
    let escalation = escalation?;
    let login = transport.and_then(Transport::login_user);
    let same = !escalation.user.is_empty() && login.as_deref() == Some(escalation.user.as_str());
    (defaults.become_allow_same_user || !same).then_some(escalation)
}

/// The plugin that runs `task` on this host. Pipelining turned off in the host's variables asks for
/// what the reference does without it: a module's wrapper in a temporary directory on the host.
/// Left unset, the agent runs the module, though the reference's own default is off too.
pub(super) fn plugin_kind(
    task: &PlayTask,
    vars: &HostVars,
    templar: &Templar,
    escalation: Option<&Escalation>,
) -> Result<Option<crate::action_plugins::Kind>, TemplateError> {
    let value = match host_setting(vars, "ansible_pipelining") {
        Some(Value::String(text)) if Templar::is_template(text) => {
            Some(templar.render(text, vars)?)
        }
        value => value.cloned(),
    };
    let no_pipelining = value
        .as_ref()
        .and_then(|value| as_bool_value(value).or_else(|| super::keyword::strict_boolean(value)))
        == Some(false);
    let unprivileged = escalation.is_some_and(|escalation| escalation.user != "root");
    Ok(crate::action_plugins::kind_of(
        task,
        no_pipelining,
        unprivileged,
    ))
}

/// Resolves privilege escalation for one task: whether to escalate, to whom, through which
/// program, and with what password. `None` means the task runs as the connecting user.
/// `become_method`, `become_exe` and `become_flags` take the order the reference gives every
/// setting it maps to a variable: the host's variable, then the task's keyword over its block's
/// over its play's, then the defaults.
///
/// The order is measured, not assumed. Against `ansible-core 2.19.12`: a host's
/// `ansible_become` variable beats both keywords in both directions (a play `become: false`
/// with `ansible_become=true` ran as root, and a task `become: true` with
/// `ansible_become=false` ran as the invoking user), and between the keywords the task beats
/// the play. `ansible_become_user` follows the same order. The connection defaults, which carry
/// `ansible.cfg`, its environment variables and the command line, speak last.
#[expect(clippy::too_many_lines)]
pub(super) fn become_for(
    task: &PlayTask,
    play: &PlayPlan,
    vars: &HostVars,
    defaults: &ConnectionDefaults,
    templar: &Templar,
) -> Result<Option<Escalation>, TemplateError> {
    // The keyword is rendered for every task that carries it, a host variable that decides first
    // or not: the reference validates the task's keywords all together. The layer closest to the
    // task is the only one read, so the play's template is left alone when the task has its own.
    let written = keyword_bool(
        "become",
        task.r#become,
        task.deferred.r#become.as_deref(),
        vars,
        templar,
    )?;
    let from_play = if written.is_none() {
        keyword_bool(
            "become",
            play.r#become.0,
            play.r#become.1.as_deref(),
            vars,
            templar,
        )?
    } else {
        None
    };
    // A host's setting may be a template, as an `include_vars` file's values are until they are
    // used: the reference renders it before it reads it.
    let rendered = |name: &str| match host_setting(vars, name) {
        Some(Value::String(text)) if Templar::is_template(text) => {
            templar.render(text, vars).map(Some)
        }
        value => Ok(value.cloned()),
    };
    let on = rendered("ansible_become")?
        .as_ref()
        .and_then(|value| as_bool_value(value).or_else(|| super::keyword::strict_boolean(value)))
        .or(written)
        .or(from_play)
        .unwrap_or(defaults.r#become);
    if !on {
        return Ok(None);
    }
    // The method is refused for the task that would actually use it, so a task escalating
    // nowhere is unaffected by a method it never runs. A variable beats the keyword, which beats
    // the defaults that carry `ansible.cfg` and the command line: this catches the value
    // reaching an escalating task through `group_vars`, `host_vars`, `--extra-vars` or a
    // `set_fact`, which the startup pass cannot see.
    let method = rendered("ansible_become_method")?;
    let (method, source) = match method.as_ref().and_then(Value::as_str) {
        Some(method) => (method, "ansible_become_method"),
        None => (
            task.connect
                .become_method
                .as_deref()
                .unwrap_or(&defaults.become_method),
            "become_method",
        ),
    };
    let method = BecomeMethod::named(method)
        .ok_or_else(|| TemplateError(format!("{source} '{method}' is not supported yet")))?;
    // `become_exe` and `become_flags` in the same order, each a template or not, then split into
    // the words the escalation program is given.
    // The variables a setting is read from, in the order they win. The reference lists
    // `ansible_become_*` and then the method's own `ansible_sudo_*` or `ansible_su_*`, and the
    // last one a host sets applies. Measured on ansible-core 2.19.12 for the user, the program,
    // the flags and the password: `ansible_sudo_user` beats `ansible_become_user`, and
    // `ansible_sudo_pass` beats `ansible_become_pass`, which beats `ansible_become_password`.
    let own = match method {
        BecomeMethod::Sudo => "sudo",
        BecomeMethod::Su => "su",
        BecomeMethod::Runas => "runas",
    };
    let named = |suffix: &str| {
        [
            format!("ansible_{own}_{suffix}"),
            format!("ansible_become_{suffix}"),
        ]
    };
    let first = |names: &[String]| {
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        first_set(vars, &names)
    };
    let program = |suffix: &str, keyword: &Option<String>, default: &Option<String>| {
        let var = format!("ansible_become_{suffix}");
        let raw = match first(&named(suffix)).and_then(Value::as_str) {
            Some(text) => text.to_string(),
            None => match keyword.as_ref().or(default.as_ref()) {
                Some(text) => text.clone(),
                None => return Ok(None),
            },
        };
        let key = var.trim_start_matches("ansible_");
        let text = if Templar::is_template(&raw) {
            match templar
                .render(&raw, vars)
                .map_err(|err| TemplateError(format!("rendering '{key}' {raw}: {}", err.0)))?
            {
                Value::String(text) => text,
                _ => return Err(TemplateError(format!("'{key}' must render to text: {raw}"))),
            }
        } else {
            Arc::new(raw)
        };
        shlex::split(&text).map(Some).ok_or_else(|| {
            TemplateError(format!(
                "'{key}' has unbalanced quotes and cannot be split into words: {text}"
            ))
        })
    };
    let exe = program("exe", &task.connect.become_exe, &defaults.become_exe)?.unwrap_or_default();
    let flags = program("flags", &task.connect.become_flags, &defaults.become_flags)?;
    let user = match first(&named("user")).and_then(Value::as_str) {
        Some(user) => user.to_string(),
        None => task
            .become_user
            .clone()
            .or_else(|| play.become_user.clone())
            .unwrap_or_else(|| defaults.become_user.clone()),
    };
    // `become_user: "{{ app_user }}"` is ordinary Ansible, and the rendered name keys the link,
    // so it is resolved before the connection is opened. A name built from the loop item renders
    // per item, see `escalation_for`. The hint below names the loop variable on a task that does
    // not loop.
    let user = if Templar::is_template(&user) {
        templar
            .render(&user, vars)
            .map_err(|err| {
                let hint = if task.loop_items.is_none() && user.contains(&task.loop_var) {
                    format!(
                        ". '{}' is only defined while a task loops, and this task has no 'loop'",
                        task.loop_var
                    )
                } else {
                    String::new()
                };
                TemplateError(format!("rendering 'become_user' {user}: {}{hint}", err.0))
            })?
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| {
                TemplateError(format!("'become_user' must render to a user name: {user}"))
            })?
    } else {
        user
    };
    // Spelled as three reads, each beside its own name, so the scan that checks a managed host
    // cannot set a name the engine reads sees all three.
    fn set(value: Option<&Value>) -> Option<&Value> {
        value.filter(|value| !value.is_null())
    }
    let password = set(host_setting(vars, &format!("ansible_{own}_pass")))
        .or_else(|| set(host_setting(vars, "ansible_become_pass")))
        .or_else(|| set(host_setting(vars, "ansible_become_password")))
        .and_then(secret_text)
        .or_else(|| defaults.become_password.clone());
    // Only `su` reads `prompt_l10n`; it replaces the built-in prompts. A string is a list of one
    // prompt per comma, as the option's `list` type reads it.
    let prompt_l10n = match (method, host_setting(vars, "ansible_su_prompt_l10n")) {
        (BecomeMethod::Su, Some(Value::String(text))) => {
            text.split(',').map(str::to_string).collect()
        }
        (BecomeMethod::Su, Some(Value::Array(list))) => list
            .iter()
            .map(|p| p.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| {
                TemplateError("'ansible_su_prompt_l10n' must be a list of strings".into())
            })?,
        (BecomeMethod::Su, Some(_)) => {
            return Err(TemplateError(
                "'ansible_su_prompt_l10n' must be a list of strings".into(),
            ));
        }
        _ => Vec::new(),
    };
    // Only `sudo` reads `sudo_chdir`, the directory it is invoked from.
    let chdir = match (method, host_setting(vars, "ansible_sudo_chdir")) {
        (BecomeMethod::Sudo, Some(Value::String(dir))) if !dir.is_empty() => Some(dir.clone()),
        _ => None,
    };
    // The local connection's `become_strip_preamble`, which only `sudo` reaches here.
    let keep_preamble = method == BecomeMethod::Sudo
        && host_setting(vars, "ansible_local_become_strip_preamble")
            .and_then(super::keyword::strict_boolean)
            == Some(false);
    let success_timeout = host_setting(vars, "ansible_local_become_success_timeout")
        .and_then(|value| match value {
            Value::Number(_) => value.as_u64(),
            Value::String(text) => text.trim().parse().ok(),
            _ => None,
        })
        .map(std::time::Duration::from_secs);
    Ok(Some(Escalation {
        method,
        user,
        password,
        exe,
        flags,
        prompt_l10n,
        chdir: chdir.map(|s| s.to_string()),
        keep_preamble,
        success_timeout,
    }))
}

/// The task's own name for the `FAILED - RETRYING` line: templated against `vars`, and never
/// role-prefixed the way `task_name`'s banner is - measured, the retry line of a task inside a
/// role carries the task's own name rather than the `role : name` the banner shows.
pub(in crate::executor) fn retry_name(
    task: &PlayTask,
    vars: &HostVars,
    templar: &Templar,
) -> String {
    if Templar::is_template(&task.name) {
        templar
            .render(&task.name, vars)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| task.name.clone())
    } else {
        task.name.clone()
    }
}
