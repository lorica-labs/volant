// SPDX-License-Identifier: GPL-3.0-or-later
//! A play's `hosts` written as a template, rendered when the play starts.
//!
//! The reference renders it with the play and no host: the groups, the extra variables, the play's
//! `vars:` and `vars_files`, the defaults and exported variables of its roles, and the magic
//! variables that need no host. It does not see an inventory variable, a `group_vars` file, a
//! fact or `inventory_hostname`. `hostvars` is there once a play has run, and not before.
//! `ansible_play_hosts_all` and its two siblings list every host of the inventory, narrowed by
//! `--limit`, because the pattern is not known yet.
//!
//! The render is one expression pass, with the further passes the templar gives a variable that
//! holds a template. A value that came from a host is data: reading one makes the result data, so
//! text a host sent back is a pattern of its own words and is never evaluated.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::value::Value;

use super::play_checks::read_vars_files;
use super::python_type;
use crate::compile::Compiled;
use crate::playbook::Play;
use crate::stats::Refusal;
use crate::template::{Templar, Vars};
use crate::vars::{Scope, VarStore, VarsFiles};

/// What the render reads besides the play.
pub(crate) struct Context<'a> {
    pub templar: &'a Templar,
    pub vars: &'a Mutex<VarStore>,
    pub compiled: &'a Compiled,
    /// Every host of the inventory, narrowed by `--limit`.
    pub all_hosts: &'a [String],
    /// Whether a play has run already: `hostvars` exists from then on.
    pub with_hostvars: bool,
}

/// Whether the play has a `hosts` that needs rendering.
pub(crate) fn is_templated(play: &Play) -> bool {
    play.host_patterns.iter().any(|p| Templar::is_template(p))
}

/// Whether the play has a `hosts` or a `name` that needs rendering.
pub(crate) fn needs_render(play: &Play) -> bool {
    is_templated(play) || Templar::is_template(&play.name)
}

/// The play with its `hosts` and `name` rendered, or the play itself when it holds no template.
///
/// A play with no `name` takes the rendered pattern for its name, as the reference does.
///
/// # Errors
/// Exit 4, before the play's banner, for a template that does not render and for a result that is
/// not a string or a list of strings.
pub(crate) fn render_hosts<'a>(
    play: &'a Play,
    context: &Context<'_>,
) -> anyhow::Result<Cow<'a, Play>> {
    if !needs_render(play) {
        return Ok(Cow::Borrowed(play));
    }
    // The reference renders the name of a play first, and a play with no name has its pattern
    // for one: an undefined variable is reported under that keyword.
    let unnamed = !play.host_list && play.name == play.hosts;
    let refuse = |why: &str| Refusal::at(4, format!("Error processing keyword 'hosts': {why}"));
    let undefined = |why: &str| {
        let keyword = if unnamed { "name" } else { "hosts" };
        Refusal::at(4, format!("Error processing keyword '{keyword}': {why}"))
    };
    let mut scope = Scope {
        play_vars: play.vars.clone(),
        role_defaults: context.compiled.exported.defaults.clone(),
        role_vars: context.compiled.exported.vars.clone(),
        play_hosts: context.all_hosts.into(),
        batch_hosts: context.all_hosts.into(),
        all_play_hosts: context.all_hosts.into(),
        ..Scope::default()
    };
    let mut view = {
        let mut store = context.vars.lock().expect("vars lock");
        store.play_view(&scope, context.with_hostvars)
    };
    if !play.vars_files.is_empty() {
        // Quiet: the entry that has no value is warned about when the play's hosts read their
        // own files, once, as the reference's display says it once.
        let dir = context
            .vars
            .lock()
            .expect("vars lock")
            .playbook_dir()
            .to_path_buf();
        scope.vars_files = Arc::new(VarsFiles::new(&read_vars_files(
            &play.vars_files,
            context.templar,
            view.vars(),
            &dir,
            &mut HashMap::new(),
            &mut |_| {},
        )?));
        view = context
            .vars
            .lock()
            .expect("vars lock")
            .play_view(&scope, context.with_hostvars);
    }
    // A name that is the `hosts` text, a list's included, is one nobody wrote.
    let name = if play.name != play.hosts && Templar::is_template(&play.name) {
        Some(rendered_name(play, context.templar, view.vars())?)
    } else {
        None
    };
    let mut patterns: Vec<String> = Vec::new();
    let mut shown = None;
    let mut nameless = false;
    for written in &play.host_patterns {
        // One pass over the settled variables: what it makes is the pattern, and nothing renders
        // it again.
        let (rendered, _) = context
            .templar
            .render_one_pass_tainted(written, view.vars())
            .map_err(|err| undefined(&err.0))?;
        match rendered {
            Value::String(text) => {
                if text.is_empty() {
                    return Err(refuse(
                        "Keyword 'hosts' is required, and cannot have empty values.",
                    ));
                }
                shown = Some(text.clone());
                patterns.push(text.to_string());
            }
            // A list is a list of patterns when `hosts` was one string. Inside a list written as
            // one it is an item that is not a string.
            Value::Array(items) if !play.host_list => {
                let mut texts = Vec::new();
                for item in items.iter() {
                    texts.push(string_item(item).ok_or_else(|| not_a_string(&refuse, item))?);
                }
                shown = Some(Arc::new(crate::listing::patterns(&texts)));
                patterns.extend(texts);
            }
            // `none` is the pattern `None`, which matches nothing and is warned about. The
            // reference names the play with nothing: its banner has no brackets.
            Value::Null => {
                nameless = true;
                patterns.push("None".to_string());
            }
            other => return Err(not_a_string(&refuse, &other)),
        }
    }
    let mut play = play.clone();
    play.hosts = patterns.join(",");
    if unnamed {
        play.name = shown
            .unwrap_or_else(|| Arc::new(play.hosts.clone()))
            .to_string();
        play.nameless = nameless;
    } else if let Some(name) = name {
        play.name = name;
    }
    play.host_patterns = patterns;
    Ok(Cow::Owned(play))
}

/// A name the author wrote, rendered against the play's variables, the extra vars and the hosts
/// the play will run on, before the hosts: measured on ansible-core 2.19.12, one that does not
/// render is `Error processing keyword 'name'` at the name itself, exit 4, before the banner.
fn rendered_name(play: &Play, templar: &Templar, vars: Vars<'_>) -> anyhow::Result<String> {
    let (rendered, _) = templar
        .render_one_pass_tainted(&play.name, vars)
        .map_err(|err| {
            let message = format!("Error processing keyword 'name': {}", err.0);
            match crate::template::written_at("name", &play.name) {
                Some(origin) => {
                    let located = crate::playbook::Located {
                        message,
                        origin,
                        help: None,
                    };
                    Refusal::at(4, located.text().trim_end())
                }
                None => Refusal::at(4, message),
            }
        })?;
    Ok(rendered
        .as_str()
        .map_or_else(|| rendered.to_string(), str::to_string))
}

fn string_item(item: &Value) -> Option<String> {
    item.as_str().map(str::to_string)
}

fn not_a_string(refuse: &impl Fn(&str) -> anyhow::Error, item: &Value) -> anyhow::Error {
    refuse(&format!(
        "Keyword 'hosts' items must be of type 'str', not '{}'.",
        python_type(item)
    ))
}
