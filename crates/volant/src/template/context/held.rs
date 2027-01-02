// SPDX-License-Identifier: GPL-3.0-or-later
//! Values that stand for a failure the render has not raised yet.
//!
//! ansible-core keeps a `!vault` value encrypted until something reads its text, so `unvault`
//! with a secret of its own still opens one the run cannot, and every other use fails. It also
//! turns the error of a plugin, or of a variable's template, into a marker that travels through
//! the expression: `ansible._protomatter.dump_object` and `true_type` read it, anything else
//! fails with it. Here both are a [`Held`] value whose failure stays pending: the render fails
//! with it at its end, unless the one use that reads it took it.
//!
//! A filter hands an undecryptable value on without running, as it does an undefined one, so
//! `type_debug` behind it still names it. One that is taken and then used all the same fails
//! there: written as text it fails the render, as a result it has no JSON form. Its text is never
//! the ciphertext.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use minijinja::value::{Object, ObjectRepr};

use super::Context;
use crate::template::TemplateError;

#[derive(Debug)]
enum What {
    /// An undecryptable `!vault`, or text built from one: its ciphertext, for `unvault`.
    Vault(String),
    /// A captured error: the Python class ansible-core raises it as, and its message.
    Error {
        class: &'static str,
        message: String,
    },
}

#[derive(Debug)]
pub(in crate::template) struct Held {
    what: What,
    error: TemplateError,
    taken: AtomicBool,
    /// The render that read an undecryptable value, which a use after it was taken fails.
    reader: Weak<Context>,
}

/// Whether this run read an undecryptable `!vault`: until then no value is looked into for one.
static VAULT_HELD: AtomicBool = AtomicBool::new(false);

impl Object for Held {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    /// Measured on ansible-core 2.22.1: an attribute of an undecryptable value is that value.
    fn get_value(self: &Arc<Self>, _: &minijinja::Value) -> Option<minijinja::Value> {
        matches!(self.what, What::Vault(_))
            .then(|| minijinja::Value::from_dyn_object(Arc::clone(self)))
    }

    fn render(self: &Arc<Self>, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.what {
            What::Vault(_) => {
                self.trip();
                f.write_str(&self.error.0)
            }
            What::Error { message, .. } => f.write_str(message),
        }
    }
}

impl Held {
    /// Fails the render that read this value.
    fn trip(&self) {
        if let Some(reader) = self.reader.upgrade() {
            reader.fail(self.error.clone());
        }
    }
}

impl Context {
    fn hold(&self, what: What, error: TemplateError, reader: Weak<Context>) -> minijinja::Value {
        let value = Arc::new(Held {
            what,
            error,
            taken: AtomicBool::new(false),
            reader,
        });
        self.held
            .lock()
            .expect("template held values")
            .push(Arc::clone(&value));
        self.failed.store(true, Ordering::Relaxed);
        minijinja::Value::from_dyn_object(value)
    }

    /// The value a read of an undecryptable `!vault` gives, its failure left pending. One read
    /// through `hostvars` is pending in the render that reads `hostvars`, unless a template of
    /// that host is what reads it.
    pub(super) fn undecryptable(
        self: &Arc<Self>,
        ciphertext: String,
        error: TemplateError,
    ) -> minijinja::Value {
        if self
            .resolving
            .lock()
            .expect("template resolving")
            .is_empty()
            && let Some(outer) = self.outer.upgrade()
        {
            return outer.undecryptable(ciphertext, error);
        }
        VAULT_HELD.store(true, Ordering::Relaxed);
        self.hold(What::Vault(ciphertext), error, Arc::downgrade(self))
    }

    /// The marker of a captured error, when the code being rendered reads markers (see
    /// `vm::route_calls`); `None` otherwise, and the error is raised where it happened.
    pub(in crate::template) fn captured(
        &self,
        class: &'static str,
        message: String,
        error: TemplateError,
    ) -> Option<minijinja::Value> {
        self.capturing
            .load(Ordering::Relaxed)
            .then(|| self.hold(What::Error { class, message }, error, Weak::new()))
    }

    /// The failure of the first held value that nothing took.
    pub(super) fn untaken(&self) -> Option<TemplateError> {
        let first = std::mem::take(&mut *self.held.lock().expect("template held values"))
            .into_iter()
            .find(|v| !v.taken.load(Ordering::Relaxed))?;
        if let What::Vault(ciphertext) = &first.what {
            *self.unopened.lock().expect("template unopened") = Some(ciphertext.clone());
        }
        Some(first.error.clone())
    }
}

/// Whether a value of this run can be an undecryptable `!vault`.
pub(in crate::template) fn any_vault_held() -> bool {
    VAULT_HELD.load(Ordering::Relaxed)
}

/// `value` when it is an undecryptable `!vault`, with its ciphertext.
fn vault(value: &minijinja::Value) -> Option<(&Held, &str)> {
    if !any_vault_held() {
        return None;
    }
    let held = value.downcast_object_ref::<Held>()?;
    match &held.what {
        What::Vault(ciphertext) => Some((held, ciphertext)),
        What::Error { .. } => None,
    }
}

/// The ciphertext of `value` when it is an undecryptable `!vault`, which the caller then takes.
pub(in crate::template) fn take(value: &minijinja::Value) -> Option<String> {
    let (held, ciphertext) = vault(value)?;
    held.taken.store(true, Ordering::Relaxed);
    Some(ciphertext.to_string())
}

