// SPDX-License-Identifier: GPL-3.0-or-later
//! The facts a looped `set_fact` leaves for the items after it.
//!
//! ansible-core's `TaskExecutor._run_loop` lays what each item's result returned in
//! `ansible_facts` over the variables of the next item. Measured on ansible-core 2.19.12:
//! `set_fact: {x: "{{ x + [item] }}"}` over `[1, 2, 3]` ends with `[1, 2, 3]`; the facts of an item
//! that a `when` left out or that failed to render are not carried; a variable built from the fact
//! (`y: "{{ x | length }}"`) renders again with the new value; and the carried fact beats an
//! extra variable and a role parameter for the items of that loop only. The store keeps the old
//! rule: a failed task writes nothing, and the facts land once the task is judged.

use std::collections::BTreeSet;

use crate::value::{Map, Value};

use crate::template::Templar;
use crate::vars::HostVars;

use super::Item;
use crate::executor::run::set_fact_names;

/// Whether the items of a controller-side loop render as the loop reaches them: measured on
/// ansible-core 2.19.12, a `set_fact` or `debug` loop with a `loop_control.pause` reads `now()`
/// after each pause, so its items cannot be rendered before the first one runs.
pub(super) fn paced(task: &crate::playbook::PlayTask, options: &super::LoopOptions) -> bool {
    options.pause.is_some_and(|pause| !pause.is_zero())
        && (is_local(&task.module) || crate::action_plugins::controller_side(&task.module))
}

/// Whether the items after the first render as the loop reaches them rather than all at once: a
/// paced loop's, a `break_when` loop's, and a looped `set_fact`'s, whose items then each hold
/// their copy of the facts they read only while they run (see [`Carry::shed`]). A loop with a
/// `loop_control.label` renders its items at once.
pub(super) fn defers(
    task: &crate::playbook::PlayTask,
    options: &super::LoopOptions,
    carry: Option<&Carry>,
) -> bool {
    let lazy = carry.is_some() && task.loop_label.is_none();
    paced(task, options) || lazy || (!task.break_when.is_empty() && carry.is_none())
}

/// Lays what item `ii - 1` set over item `ii` before it renders, when the items of a looped
/// `set_fact` render as the loop reaches them ([`paced`]): what [`Carry::vars`] and the item's
/// own pass do in `prepare` for an item rendered there.
pub(in crate::executor) fn carry_on(
    carry: Option<&mut Carry>,
    items: &mut [Item],
    ii: usize,
    templar: &Templar,
) {
    let (Some(carry), Some(index)) = (carry, ii.checked_sub(1)) else {
        return;
    };
    carry.take(&items[index], templar);
    carry.shed(items, index);
    let Some(item) = items.get_mut(ii).filter(|item| item.deferred) else {
        return;
    };
    carry.lay_rebuilt(&mut item.vars);
    carry.lay_over(&mut item.vars);
    item.vars.map = templar.resolve_vars(&item.vars);
}

/// What the items before the current one set, for one host.
pub(in crate::executor) struct Carry {
    /// The host's variables before they resolved each other: where the templates of `rebuilt`
    /// come from.
    merged: HostVars,
    facts: Map<String, Value>,
    /// The carried names whose value came from a managed host: they stay data.
    data: BTreeSet<String>,
    /// The carried names and the variables built from them, directly or through other
    /// variables: each name is followed once.
    reach: BTreeSet<String>,
    /// The templates, as the host wrote them, of the variables in `reach` that are not carried
    /// names. An item renders them again and takes every other variable as it resolved.
    rebuilt: crate::tags::Tagged,
}

impl Carry {
    /// The variables of `merged` built from one of `names`, as they were written.
    pub(super) fn built_from(names: &[&str], merged: &HostVars) -> crate::tags::Tagged {
        let mut carry = Self::new(merged.clone());
        carry.reach.extend(names.iter().map(ToString::to_string));
        carry.follow();
        carry.rebuilt
    }

    pub(super) fn new(merged: HostVars) -> Self {
        Self {
            merged,
            facts: Map::new(),
            data: BTreeSet::new(),
            reach: BTreeSet::new(),
            rebuilt: crate::tags::Tagged::default(),
        }
    }

    /// The variables of the next item: `base`, with the carried facts laid over it. The
    /// variables built from a carried name go back to their templates, so that the pass that
    /// binds the loop variable renders them again. Only those are copied from the unresolved
    /// map, because the rest of it is as large as the host's variables.
    pub(super) fn vars(&self, base: &HostVars) -> HostVars {
        let mut vars = base.clone();
        if !self.facts.is_empty() {
            self.lay_rebuilt(&mut vars);
            self.lay_over(&mut vars);
        }
        vars
    }

    fn lay_rebuilt(&self, vars: &mut HostVars) {
        for (name, template) in &self.rebuilt {
            let tree = self.rebuilt.tree(name).cloned();
            vars.insert_tagged(name.clone(), template.clone(), tree);
        }
    }

