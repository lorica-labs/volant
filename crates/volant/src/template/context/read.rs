// SPDX-License-Identifier: GPL-3.0-or-later
//! How a render reads one name of the host's variables: a string trusted as a template is rendered
//! when a template reads it, and any other string is its text.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::value::Value;

use super::super::tagged::{to_template_cached, to_template_layer, to_template_tagged};
use super::super::vm::holds_trusted_template;
use super::super::{HOSTVARS_KEYS, RECURSION, TemplateError};
use super::{ALLITEMS_KEY, Context, Hostvars, LOOP_KEY, LoopView, Memo};
use crate::tags::TagTree;

/// Whether `key` is bound by the engine for its own use and never written by a playbook: the
/// internal bindings of a render. A read of such a name gives the value as bound.
fn engine_owned(key: &str) -> bool {
    key.starts_with("__volant_") || key.contains("::")
}

/// Names being resolved at once before a read is called a loop. The reference stops at Python's
/// recursion limit, and a chain this long is never an intended one.
const MAX_RESOLVING: usize = 64;

/// ansible-core's private switch, which the integration tests set to see an untrusted template
/// met in a render: measured on 2.19.12, `warning` says so, once per text.
static WARN_UNTRUSTED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
    std::env::var("_ANSIBLE_TEMPLAR_UNTRUSTED_TEMPLATE_BEHAVIOR").as_deref() == Ok("warning")
});

/// The warning names the value's origin when it has one, as `Origin: <CLI option '-e'>`.
fn warn_untrusted(value: &Value, tree: Option<&TagTree>) {
    if *WARN_UNTRUSTED
        && let Value::String(text) = value
        && super::super::Templar::is_template(text)
    {
        let origin = tree
            .and_then(|t| crate::tags::get(t.own()).origin)
            .map(|o| format!("\nOrigin: {}", crate::tags::origin_text(o)))
            .unwrap_or_default();
        crate::render::warn_once(&format!(
            "[WARNING]: {}{origin}\n\n{text}\n\n{}\n\n",
            super::super::UNTRUSTED,
            super::super::UNTRUSTED_HELP,
        ));
    }
}

/// [`warn_untrusted`] for each string of `value` that `tree` does not trust, as the reference's
/// templar warns on each one it meets while it renders the value.
fn warn_untrusted_parts(value: &Value, tree: Option<&TagTree>) {
    if !*WARN_UNTRUSTED {
        return;
    }
    match value {
        Value::String(_) if !tree.is_some_and(|t| crate::tags::is_trusted(t.own())) => {
            warn_untrusted(value, tree);
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                warn_untrusted_parts(item, tree.and_then(|t| t.index(i)));
            }
        }
        Value::Object(map) => {
            for (at, (key, item)) in map.iter().enumerate() {
                warn_untrusted_parts(item, tree.and_then(|t| t.at_nth(at, key)));
            }
        }
        _ => {}
    }
}

impl Context {
    /// What the template of `key` failed with when it read a name with no value, and where it
    /// was written.
    pub(in crate::template) fn undefined_in(
        &self,
        key: &str,
    ) -> Option<(String, Option<crate::playbook::Origin>)> {
        self.undefined_in
            .lock()
            .expect("template undefined")
            .get(key)
            .cloned()
    }

    pub(super) fn fail(&self, error: TemplateError) {
        self.failure
            .lock()
            .expect("template failure")
            .get_or_insert(error);
        self.failed.store(true, Ordering::Relaxed);
    }

    /// Whether a read of `key` reads what a managed host sent, looking in the layers in the order
    /// [`Context::read`] does.
    pub(in crate::template) fn reads_host_text(&self, key: &str) -> bool {
        let listed = |name: &str| self.data_lists.as_ref().is_some_and(|d| d.contains(name));
        if key == "hostvars" {
            let named = if self.hostvars.is_some() {
                "hostvars"
            } else {
                HOSTVARS_KEYS
            };
            if listed(named) {
                return true;
            }
        }
        if self.shared.as_ref().is_some_and(|s| s.contains_key(key)) {
            return listed(key);
        }
        // An `ansible_facts` left empty is what a host with no facts answers: nothing it sent.
        if let Some(fact) = self.facts.as_ref().and_then(|f| f.get(key)) {
            return fact.as_object().is_none_or(|map| !map.is_empty());
        }
        if self.vars.contains_key(key) {
            return self.tree_of(key).is_some_and(from_host);
        }
        self.base
            .as_ref()
            .and_then(|base| base.tree(key))
            .is_some_and(from_host)
    }

