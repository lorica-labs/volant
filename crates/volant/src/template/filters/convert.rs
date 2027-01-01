// SPDX-License-Identifier: GPL-3.0-or-later
//! The filters that turn a value into a boolean, a float or one of two choices.

use minijinja::value::{Kwargs, Rest};
use minijinja::{Error, Value};

use super::super::{env, file::overrides::py_repr, truthy};
use super::{invalid, json};

/// The `bool` filter's own set of spellings, which is **not** PyYAML's (see
/// [`crate::yaml::PYYAML_TRUE`]): it lower-cases the string and compares it against
/// `yes`, `on`, `1` and `true` only. Measured against ansible-core 2.19.12: `'yEs' | bool` is
/// true while `'y' | bool` and `'t' | bool` are false, and surrounding space is not stripped,
/// so a padded spelling is false too. Numbers are true only at exactly one (`1`, `1.00`), and
/// everything else, a non-empty list included, is false. `none | bool` is `false` too: measured
/// against ansible-core 2.19.12, `to_bool` coerces `None` to `False` (with a deprecation warning
/// that a future release will stop doing this), not the unchanged argument a stricter reading of
/// `to_bool`'s source would predict.
///
/// A value that spells neither answer is coerced too, and ansible-core 2.19.12 warns about it.
pub(super) fn to_bool(value: Value) -> bool {
    let plain = json(&value);
    let held = match &plain {
        crate::value::Value::Bool(b) => return *b,
        crate::value::Value::Number(n) => match n.as_i64() {
            Some(n @ (0 | 1)) => return n == 1,
            _ => n.as_f64() == Some(1.0),
        },
        crate::value::Value::String(s) => match s.to_lowercase().as_str() {
            "yes" | "on" | "1" | "true" => return true,
            "no" | "off" | "0" | "false" => return false,
            _ => false,
        },
        _ => false,
    };
    let shown = match &plain {
        crate::value::Value::Null => "None".to_string(),
        crate::value::Value::String(s) => py_repr(s),
        _ => env::container_repr(&value).unwrap_or_else(|| value.to_string()),
    };
    crate::playbook::deprecate_once(&format!(
        "The `bool` filter coerced invalid value {shown} ({}) to {}. This feature will be removed from ansible-core version 2.23.",
        env::type_name(&plain),
        if held { "True" } else { "False" },
    ));
    held
}

/// `float(default=0.0)`, Jinja2's `do_float`: Python's `float()` of the value, or `default`
/// as it was given when Python refuses the value.
pub(super) fn to_float(value: Value, args: Rest<Value>, kwargs: Kwargs) -> Result<Value, Error> {
    // A `none` given by name is a default like any other.
    let named = if kwargs.has("default") {
        Some(kwargs.get::<Value>("default")?)
    } else {
        None
    };
    kwargs.assert_all_used()?;
    let default = match (args.first(), named) {
        (Some(_), Some(_)) => {
            return Err(invalid(
                "do_float() got multiple values for argument 'default'",
            ));
        }
        (Some(given), None) => given.clone(),
        (None, Some(given)) => given,
        (None, None) => Value::from(0.0),
    };
    if args.len() > 1 {
        return Err(invalid(format!(
            "do_float() takes from 1 to 2 positional arguments but {} were given",
            args.len() + 1
        )));
    }
    let read = match json(&value) {
        crate::value::Value::Number(n) => n.as_f64(),
        crate::value::Value::Bool(b) => Some(if b { 1.0 } else { 0.0 }),
        crate::value::Value::String(s) => python_float(&s),
        _ => None,
    };
    Ok(read.map_or(default, Value::from))
}

/// Python's `float()` of a text: blanks around it, and `_` between two digits, are allowed.
fn python_float(text: &str) -> Option<f64> {
    let text = text.trim();
    let chars: Vec<char> = text.chars().collect();
    let mut plain = String::with_capacity(text.len());
    for (at, c) in chars.iter().enumerate() {
        if *c == '_' {
            let between = at > 0
                && chars[at - 1].is_ascii_digit()
                && chars.get(at + 1).is_some_and(char::is_ascii_digit);
            if !between {
                return None;
            }
            continue;
        }
        plain.push(*c);
    }
    plain.parse::<f64>().ok()
}

pub(super) fn mandatory(value: Value, msg: Option<String>) -> Result<Value, Error> {
    if value.is_undefined() {
        // The name of the variable that was not found, when it was a variable: measured on
        // ansible-core 2.19.12, `hey | mandatory` says `Mandatory variable 'hey' not defined.`
        let name =
            super::super::context::take_missing().map_or_else(String::new, |n| format!("'{n}' "));
        return Err(invalid(msg.unwrap_or_else(|| {
            format!("Mandatory variable {name}not defined.")
        })));
    }
    Ok(value)
}

pub(super) fn ternary(
    value: Value,
    true_val: Value,
    false_val: Value,
    none_val: Option<Value>,
) -> Value {
    if value.is_none()
        && let Some(none_val) = none_val
    {
        return none_val;
    }
    let (chosen, other) = if truthy(&json(&value)) {
        (true_val, false_val)
    } else {
        (false_val, true_val)
    };
    super::super::context::set_aside(&other);
    chosen
}
