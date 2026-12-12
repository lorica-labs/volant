// SPDX-License-Identifier: GPL-3.0-or-later
//! Values that stand for a failure the render has not raised yet.
//!
//! ansible-core keeps a `!vault` value encrypted until something reads its text, so `unvault`
//! with a secret of its own still opens one the run cannot, and every other use fails. It also
//! turns the error of a plugin, or of a variable's template, into a marker that travels through
//! the expression: `ansible._protomatter.dump_object` and `true_type` read it, anything else
//! fails with it. Here both are a [`Held`] value whose failure stays pending: the render fails
//! with it at its end, unless the one use that reads it took it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use minijinja::value::{Object, ObjectRepr};

use super::Context;
use crate::template::TemplateError;

#[derive(Debug)]
enum What {
    /// The ciphertext of an undecryptable `!vault`, for `unvault`.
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
}

impl Object for Held {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn render(self: &Arc<Self>, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.what {
            What::Vault(ciphertext) => f.write_str(ciphertext),
            What::Error { message, .. } => f.write_str(message),
        }
    }
}

impl Context {
    fn hold(&self, what: What, error: TemplateError) -> minijinja::Value {
        let value = Arc::new(Held {
            what,
            error,
            taken: AtomicBool::new(false),
        });
        self.held
            .lock()
            .expect("template held values")
            .push(Arc::clone(&value));
        self.failed.store(true, Ordering::Relaxed);
        minijinja::Value::from_dyn_object(value)
    }

    /// The value a read of an undecryptable `!vault` gives, its failure left pending.
    pub(super) fn undecryptable(
        &self,
        ciphertext: String,
        error: TemplateError,
    ) -> minijinja::Value {
        self.hold(What::Vault(ciphertext), error)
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
            .then(|| self.hold(What::Error { class, message }, error))
    }

    /// The failure of the first held value that nothing took.
    pub(super) fn untaken(&self) -> Option<TemplateError> {
        std::mem::take(&mut *self.held.lock().expect("template held values"))
            .into_iter()
            .find(|v| !v.taken.load(Ordering::Relaxed))
            .map(|v| v.error.clone())
    }
}

/// The ciphertext of `value` when it is an undecryptable `!vault`, which `unvault` then takes.
pub(in crate::template) fn take(value: &minijinja::Value) -> Option<String> {
    let held = value.downcast_object_ref::<Held>()?;
    let What::Vault(ciphertext) = &held.what else {
        return None;
    };
    held.taken.store(true, Ordering::Relaxed);
    Some(ciphertext.clone())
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