    /// Lays the carried facts over `vars`, each with the trust it was set with.
    pub(super) fn lay_over(&self, vars: &mut HostVars) {
        for (name, value) in &self.facts {
            if self.data.contains(name) {
                vars.insert_from_host(name.clone(), value.clone());
            } else {
                vars.insert(name.clone(), value.clone());
            }
        }
    }

    /// Lets item `ii` go of what it no longer needs once the next item took what it set: its copy
    /// of each carried fact and the values of its arguments, which its result holds from then on.
    /// Each item would otherwise keep two more copies of a list the loop grows, until the loop
    /// ends. The first item keeps its variables: the handler names a `notify` reaches are rendered
    /// with them.
    fn shed(&self, items: &mut [Item], ii: usize) {
        let Some(item) = items.get_mut(ii) else {
            return;
        };
        // Its names are rendered: what reads the item later needs only the keys.
        if !matches!(item.set_fact_names.get(), Some(Ok(_))) {
            return;
        }
        if ii > 0 {
            for name in self.facts.keys() {
                item.vars.map.remove(name);
            }
        }
        for (key, value) in &mut item.args {
            if key != "cacheable" {
                *value = Value::Null;
            }
        }
    }

    /// Adds to `reach` every variable that reads a name already in it, until none is left.
    fn follow(&mut self) {
        loop {
            // Only a trusted template renders again.
            let map = &self.merged.map;
            let found: Vec<(String, Value)> = map
                .iter()
                .filter(|(key, _)| !self.reach.contains(*key))
                .filter(|(key, value)| {
                    crate::template::holds_trusted_template(value, map.tree(key))
                })
                .filter(|(_, value)| self.reach.iter().any(|name| mentions(value, name)))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            if found.is_empty() {
                return;
            }
            for (key, value) in found {
                self.reach.insert(key.clone());
                let tree = self.merged.map.tree(&key).cloned();
                self.rebuilt.insert(key, value, tree);
            }
        }
    }

    /// Takes what `item` sets: nothing for an item left out by its `when` or whose keys do not
    /// render. The trust is the one `record_local_facts` writes the same names with.
    pub(super) fn take(&mut self, item: &Item, templar: &Templar) {
        if item.skipped.is_some() {
            return;
        }
        let Ok(names) = set_fact_names(item, templar) else {
            return;
        };
        for (name, value, data) in names {
            if self.reach.insert(name.clone()) {
                self.follow();
            }
            if data {
                self.data.insert(name.clone());
            } else {
                self.data.remove(&name);
            }
            self.facts.insert(name, value.clone());
        }
    }
}

/// Whether a template inside `value` spells `name` as a word. A name inside a longer one does not
/// count; a quoted one does, for `vars['x']`.
fn mentions(value: &Value, name: &str) -> bool {
    match value {
        Value::String(text) => (text.contains("{{") || text.contains("{%")) && spells(text, name),
        Value::Array(items) => items.iter().any(|v| mentions(v, name)),
        Value::Object(map) => map.values().any(|v| mentions(v, name)),
        _ => false,
    }
}

pub(super) fn spells(text: &str, name: &str) -> bool {
    let word = |c: char| c == '_' || c.is_ascii_alphanumeric();
    text.match_indices(name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        !before.is_some_and(word) && !after.is_some_and(word)
    })
}

/// Whether the module runs on the controller: a builtin no plugin of the run's own overrides, or
/// `ansible._protomatter.debug`.
pub(super) fn is_local(module: &str) -> bool {
    let builtin = volant_protocol::modules::local(module).is_some();
    builtin && !crate::action_plugins::overridden(module)
        || module == crate::executor::run::PROTOMATTER_DEBUG
}

/// The arguments and keywords of an item [`super::prepare`] left for the loop to reach, rendered now,
/// and the warnings the render raised. Measured on ansible-core 2.19.12: an item behind a
/// `break_when` that ended the loop renders none of them, so a lookup in its `msg` never runs.
pub(in crate::executor) fn render_deferred(
    task: &crate::playbook::PlayTask,
    plan: &super::PlayPlan,
    templar: &Templar,
    host: &str,
    item: &mut Item,
    index: usize,
) -> Vec<String> {
    let mut warnings = Vec::new();
    if !std::mem::take(&mut item.deferred) {
        return warnings;
    }
    let at = super::fields::Noting {
        prepare: crate::profile::next_prepare(),
        host,
        later_item: true,
        item: index,
        loop_names: [
            task.loop_var.as_str(),
            task.index_var.as_deref().unwrap_or_default(),
            "ansible_loop",
        ],
        defer: false,
    };
    // Its `when` again too: the facts the items before it set may decide it.
    let (fields, deprecations) = crate::playbook::shown_by(|| {
        super::fields::render_fields(
            task,
            plan,
            templar,
            &item.vars,
            &at,
            &mut None,
            &mut warnings,
        )
    });
    let fields = fields.unwrap_or_else(|err| super::failed_fields(task, &err, &item.vars, templar));
    item.deprecations = deprecations;
    if fields.skipped.is_some() {
        item.notify.clear();
    }
    item.skipped = fields.skipped;
    item.args = fields.args;
    item.args_untrusted = fields.args_untrusted;
    item.args_tags = fields.args_tags;
    item.environment = fields.environment;
    item.ignore_errors = fields.ignore_errors;
    item.check_mode = fields.check_mode;
    item.diff = fields.diff;
    super::settle_label(task, item);
    warnings
}

