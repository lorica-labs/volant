// SPDX-License-Identifier: GPL-3.0-or-later
//! A method read as a value, without calling it: `'x' | attr('upper')`, which Jinja2 reads as
//! Python's bound method. Calling the value calls the method.

use std::fmt;
use std::sync::Arc;

use minijinja::value::{Object, ObjectRepr, ValueKind};
use minijinja::{Error, State, Value};

const DICT: [&str; 11] = [
    "clear",
    "copy",
    "fromkeys",
    "get",
    "items",
    "keys",
    "pop",
    "popitem",
    "setdefault",
    "update",
    "values",
];
const LIST: [&str; 11] = [
    "append", "clear", "copy", "count", "extend", "index", "insert", "pop", "remove", "reverse",
    "sort",
];
const INT: [&str; 7] = [
    "as_integer_ratio",
    "bit_count",
    "bit_length",
    "conjugate",
    "from_bytes",
    "is_integer",
    "to_bytes",
];
const FLOAT: [&str; 5] = [
    "as_integer_ratio",
    "conjugate",
    "fromhex",
    "hex",
    "is_integer",
];

/// `value`'s method `name`, when Python's type of `value` has one by that name.
pub(crate) fn method(value: &Value, name: &str) -> Option<Value> {
    let names: &[&str] = match value.kind() {
        ValueKind::String => &super::STR_METHODS,
        ValueKind::Map => &DICT,
        ValueKind::Seq if value.is_tuple() => &["count", "index"],
        ValueKind::Seq => &LIST,
        ValueKind::Bool => &INT,
        ValueKind::Number if value.is_integer() => &INT,
        ValueKind::Number => &FLOAT,
        _ => return None,
    };
    names.contains(&name).then(|| {
        Value::from_object(Method {
            receiver: value.clone(),
            name: name.to_string(),
        })
    })
}

/// Whether `value` is a method [`method`] read.
pub(crate) fn is(value: &Value) -> bool {
    value.downcast_object_ref::<Method>().is_some()
}

/// The `callable` test: a method [`method`] read, or the `dict` global and its `fromkeys`. A
/// global function such as `lookup` is no Python value here and reads as not callable.
pub(crate) fn callable(value: Value) -> bool {
    value.kind() == ValueKind::Plain
        && crate::template::globals::unstorable(&value)
            .is_some_and(|(k, _)| matches!(k, "type" | "builtin_function_or_method"))
}

#[derive(Debug)]
struct Method {
    receiver: Value,
    name: String,
}

impl Object for Method {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn render(self: &Arc<Self>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "<built-in method {} of {} object>",
            self.name,
            super::type_of(&self.receiver)
        )
    }

    fn call(self: &Arc<Self>, state: &mut State<'_, '_>, args: &[Value]) -> Result<Value, Error> {
        self.receiver.call_method(state, &self.name, args)
    }
}
