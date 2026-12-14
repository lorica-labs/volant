// SPDX-License-Identifier: GPL-3.0-or-later
//! Keyword inheritance down a block.

use crate::playbook::PlayTask;
use crate::roles::{OwnVars, RoleVars};
use crate::tags::Tagged;

pub(super) fn extend(target: &mut Tagged, source: &Tagged) {
    target.extend(source);
}

/// Lays what the rest of the play lends under one role's own values.
///
/// Measured on ansible-core 2.19.12: a role sees the `defaults` and `vars` every public role of the
/// play holds, its own over them. `group` is what the roles of the same statement lend each
/// other, a dependency and the role that asked for it, public or not; it is kept with the role's
/// own values so that the next public statement can lay its variables under the role again
/// without losing it.
pub(crate) fn lay_under(role: &mut RoleVars, exported: &RoleVars, group: Option<(Tagged, Tagged)>) {
    let own = role.own.get_or_insert_with(|| {
        Box::new(OwnVars {
            defaults: role.defaults.clone(),
            vars: role.vars.clone(),
            ..OwnVars::default()
        })
    });
    if let Some((defaults, vars)) = group {
        own.group_defaults = defaults;
        own.group_vars = vars;
    }
    role.defaults = stacked(&[
        &exported.defaults,
        &own.group_defaults,
        &role.inherited_defaults,
        &own.defaults,
    ]);
    role.vars = stacked(&[
        &exported.vars,
        &own.group_vars,
        &role.inherited_vars,
        &own.vars,
    ]);
}

/// Layers in one map, the lowest first. A layer that adds nothing costs nothing: what a public
/// role lays over what the play lends is in it already, so the roles of a play read one map. A
/// copy for each role grew with the square of their number.
fn stacked(layers: &[&Tagged]) -> Tagged {
    let mut out = Tagged::default();
    for layer in layers {
        if !out.holds(layer) {
            extend(&mut out, layer);
        }
    }
    out
}

/// A keyword that may be a template, as the layer that wrote it says: the inner layer when it
/// wrote the keyword in either form, the outer one otherwise.
fn layered_keyword<T: Copy>(
    inner: (Option<T>, &Option<String>),
    outer: (Option<T>, &Option<String>),
) -> (Option<T>, Option<String>) {
    let (value, template) = if inner.0.is_some() || inner.1.is_some() {
        inner
    } else {
        outer
    };
    (value, template.clone())
}

/// Whether `task` writes the boolean keyword `key`, as a literal or as text that waits.
fn writes(task: &PlayTask, key: &str) -> bool {
    let literal = match key {
        "become" => task.r#become,
        "no_log" => task.no_log,
        "run_once" => task.run_once,
        "any_errors_fatal" => task.any_errors_fatal,
        "ignore_unreachable" => task.ignore_unreachable,
        "delegate_facts" => task.delegate_facts,
        _ => None,
    };
    literal.is_some() || task.deferred.text(key).is_some()
}