/// Whether `value` is an undecryptable `!vault`, left pending.
pub(in crate::template) fn is_vault(value: &minijinja::Value) -> bool {
    vault(value).is_some()
}

/// Fails the render with the first undecryptable `!vault` among `values`, taken or not.
pub(in crate::template) fn trip(values: &[minijinja::Value]) {
    if let Some((held, _)) = values.iter().find_map(vault) {
        held.trip();
    }
}

/// Why `value` has no text when it is an undecryptable `!vault`, which fails its reader.
pub(in crate::template) fn unreadable(value: &minijinja::Value) -> Option<String> {
    let (held, _) = vault(value)?;
    held.trip();
    Some(held.error.0.clone())
}

/// Takes the undecryptable values `value` is or holds in a list or a mapping a template wrote:
/// its reader looks at none of them. Variables' own containers read a member only when asked.
pub(in crate::template) fn set_aside(value: &minijinja::Value) {
    if !any_vault_held() || take(value).is_some() {
        return;
    }
    if let Some(items) = value.downcast_object_ref::<Vec<minijinja::Value>>() {
        items.iter().for_each(set_aside);
    } else if let Some(map) =
        value.downcast_object_ref::<indexmap::IndexMap<minijinja::Value, minijinja::Value>>()
    {
        map.values().for_each(set_aside);
    }
}

/// Takes the undecryptable values of `parent`, a list, a tuple or a mapping the template wrote, when
/// `read`, the item read from it, is not one: nothing can reach the others any more. What a name
/// still holds (`{% set %}`) keeps its failure pending, since another use of it may have to fail.
///
/// `parent` is an argument of the call that reads the item, so the call's own list holds it too.
pub(in crate::template) fn picked(parent: &minijinja::Value, read: &minijinja::Value) {
    if any_vault_held() && !is_vault(read) {
        drop_unread(parent, 2);
    }
}

/// Takes the undecryptable values under `value`, which `holders` places hold when no name does.
fn drop_unread(value: &minijinja::Value, holders: usize) {
    // One more than `holders`: the handle counted from.
    if let Some(held) = value.downcast_object::<Held>() {
        // The render keeps a handle of each of these, to fail with it at its end.
        if matches!(held.what, What::Vault(_)) && Arc::strong_count(&held) == holders + 2 {
            held.taken.store(true, Ordering::Relaxed);
        }
    } else if let Some(items) = value.downcast_object::<Vec<minijinja::Value>>() {
        if Arc::strong_count(&items) == holders + 1 {
            items.iter().for_each(|v| drop_unread(v, 1));
        }
    } else if let Some(items) = value.downcast_object::<minijinja::value::Tuple>() {
        if Arc::strong_count(&items) == holders + 1 {
            items.iter().for_each(|v| drop_unread(v, 1));
        }
    } else if let Some(map) =
        value.downcast_object::<indexmap::IndexMap<minijinja::Value, minijinja::Value>>()
        && Arc::strong_count(&map) == holders + 1
    {
        map.values().for_each(|v| drop_unread(v, 1));
    }
}

/// The class and message of `value` when it is a captured error, which the caller then takes.
pub(in crate::template) fn take_error(value: &minijinja::Value) -> Option<(&'static str, String)> {
    let held = value.downcast_object_ref::<Held>()?;
    let What::Error { class, message } = &held.what else {
        return None;
    };
    held.taken.store(true, Ordering::Relaxed);
    Some((class, message.clone()))
}

/// The class ansible-core raises a plugin's failure as.
pub(in crate::template) const PLUGIN_FAILED: &str = "AnsibleTemplatePluginRuntimeError";

/// `err`, raised where it happened, or the marker that carries it when the code being rendered
/// reads markers. A plugin's failure is captured as `AnsibleTemplatePluginRuntimeError`, with its
/// message; an undefined read stays one.
pub(in crate::template) fn capture(
    state: &minijinja::State,
    class: &'static str,
    err: minijinja::Error,
) -> Result<minijinja::Value, minijinja::Error> {
    if err.kind() == minijinja::ErrorKind::UndefinedError {
        return Err(err);
    }
    let Some(root) = state.lookup(crate::template::CONTEXT_KEY) else {
        return Err(err);
    };
    let Some(ctx) = root.downcast_object_ref::<Context>() else {
        return Err(err);
    };
    if !ctx.capturing.load(Ordering::Relaxed) {
        return Err(err);
    }
    let message = crate::template::bridged::said(&err)
        .or(err.detail())
        .unwrap_or_default()
        .to_string();
    let message = message
        .strip_prefix("Error rendering template: ")
        .map_or(message.clone(), str::to_string);
    let error = crate::template::convert_error(err);
    Ok(ctx.captured(class, message, error).unwrap_or_default())
}

/// What the capturing global does: the code being rendered reads markers.
pub(in crate::template) fn start_capturing(state: &minijinja::State) {
    if let Some(root) = state.lookup(crate::template::CONTEXT_KEY)
        && let Some(ctx) = root.downcast_object_ref::<Context>()
    {
        ctx.capturing.store(true, Ordering::Relaxed);
    }
}