    fn tree_of(&self, key: &str) -> Option<&TagTree> {
        self.tags.as_ref()?.get(key)
    }

    /// What a variable holding a template reads as: the value the template renders to, with the
    /// context the reading template runs in, as the reference does when it reads a variable.
    ///
    /// Not stored when the render did not finish, so a later read tries again.
    fn resolve(
        self: &Arc<Self>,
        key: &str,
        raw: &Value,
        tree: Option<&TagTree>,
    ) -> (minijinja::Value, bool) {
        if raw.is_array() || raw.is_object() {
            return (super::lazy::Lazy::value(self, key, raw, tree), true);
        }
        {
            let mut stack = self.resolving.lock().expect("template resolving");
            if stack.len() >= MAX_RESOLVING || stack.iter().any(|name| name == key) {
                drop(stack);
                self.fail(TemplateError(RECURSION.into()));
                return (minijinja::Value::UNDEFINED, false);
            }
            stack.push(key.to_string());
        }
        let ctx = minijinja::Value::from_dyn_object(Arc::clone(self));
        // A failure the render under way already met stays its own: the nested render reports
        // the failures of its variable, and takes only those.
        let earlier = self.failure.lock().expect("template failure").take();
        let earlier_failed = self.failed.swap(false, Ordering::Relaxed);
        let earlier_held = std::mem::take(&mut *self.held.lock().expect("template held values"));
        // The render under way keeps what it has read so far; the nested one starts clean so that
        // it can tell whether this variable's own text came from a host.
        let before = self.tainted.swap(false, Ordering::Relaxed);
        let mut from_host = false;
        // A variable that is another one holding a lazy value is that value, still lazy.
        let (rendered, passed) = super::lazy::passing(&ctx, || {
            let written = || self.written(key, raw, tree);
            crate::template::audit::held(raw.as_str(), written, || {
                crate::template::vm::apart(|| {
                    self.templar
                        .render_read(raw, tree, &ctx, &self.tainted, &mut from_host)
                })
            })
        });
        from_host |= self.tainted.load(Ordering::Relaxed);
        self.tainted.store(before || from_host, Ordering::Relaxed);
        self.resolving.lock().expect("template resolving").pop();
        {
            let mut held = self.held.lock().expect("template held values");
            let later = std::mem::replace(&mut *held, earlier_held);
            held.extend(later);
        }
        if earlier_failed {
            *self.failure.lock().expect("template failure") = earlier;
            self.failed.store(true, Ordering::Relaxed);
        }
        if from_host {
            self.soiled
                .lock()
                .expect("template soiled")
                .insert(key.to_string());
            self.any_soiled.store(true, Ordering::Relaxed);
        }
        if let Some(lazy) = passed {
            return (lazy, true);
        }
        match rendered {
            Ok((value, tree)) => (self.registry.keeping(&value, tree.as_ref()), true),
            // A variable that reads a name with no value has none either, which is what
            // `default` and `is defined` ask.
            Err(error) if error.is_undefined() => {
                let written = raw
                    .as_str()
                    .and_then(|text| crate::template::written::written_at(key, text));
                self.undefined_in
                    .lock()
                    .expect("template undefined")
                    .insert(key.to_string(), (error.0, written));
                (minijinja::Value::UNDEFINED, false)
            }
            // A `!vault` the run cannot open is handed on, for `unvault` to open with its own
            // secret; any other use fails the render. So is a template that reads one.
            Err(error) if error.0.starts_with(crate::vault::UNDECRYPTABLE) => {
                let read = self.unopened.lock().expect("template unopened").take();
                let own = raw.as_str().and_then(crate::yaml::vault_text);
                if let Some(ciphertext) = own.or(read) {
                    (self.undecryptable(ciphertext, error), false)
                } else {
                    self.fail(error);
                    (minijinja::Value::UNDEFINED, false)
                }
            }
            Err(error) => {
                let class = if error.0.starts_with("Syntax error in template") {
                    "AnsibleTemplateSyntaxError"
                } else if super::super::bridged::is_plugin_failure(&error.0) {
                    super::held::PLUGIN_FAILED
                } else {
                    "AnsibleTemplateError"
                };
                if let Some(marker) = self.captured(class, error.0.clone(), error.clone()) {
                    return (marker, false);
                }
                // A syntax error is placed in the variable's template, under the value.
                if class == "AnsibleTemplateSyntaxError" {
                    let written = raw
                        .as_str()
                        .and_then(|text| crate::template::written::written_at(key, text));
                    crate::template::written::set_inner(Some((error.0.clone(), written)));
                }
                self.fail(error);
                (minijinja::Value::UNDEFINED, false)
            }
        }
    }

