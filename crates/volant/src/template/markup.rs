// SPDX-License-Identifier: GPL-3.0-or-later
//! A `Markup` value, which `escape` and `safe` make, kept as a result: ansible-core stores it as
//! its text with a warning at the template that made it.

use std::cell::{Cell, RefCell};

/// What ansible-core 2.19.12 warns when a result holds a `Markup` value.
pub(crate) const MARKUP_STORED: &str =
    "Type 'Markup' is unsupported in variable storage, converting to 'str'.";

thread_local! {
    /// Set when a result made on this thread held a `Markup` value, since the last [`take`].
    static STORED: Cell<bool> = const { Cell::new(false) };
    /// The task arguments whose result held one, since the last [`take_keys`].
    static KEYS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Notes a `Markup` value turned into a result.
pub(super) fn note() {
    STORED.set(true);
}

/// Whether a result held a `Markup` value since the last call.
pub(crate) fn take() -> bool {
    STORED.replace(false)
}

/// Notes that the argument `key` rendered to a result that held a `Markup` value.
pub(super) fn note_key(key: &str) {
    KEYS.with_borrow_mut(|keys| keys.push(key.to_string()));
}

/// The arguments [`note_key`] noted since the last call.
pub(crate) fn take_keys() -> Vec<String> {
    KEYS.take()
}
