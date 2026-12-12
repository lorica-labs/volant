// SPDX-License-Identifier: GPL-3.0-or-later
//! The size a text built by a method may reach.
//!
//! A width, a precision or a count in a template can come from a host (`'a'.ljust(r.stdout)`). Python
//! tries to build the text and stops with a `MemoryError` when the machine cannot. Volant stops
//! earlier, with a task error that names the limit, before it allocates.

use minijinja::Error;

use super::args::raise;

/// The most characters one method may build: 256 MiB of text. Real templates are far below it.
pub(crate) const MAX_CHARS: u128 = 256 * 1024 * 1024;

/// The most items one list may hold: the same 256 MiB, at 16 bytes an item. `l.extend(l)` in a
/// loop doubles a list for as long as it runs. A million in the unit tests, so the test that
/// reaches the limit takes a second and not twenty on a loaded machine.
pub(crate) const MAX_ITEMS: u128 = if cfg!(test) { 1 << 20 } else { MAX_CHARS / 16 };

/// `Ok` when a list of `items` items is within the limit.
pub(crate) fn check_items(items: u128) -> Result<(), Error> {
    if items <= MAX_ITEMS {
        Ok(())
    } else {
        Err(raise(format!(
            "the list would hold {items} items: Volant builds at most {MAX_ITEMS}"
        )))
    }
}

/// `Ok` when a result of `chars` characters is within the limit.
pub(crate) fn check(chars: u128) -> Result<usize, Error> {
    match usize::try_from(chars) {
        Ok(n) if chars <= MAX_CHARS => Ok(n),
        _ => Err(raise(format!(
            "the result would hold {chars} characters: Volant builds at most {MAX_CHARS} (256 MiB)"
        ))),
    }
}

#[cfg(test)]
mod tests;