    /// Where the template `raw` the variable `key` holds was written.
    fn written(
        &self,
        key: &str,
        raw: &Value,
        tree: Option<&TagTree>,
    ) -> Option<crate::playbook::Origin> {
        let tagged = tree
            .and_then(|tree| crate::tags::get(tree.own()).origin)
            .and_then(crate::tags::origin_place);
        match tagged {
            Some((path, line, col)) => Some(crate::playbook::Origin {
                path,
                line: line as usize,
                col: col as usize,
            }),
            None => crate::template::written::written_at(key, raw.as_str()?),
        }
    }

    /// A member of a lazy value, named by the path to it: rendered as a variable is when it holds
    /// a template, as it is otherwise, and kept for the rest of the render either way.
    pub(super) fn member(
        self: &Arc<Self>,
        name: &str,
        raw: &Value,
        tree: Option<&TagTree>,
    ) -> minijinja::Value {
        if let Some(value) = self.memo.lookup(name) {
            return value;
        }
        let (value, keep) = if holds_trusted_template(raw, tree) {
            self.resolve(name, raw, tree)
        } else {
            (self.registry.keeping(raw, tree), true)
        };
        if keep && !crate::template::connection::reached() {
            self.memo.store(name, &value);
        }
        value
    }

    /// Whether `key` is answered by a fact injected at the top level: `ansible_facts` and
    /// `ansible_local` are not, and an inventory-wide value of the name answers first.
    pub(super) fn injected_fact(&self, key: &str) -> bool {
        !matches!(key, "ansible_facts" | "ansible_local")
            && self.facts.as_ref().is_some_and(|f| f.get(key).is_some())
            && self.shared.as_ref().is_none_or(|s| s.get(key).is_none())
    }

    /// The value of `key`, and whether the render may keep it for its next read of the name.
    pub(super) fn read(self: &Arc<Self>, key: &str) -> Option<(minijinja::Value, bool)> {
        crate::template::connection::note(self, key);
        let (value, keep) = self.read_layers(key)?;
        Some((value, keep && !crate::template::connection::reached()))
    }

