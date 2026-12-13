// SPDX-License-Identifier: GPL-3.0-or-later
//! The filters that read an attribute of each item, failing as Jinja2's strict undefined does in
//! ansible-core 2.19.12 when an item lacks it.

use std::borrow::Cow;

use minijinja::value::{Rest, ValueKind, ValueOrKwargs};
use minijinja::{Error, ErrorKind, State, Value};

use super::{py_type, undefined_saying};

/// `selectattr`: an item without `attr` fails the filter unless the test asks whether it is
/// defined, as the reference's `object of type 'dict' has no attribute 'k'`.
pub(in crate::template) fn selectattr(
    state: &mut State,
    value: Value,
    attr: Cow<'_, str>,
    test: Option<Cow<'_, str>>,
    args: Rest<ValueOrKwargs>,
) -> Result<Vec<Value>, Error> {
    every_item_has(&mut *state, &value, &attr, test.as_deref())?;
    minijinja::filters::selectattr(state, value, attr, test, args)
}

/// `rejectattr`, failing as [`selectattr`] does.
pub(in crate::template) fn rejectattr(
    state: &mut State,
    value: Value,
    attr: Cow<'_, str>,
    test: Option<Cow<'_, str>>,
    args: Rest<ValueOrKwargs>,
) -> Result<Vec<Value>, Error> {
    every_item_has(&mut *state, &value, &attr, test.as_deref())?;
    minijinja::filters::rejectattr(state, value, attr, test, args)
}

/// `attr`: Jinja2's reads an attribute and never an item, so a mapping has none of its keys
/// there: `{'a': 1} | attr('a')` is undefined. A method's name reads the method, which a call
/// then runs: `('x' | attr('upper'))()` is `X`.
pub(in crate::template) fn attr(value: &Value, name: &Value) -> Result<Value, Error> {
    let method = || crate::template::pymethods::bound::method(value, name.as_str()?);
    if value.kind() == ValueKind::Map {
        return Ok(method().unwrap_or_else(|| {
            undefined_saying(format!(
                "object of type '{}' has no attribute '{name}'",
                py_type(value)
            ))
        }));
    }
    let found = minijinja::filters::attr(value, name)?;
    Ok(if found.is_undefined() {
        method().unwrap_or(found)
    } else {
        found
    })
}

fn every_item_has(
    state: &mut State,
    value: &Value,
    attr: &str,
    test: Option<&str>,
) -> Result<(), Error> {
    // A test nobody ships fails first, as the reference looks the test up before any item.
    if let Some(t) = test
        && state
            .perform_test(t, &[Value::from(())])
            .is_err_and(|e| e.kind() == ErrorKind::UnknownTest)
    {
        return Ok(());
    }
    let test = test.map(|t| t.rsplit('.').next().unwrap_or(t));
    if matches!(test, Some("defined" | "undefined")) {
        return Ok(());
    }
    let Ok(items) = value.try_iter() else {
        return Ok(());
    };
    for item in items {
        let mut at = item;
        for part in attr.split('.') {
            // Jinja2's sandbox refuses a dunder before anything reads it.
            if part.starts_with("__") {
                let class = match py_type(&at) {
                    "dict" => "_AnsibleLazyTemplateDict",
                    "list" => "_AnsibleLazyTemplateList",
                    other => other,
                };
                return Err(Error::new(
                    ErrorKind::InvalidOperation,
                    format!("access to attribute '{part}' of '{class}' object is unsafe."),
                ));
            }
            let next = match part.parse::<usize>() {
                Ok(index) => at.get_item(&Value::from(index)),
                Err(_) => at.get_attr(part),
            }
            .unwrap_or_default();
            if next.is_undefined() {
                undefined_saying(format!(
                    "object of type '{}' has no attribute '{part}'",
                    py_type(&at)
                ));
                return Err(Error::from(ErrorKind::UndefinedError));
            }
            at = next;
        }
    }
    Ok(())
}
