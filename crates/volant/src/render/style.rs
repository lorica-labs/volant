// SPDX-License-Identifier: GPL-3.0-or-later
//! The colours of the output, as ansible-core writes them.

use std::fmt;
use std::sync::Mutex;

/// A colour slot, resolved to its SGR code when it is shown: ansible-core's `COLOR_CODES` writes
/// `0;32` for `green`, and `[colors]` in `ansible.cfg` or `ANSIBLE_COLOR_*` can name another one.
/// Shown, it opens the colour; shown with `#`, it closes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Style(usize);

/// ansible-core's default `[colors]`, in the order of the constants below.
const DEFAULTS: [&str; 9] = [
    "0;32", "0;33", "0;31", "1;31", "0;36", "1;35", "1;30", "0;34", "0;36",
];

/// The codes `[colors]` replaced, by slot.
static CODES: Mutex<[Option<String>; DEFAULTS.len()]> =
    Mutex::new([None, None, None, None, None, None, None, None, None]);

pub(super) const OK: Style = Style(0);
pub(super) const CHANGED: Style = Style(1);
pub(super) const FAILED: Style = Style(2);
pub(super) const UNREACHABLE: Style = Style(3);
pub(super) const SKIPPED: Style = Style(4);
pub(super) const WARNING: Style = Style(5);
pub(super) const DEBUG: Style = Style(6);
pub(crate) const VERBOSE: Style = Style(7);
pub(super) const INCLUDED: Style = Style(8);

/// The slot a `[colors]` key names, `error` for `COLOR_ERROR`.
fn slot(key: &str) -> Option<usize> {
    [
        "ok",
        "changed",
        "error",
        "unreachable",
        "skip",
        "warn",
        "debug",
        "verbose",
        "included",
    ]
    .iter()
    .position(|name| *name == key)
}

/// Replaces the colours of the run: `(key, SGR code)` pairs, the keys of `[colors]`. A key this
/// output has no line for is ignored.
pub(crate) fn set_codes(codes: &[(String, String)]) {
    let mut table = CODES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *table = Default::default();
    for (key, code) in codes {
        if let Some(index) = slot(key) {
            table[index] = Some(code.clone());
        }
    }
}

impl fmt::Display for Style {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if f.alternate() {
            return f.write_str("\x1b[0m");
        }
        let table = CODES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        write!(
            f,
            "\x1b[{}m",
            table[self.0].as_deref().unwrap_or(DEFAULTS[self.0])
        )
    }
}