    fn read_layers(self: &Arc<Self>, key: &str) -> Option<(minijinja::Value, bool)> {
        // A map that carries a `hostvars` key of its own - a fixture, a recorded scope -
        // keeps being read from the map when no view came with it, so the two sources never
        // disagree about which one answers.
        if key == "hostvars"
            && let Some(hostvars) = &self.hostvars
        {
            let view = minijinja::Value::from_object(Hostvars {
                hosts: Arc::clone(hostvars),
                listed: self.shared.clone(),
                data_lists: self.data_lists.clone(),
                tainted: Arc::clone(&self.tainted),
                memo: Memo::default(),
                templar: self.templar.clone(),
                reader: Arc::downgrade(self),
            });
            return Some((view, true));
        }
        // Before every layer: a magic variable beats a variable of the same name, which a play
        // or `-e` can set. This one is answered only when a template reads it.
        if key == PLAYBOOK_PYTHON {
            return playbook_python();
        }
        if key == crate::template::TASK_KEY {
            return Some((super::CurrentTask::value(self.vars.get(key)), true));
        }
        // Before the host's own map, never after: these are the inventory-wide values, and
        // they used to be merged into that map last, so they beat a fact of the same name.
        // A loop variable or a registered name that collides with one of them is not here
        // to be found: `HostVars::insert` drops it from the host's shared map as it writes.
        if let Some(shared) = &self.shared
            && let Some(value) = shared.get(key)
        {
            return Some((shared.template_value(key, value), true));
        }
        // Between the two: the facts that answer, the ones no layer of the map outranks.
        if let Some(facts) = &self.facts
            && let Some(value) = facts.get(key)
        {
            return Some((facts.template_value(key, value), true));
        }
        if key == LOOP_KEY
            && let (Some(Value::Object(fields)), Some(base)) = (self.vars.get(key), &self.base)
            && base.contains_key(ALLITEMS_KEY)
        {
            let view = minijinja::Value::from_object(LoopView {
                fields: Arc::unwrap_or_clone(fields.clone()),
                base: base.clone(),
            });
            return Some((view, true));
        }
        if let Some(value) = self.vars.get(key) {
            let tree = self.tree_of(key);
            if engine_owned(key) {
                warn_untrusted(value, tree);
            } else {
                warn_untrusted_parts(value, tree);
                if holds_trusted_template(value, tree) {
                    return Some(self.resolve(key, value, tree));
                }
            }
            let out = match &self.converted {
                Some(cache) => {
                    to_template_cached(value, key, self.tags.as_ref(), &self.registry, cache)
                }
                None => to_template_tagged(value, key, self.tags.as_ref(), &self.registry),
            };
            return Some((out, true));
        }
        // The variables the items of a loop share hold no template that a render could change:
        // `HostVars::shared_by_items` keeps in `map` every value that has one. So a read of this
        // layer has nothing to resolve.
        let base = self.base.as_ref()?;
        let value = base.get(key)?;
        warn_untrusted(value, None);
        let out = to_template_layer(base.layer_of(key)?, key, value, &self.registry);
        Some((out, true))
    }
}

fn from_host(tree: &TagTree) -> bool {
    crate::tags::is_from_host(tree.own())
}

/// The magic variable that names the interpreter running the controller's Python code.
pub(super) const PLAYBOOK_PYTHON: &str = "ansible_playbook_python";

/// `ansible_playbook_python`, the reference's `sys.executable`: the controller's own Python.
/// Looking it up can start a Python probe, so it is answered here, when a template reads it,
/// and never stored with the other magic variables. Undefined when no interpreter resolves.
fn playbook_python() -> Option<(minijinja::Value, bool)> {
    let python = crate::runtime::resolve::controller_python()?;
    Some((minijinja::Value::from(python), true))
}

/// `read`, a read that may go on without the value: a failure it raises is forgotten.
pub(in crate::template) fn forgiving<T>(ctx: &minijinja::Value, read: impl FnOnce() -> T) -> T {
    let earlier = ctx
        .downcast_object_ref::<Context>()
        .is_some_and(|ctx| ctx.failed.load(Ordering::Relaxed));
    let out = read();
    if !earlier {
        take_failure(ctx);
    }
    out
}

/// The error a nested render raised that its reader could not take, if one did, and clears it. A
/// read cannot raise from inside the engine: it answers undefined, and the render that made the
/// read reports the cause in place of whatever that undefined value did to it.
pub(in crate::template) fn take_failure(ctx: &minijinja::Value) -> Option<TemplateError> {
    let ctx = ctx.downcast_object_ref::<Context>()?;
    if !ctx.failed.swap(false, Ordering::Relaxed) {
        return None;
    }
    let failure = ctx.failure.lock().expect("template failure").take();
    let held = ctx.untaken();
    failure.or(held)
}
