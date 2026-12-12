// SPDX-License-Identifier: GPL-3.0-or-later
//! Jinja2 builtins whose edge cases follow Python's own types, where minijinja's differ:
//! `list`, `zip`, `pprint`, `sum`, `indent` and the `in` and `sequence` tests.

use minijinja::value::{Kwargs, Rest, Tuple, ValueKind};
use minijinja::{Error, State, Value};

use super::super::pymethods::type_of;
use super::invalid;

/// Python's refusal to iterate a scalar: `'int' object is not iterable`.
fn not_iterable(value: &Value) -> Option<Error> {
    matches!(
        value.kind(),
        ValueKind::None | ValueKind::Bool | ValueKind::Number
    )
    .then(|| invalid(format!("'{}' object is not iterable", type_of(value))))
}

/// `list`: a scalar is no iterable, where minijinja makes `none` an empty list.
pub(super) fn list(state: &State, value: Value) -> Result<Value, Error> {
    if let Some(refused) = not_iterable(&value) {
        return Err(refused);
    }
    minijinja::filters::list(state, value)
}

/// `zip(*others, strict=False)`: Python's `zip`, whose items are tuples.
pub(super) fn zip(value: Value, others: Rest<Value>, kwargs: Kwargs) -> Result<Value, Error> {
    let strict = kwargs.get::<Option<bool>>("strict")?.unwrap_or(false);
    kwargs.assert_all_used()?;
    let mut columns = Vec::new();
    for given in std::iter::once(&value).chain(others.iter()) {
        if let Some(refused) = not_iterable(given) {
            return Err(refused);
        }
        columns.push(given.try_iter()?.collect::<Vec<_>>());
    }
    let shortest = columns.iter().map(Vec::len).min().unwrap_or(0);
    if strict && let Some(first) = columns.first() {
        for (at, column) in columns.iter().enumerate().skip(1) {
            let side = match column.len().cmp(&first.len()) {
                std::cmp::Ordering::Less => "shorter",
                std::cmp::Ordering::Greater => "longer",
                std::cmp::Ordering::Equal => continue,
            };
            let earlier = if at == 1 {
                "argument 1".to_string()
            } else {
                format!("arguments 1-{at}")
            };
            return Err(invalid(format!(
                "zip() argument {} is {side} than {earlier}",
                at + 1
            )));
        }
    }
    Ok(Value::from(
        (0..shortest)
            .map(|row| {
                Value::from(Tuple::from(
                    columns.iter().map(|c| c[row].clone()).collect::<Vec<_>>(),
                ))
            })
            .collect::<Vec<_>>(),
    ))
}

/// `pprint`: Python's `repr` on one line. ansible-core's lazy containers are no `list` or `dict`
/// to `pprint`, so it never wraps them nor sorts their keys.
pub(super) fn pprint(value: &Value) -> String {
    super::super::pymethods::format::repr(value)
}

/// `sum(attribute=None, start=0)`: Python's `sum`, which adds with `+`, so lists join.
pub(super) fn sum(values: Value, kwargs: Kwargs) -> Result<Value, Error> {
    let attribute = kwargs.get::<Option<String>>("attribute")?;
    let start = kwargs
        .get::<Option<Value>>("start")?
        .unwrap_or(Value::from(0));
    kwargs.assert_all_used()?;
    if start.kind() == ValueKind::String {
        return Err(invalid(
            "sum() can't sum strings [use ''.join(seq) instead]",
        ));
    }
    if let Some(refused) = not_iterable(&values) {
        return Err(refused);
    }
    let mut total = start;
    for item in values.try_iter()? {
        let item = match &attribute {
            Some(path) => super::jinja::attribute_of(&item, path),
            None => item,
        };
        if item.is_undefined() {
            continue;
        }
        total = add(&total, &item)?;
    }
    Ok(total)
}

/// `left + right` as Python adds two numbers or two lists.
fn add(left: &Value, right: &Value) -> Result<Value, Error> {
    let number = |v: &Value| matches!(v.kind(), ValueKind::Number | ValueKind::Bool);
    let list = |v: &Value| v.kind() == ValueKind::Seq && !v.is_tuple();
    if number(left) && number(right) {
        let as_number = |v: &Value| {
            if v.kind() == ValueKind::Bool {
                Value::from(i64::from(v.is_true()))
            } else {
                v.clone()
            }
        };
        return sum_two(&as_number(left), &as_number(right));
    }
    if list(left) && list(right) {
        let joined: Vec<Value> = left.try_iter()?.chain(right.try_iter()?).collect();
        super::super::pymethods::limits::check_items(joined.len() as u128)?;
        return Ok(Value::from(joined));
    }
    // ansible-core's lazy list answers a number on its left with `NotImplemented`, which its
    // own `__radd__` then tries to iterate.
    if number(left) && list(right) {
        return Err(invalid("'NotImplementedType' object is not iterable"));
    }
    Err(invalid(format!(
        "unsupported operand type(s) for +: '{}' and '{}'",
        type_of(left),
        type_of(right)
    )))
}

