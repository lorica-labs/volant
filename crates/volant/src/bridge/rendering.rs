// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the value being rendered was written, sent with a bridged call so that the helper's
//! expression is placed there as the reference's template is.

use std::cell::Cell;

use crate::tags::OriginId;
use crate::value::{Value, json};

thread_local! {
    /// Where the value being rendered on this thread was written: a deprecation a bridged call's
    /// value raises is placed there.
    static RENDERING: Cell<Option<OriginId>> = const { Cell::new(None) };
}

/// Notes where the value now rendered on this thread was written, and gives back the place noted
/// before, to be noted again once it is done.
pub(crate) fn rendering_at(origin: Option<OriginId>) -> Option<OriginId> {
    RENDERING.replace(origin)
}

/// The noted place as the helper reads it, `[path, line, column]`, or null.
pub(super) fn place() -> Value {
    RENDERING
        .get()
        .and_then(crate::tags::origin_place)
        .map_or(Value::Null, |(path, line, col)| {
            json!([crate::python::crossing::path_in(&path), line, col])
        })
}