/// One task with the keywords of everything above it folded in. The inner value wins wherever it
/// says anything, and `when` concatenates outer first: measured on ansible-core 2.19.12, a block
/// with a false `when` and a task with a true one skips reporting the **block's** condition as
/// the `false_condition`, so the outer condition has to be evaluated first.
pub(super) fn merge(outer: &PlayTask, inner: &PlayTask) -> PlayTask {
    let mut task = inner.clone();
    task.when = outer
        .when
        .iter()
        .chain(&inner.when)
        .cloned()
        .collect::<Vec<_>>();
    // Measured: a block saying `ignore_errors: true` loses to a task saying `ignore_errors:
    // false` inside it, which is why the keyword is three-state all the way down here.
    task.ignore_errors = inner
        .ignore_errors
        .clone()
        .or_else(|| outer.ignore_errors.clone());
    // The keywords that may be templates: the inner layer wins whichever form it is written in, a
    // literal or a template, and takes both fields with it, so that an inner `false` hides an
    // outer template and an inner template hides an outer `true`.
    let (timeout, timeout_template) = layered_keyword(
        (inner.timeout, &inner.deferred.timeout),
        (outer.timeout, &outer.deferred.timeout),
    );
    task.timeout = timeout;
    task.deferred.timeout = timeout_template;
    task.throttle = inner.throttle.clone().or_else(|| outer.throttle.clone());
    task.debugger = inner.debugger.clone().or_else(|| outer.debugger.clone());
    // All three-state for the same reason `ignore_errors` is: a play or a block that says one
    // thing and a task that says the other have to be told apart from a task that says nothing.
    (task.no_log, task.deferred.no_log) = layered_keyword(
        (inner.no_log, &inner.deferred.no_log),
        (outer.no_log, &outer.deferred.no_log),
    );
    task.check_mode = inner
        .check_mode
        .clone()
        .or_else(|| outer.check_mode.clone());
    task.diff = inner.diff.clone().or_else(|| outer.diff.clone());
    // Three-state for the same reason, and inherited the same way: `Block.fattributes` carries
    // all three, `Play.fattributes` carries `run_once` alone, and the innermost value wins.
    (task.run_once, task.deferred.run_once) = layered_keyword(
        (inner.run_once, &inner.deferred.run_once),
        (outer.run_once, &outer.deferred.run_once),
    );
    (task.any_errors_fatal, task.deferred.any_errors_fatal) = layered_keyword(
        (inner.any_errors_fatal, &inner.deferred.any_errors_fatal),
        (outer.any_errors_fatal, &outer.deferred.any_errors_fatal),
    );
    (task.ignore_unreachable, task.deferred.ignore_unreachable) = layered_keyword(
        (inner.ignore_unreachable, &inner.deferred.ignore_unreachable),
        (outer.ignore_unreachable, &outer.deferred.ignore_unreachable),
    );
    (task.delegate_facts, task.deferred.delegate_facts) = layered_keyword(
        (inner.delegate_facts, &inner.deferred.delegate_facts),
        (outer.delegate_facts, &outer.deferred.delegate_facts),
    );
    task.delegate_to = inner
        .delegate_to
        .clone()
        .or_else(|| outer.delegate_to.clone());
    // `environment` is the one keyword here that does not have a winner: measured on
    // ansible-core 2.19.12, a play's layer and a task's layer are both in force and the task's
    // wins name by name, so the layers are stacked outermost first and merged when the task runs.
    task.environment = outer
        .environment
        .iter()
        .chain(&inner.environment)
        .cloned()
        .collect();
    // `module_defaults` stacks layers like `environment`; the winner per module is settled when
    // the task runs, where the values are rendered.
    task.module_defaults = outer
        .module_defaults
        .iter()
        .chain(&inner.module_defaults)
        .cloned()
        .collect();
    task.collections = inner
        .collections
        .clone()
        .or_else(|| outer.collections.clone());
    task.connect = inner.connect.over(&outer.connect);
    (task.r#become, task.deferred.r#become) = layered_keyword(
        (inner.r#become, &inner.deferred.r#become),
        (outer.r#become, &outer.deferred.r#become),
    );
    // A keyword the inner layer does not write keeps the place the outer layer wrote it at.
    for (key, origin) in &outer.deferred.origins {
        if !writes(inner, key) {
            task.deferred.origins.insert(key, origin.clone());
        }
    }
    task.become_user = inner
        .become_user
        .clone()
        .or_else(|| outer.become_user.clone());
    // Tags are a set, and they only ever grow downwards: measured on ansible-core 2.19.12, a
    // task inside a block tagged `outer` is selected by `--skip-tags outer` as surely as the
    // block is, and it lists as `TAGS: [inner, outer]` with its own. Sorted and deduplicated
    // here because every reader of the list treats it as a set - the listings sort what they
    // print, and the selection asks whether a name is in it.
    task.tags = inner
        .tags
        .iter()
        .chain(&outer.tags)
        .cloned()
        .collect::<Vec<_>>();
    task.tags.sort_unstable();
    task.tags.dedup();
    // The nearest `notify` wins and the others are dropped: measured on ansible-core 2.19.12, a
    // task with `notify: own` under a block with `notify: blk` runs `own` alone, a task in an
    // inner block with `notify: inner` under an outer one with `notify: outer` runs `inner`
    // alone, and a task with none takes its block's. A task that writes `notify: []` notifies
    // nothing.
    if task.notify.is_empty() && !inner.value_origins.contains_key("notify") {
        task.notify.clone_from(&outer.notify);
    }
    // The outer map first, so a name the task sets itself keeps the task's value.
    let mut vars = outer.vars.clone();
    vars.overlay(&inner.vars);
    task.vars = vars;
    task
}

#[cfg(test)]
mod tests {
    use crate::value::json;

    use super::*;

    fn tagged(name: &str, value: &str) -> Tagged {
        let mut vars = Tagged::default();
        vars.insert(name.to_string(), json!(value), None);
        vars
    }

    /// The roles of a play read one map of what they all lend, however many they are, and a
    /// role whose own value another role overrides still reads its own.
    #[test]
    fn roles_share_what_the_play_lends() {
        let role = |name: &str, value: &str| RoleVars {
            defaults: tagged(name, value),
            ..RoleVars::default()
        };
        // The last two set one name.
        let mut roles = [
            role("a", "1"),
            role("b", "2"),
            role("c", "3"),
            role("c", "4"),
        ];
        let mut exported = RoleVars::default();
        for role in &roles {
            extend(&mut exported.defaults, &role.defaults);
        }
        for role in &mut roles {
            lay_under(role, &exported, None);
        }
        let lent = exported.defaults.as_map();
        for role in [&roles[0], &roles[1], &roles[3]] {
            assert!(std::ptr::eq(role.defaults.as_map(), lent), "one map");
        }
        assert_eq!(roles[2].defaults["c"], json!("3"));
        assert_eq!(roles[2].defaults["a"], json!("1"));
    }
}
