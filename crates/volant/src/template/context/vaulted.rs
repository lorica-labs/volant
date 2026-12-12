// SPDX-License-Identifier: GPL-3.0-or-later
//! A `!vault` value the run's secrets cannot open, as a read of it hands it to the template.
//!
//! ansible-core keeps such a value encrypted until something reads its text, so `unvault` with a
//! secret of its own still opens it, and every other use fails. Here the read gives the template
//! an [`Undecryptable`] and leaves its failure pending: the render fails with it at its end,
//! unless `unvault` took the value.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use minijinja::value::{Object, ObjectRepr};

use super::Context;
use crate::template::TemplateError;

#[derive(Debug)]
pub(in crate::template) struct Undecryptable {
    ciphertext: String,
    error: TemplateError,
    /// Set by `unvault`, the one use that does not need the run's secrets.
    taken: AtomicBool,
}

impl Object for Undecryptable {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn render(self: &Arc<Self>, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.ciphertext)
    }
}

impl Context {
    /// The value a read of an undecryptable `!vault` gives, its failure left pending.
    pub(super) fn undecryptable(
        &self,
        ciphertext: String,
        error: TemplateError,
    ) -> minijinja::Value {
        let value = Arc::new(Undecryptable {
            ciphertext,
            error,
            taken: AtomicBool::new(false),
        });
        self.vaults
            .lock()
            .expect("template vaults")
            .push(Arc::clone(&value));
        self.failed.store(true, Ordering::Relaxed);
        minijinja::Value::from_dyn_object(value)
    }

    /// The failure of the first undecryptable value read and not taken by `unvault`.
    pub(super) fn untaken_vault(&self) -> Option<TemplateError> {
        std::mem::take(&mut *self.vaults.lock().expect("template vaults"))
            .into_iter()
            .find(|v| !v.taken.load(Ordering::Relaxed))
            .map(|v| v.error.clone())
    }
}

/// The ciphertext of `value` when it is an undecryptable `!vault`, which `unvault` then takes.
pub(in crate::template) fn take(value: &minijinja::Value) -> Option<String> {
    let vault = value.downcast_object_ref::<Undecryptable>()?;
    vault.taken.store(true, Ordering::Relaxed);
    Some(vault.ciphertext.clone())
}