/// Two numbers added: integers exactly, anything else as floats.
fn sum_two(left: &Value, right: &Value) -> Result<Value, Error> {
    if let (Ok(a), Ok(b)) = (i128::try_from(left.clone()), i128::try_from(right.clone()))
        && left.is_integer()
        && right.is_integer()
        && let Some(n) = a.checked_add(b)
    {
        return Ok(Value::from(n));
    }
    let a = f64::try_from(left.clone())?;
    let b = f64::try_from(right.clone())?;
    Ok(Value::from(a + b))
}

/// `indent(width=4, first=False, blank=False)`, Jinja2's `do_indent`: a text `width` is the
/// prefix itself, anything else repeats a blank as Python's `' ' * width` does.
pub(super) fn indent(value: Value, args: Rest<Value>, kwargs: Kwargs) -> Result<Value, Error> {
    let mut slots: [Option<Value>; 3] = [None, None, None];
    if args.len() > 3 {
        return Err(invalid(format!(
            "do_indent() takes from 1 to 4 positional arguments but {} were given",
            args.len() + 1
        )));
    }
    for (slot, given) in slots.iter_mut().zip(args.iter()) {
        *slot = Some(given.clone());
    }
    for (slot, name) in slots.iter_mut().zip(["width", "first", "blank"]) {
        if let Some(named) = kwargs.get::<Option<Value>>(name)? {
            if slot.is_some() {
                return Err(invalid(format!(
                    "do_indent() got multiple values for argument '{name}'"
                )));
            }
            *slot = Some(named);
        }
    }
    kwargs.assert_all_used()?;
    let [width, first, blank] = slots;
    let prefix = match width {
        None => "    ".to_string(),
        Some(w) if w.kind() == ValueKind::String => w.as_str().unwrap_or_default().to_string(),
        Some(w) if w.kind() == ValueKind::Bool => " ".repeat(usize::from(w.is_true())),
        Some(w) if w.is_integer() => {
            let n = i128::try_from(w).unwrap_or(0);
            let n = usize::try_from(n.max(0)).unwrap_or(usize::MAX);
            super::super::pymethods::limits::check(n as u128)?;
            " ".repeat(n)
        }
        Some(w) => {
            return Err(invalid(format!(
                "can't multiply sequence by non-int of type '{}'",
                type_of(&w)
            )));
        }
    };
    let Some(text) = value.as_str() else {
        return Err(invalid(format!(
            "unsupported operand type(s) for +=: '{}' and 'str'",
            type_of(&value)
        )));
    };
    let lines = text.matches('\n').count() as u128 + 1;
    super::super::pymethods::limits::check(text.len() as u128 + lines * prefix.len() as u128)?;
    // `s += "\n"` then `splitlines()`, which drops that newline and keeps a last empty line.
    let ended = format!("{text}\n");
    let lines = python_lines(&ended);
    let mut out = if blank.as_ref().is_some_and(Value::is_true) {
        lines.join(&format!("\n{prefix}"))
    } else {
        let mut rest = lines.iter();
        let mut out = rest.next().map(ToString::to_string).unwrap_or_default();
        for line in rest {
            out.push('\n');
            if !line.is_empty() {
                out.push_str(&prefix);
            }
            out.push_str(line);
        }
        out
    };
    if first.as_ref().is_some_and(Value::is_true) {
        out.insert_str(0, &prefix);
    }
    Ok(Value::from(out))
}

/// Python's `str.splitlines()` without the line ends.
fn python_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if !matches!(
            c,
            '\n' | '\r'
                | '\u{b}'
                | '\u{c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        ) {
            continue;
        }
        lines.push(&text[start..at]);
        start = at + c.len_utf8();
        if c == '\r' && chars.peek().is_some_and(|(_, n)| *n == '\n') {
            chars.next();
            start += 1;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// The `in` test: Python's `in`, which refuses a scalar on its right.
pub(super) fn is_in(state: &State, value: &Value, other: &Value) -> Result<bool, Error> {
    if !other.is_undefined()
        && let Some(_) = not_iterable(other)
    {
        return Err(invalid(format!(
            "argument of type '{}' is not iterable",
            type_of(other)
        )));
    }
    minijinja::tests::is_in(state, value, other)
}

/// The `sequence` test, Jinja2's: anything with a length and items, so a text and a mapping too.
pub(super) fn is_sequence(value: &Value) -> bool {
    value.is_undefined()
        || matches!(
            value.kind(),
            ValueKind::Seq | ValueKind::String | ValueKind::Map | ValueKind::Bytes
        )
}
