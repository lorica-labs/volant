// SPDX-License-Identifier: GPL-3.0-or-later
//! `omit` while an expression runs: ansible-core's `_OmitType` sentinel, which prints as
//! `<<Omit>>` inside the expression (`'a' ~ omit`, `join`, `string`) and as nothing when it is a
//! whole part of the text (`x{{ omit }}y`). Once the value leaves the engine it is the placeholder
//! string when it stands alone, and it is dropped from every list and mapping that holds it.

use std::sync::Arc;

use minijinja::Value;
use minijinja::value::{Object, ObjectRepr, ValueKind};

#[derive(Debug)]
struct Omit;

impl Object for Omit {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn render(self: &Arc<Self>, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<<Omit>>")
    }
}

/// The sentinel, as the engine reads the placeholder string.
pub(super) fn value() -> Value {
    Value::from_object(Omit)
}

pub(super) fn is(value: &Value) -> bool {
    value.downcast_object_ref::<Omit>().is_some()
}

/// Whether `value` is the sentinel or holds it in one of its lists or mappings.
pub(super) fn holds(value: &Value) -> bool {
    match value.kind() {
        ValueKind::Seq | ValueKind::Iterable => {
            value.try_iter().is_ok_and(|mut it| it.any(|x| holds(&x)))
        }
        ValueKind::Map => value
            .try_iter()
            .is_ok_and(|mut keys| keys.any(|k| value.get_item(&k).is_ok_and(|x| holds(&x)))),
        _ => is(value),
    }
}