#[cfg(test)]
mod tests {
    use crate::value::json;
    use rstest::rstest;

    use super::{Carry, mentions};
    use crate::vars::HostVars;

    /// An item starts from the host's resolved variables, and only the variables built from a
    /// carried name go back to their templates: the others are not copied from the unresolved map.
    use crate::testing::put_written;

    #[test]
    fn the_variables_an_item_renders_again_are_the_ones_built_from_a_carried_name() {
        let mut merged = HostVars::default();
        put_written(&mut merged.map, "built", json!("{{ x }}"));
        put_written(&mut merged.map, "other", json!("{{ 1 + 1 }}"));
        let mut base = HostVars::default();
        base.map.insert("built".into(), json!("old"), None);
        base.map.insert("other".into(), json!(2), None);
        let mut carry = Carry::new(merged);
        carry.facts.insert("x".into(), json!(1));
        carry.reach.insert("x".into());
        carry.follow();
        let vars = carry.vars(&base);
        assert_eq!(vars.get("built"), Some(&json!("{{ x }}")));
        assert_eq!(vars.get("other"), Some(&json!(2)));
        assert_eq!(vars.get("x"), Some(&json!(1)));
    }

    /// A variable built from a variable built from a carried name is followed as well.
    #[test]
    fn a_variable_two_hops_from_a_carried_name_is_followed() {
        let mut merged = HostVars::default();
        put_written(&mut merged.map, "e", json!("{{ [x] }}"));
        put_written(&mut merged.map, "ee", json!("{{ e | length }}"));
        put_written(&mut merged.map, "other", json!("{{ y }}"));
        let mut carry = Carry::new(merged);
        carry.reach.insert("x".into());
        carry.follow();
        assert!(carry.rebuilt.contains_key("ee"));
        assert!(carry.reach.contains("ee"));
        assert!(!carry.reach.contains("other"));
    }

    fn item(x: crate::value::Value) -> crate::executor::prepare::Item {
        let mut vars = HostVars::default();
        vars.insert("x".into(), x.clone());
        crate::executor::prepare::Item {
            deferred: false,
            escalation: None,
            deprecations: Vec::new(),
            previous: None,
            delegate: None,
            element: Some(json!(0)),
            label: None,
            args: json!({"x": x, "cacheable": true})
                .as_object()
                .cloned()
                .unwrap(),
            args_untrusted: std::collections::BTreeSet::new(),
            args_tags: crate::tags::TagMap::new(),
            vars,
            environment: std::collections::BTreeMap::new(),
            ignore_errors: None,
            check_mode: None,
            diff: None,
            skipped: None,
            set_fact_names: std::sync::OnceLock::new(),
            label_error: None,
            notify: Vec::new(),
        }
    }

    /// Once the next item took what an item set, the item drops the carried list from its
    /// variables (but the first) and its argument values (but `cacheable`).
    #[test]
    fn an_item_lets_go_of_the_carried_list_once_the_next_one_took_it() {
        let templar = crate::template::Templar::new(std::path::PathBuf::from("."));
        let mut items = vec![
            item(json!([1])),
            item(json!([1, 2])),
            item(json!([1, 2, 3])),
        ];
        let mut carry = Carry::new(HostVars::default());
        for ii in 1..items.len() {
            super::carry_on(Some(&mut carry), &mut items, ii, &templar);
        }
        assert_eq!(carry.facts.get("x"), Some(&json!([1, 2])));
        assert_eq!(items[0].vars.get("x"), Some(&json!([1])));
        assert_eq!(items[1].vars.get("x"), None);
        assert_eq!(items[1].args.get("x"), Some(&json!(null)));
        assert_eq!(items[1].args.get("cacheable"), Some(&json!(true)));
        assert_eq!(items[2].args.get("x"), Some(&json!([1, 2, 3])));
    }

    #[rstest]
    #[case::bare("{{ x | length }}", "x", true)]
    #[case::quoted("{{ vars['x'] }}", "x", true)]
    #[case::longer_name("{{ max }}", "x", false)]
    #[case::suffix("{{ x_list }}", "x", false)]
    #[case::attribute("{{ a.x }}", "x", true)]
    #[case::plain_text("x", "x", false)]
    #[case::nested(json!({"k": ["{{ x }}"]}), "x", true)]
    fn a_template_mentions_a_name_only_as_a_word(
        #[case] value: impl Into<crate::value::Value>,
        #[case] name: &str,
        #[case] found: bool,
    ) {
        assert_eq!(mentions(&value.into(), name), found);
    }
}
