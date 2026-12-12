// SPDX-License-Identifier: GPL-3.0-or-later
//! The methods and attributes of Python's `int` and `float`: `(255).to_bytes(2, 'big')`,
//! `(1.5).hex()`, `(5).real`. A `bool` is an `int` here, as in Python.

use minijinja::value::{Tuple, ValueKind};
use minijinja::{Error, State, Value, context};

use super::args::{Call, index, raise, text, type_of};

/// A number as Python holds it: an `int` (a `bool` included) or a `float`.
enum Number {
    Int(i128),
    Float(f64),
}

impl Number {
    fn of(value: &Value) -> Option<Self> {
        match value.kind() {
            ValueKind::Bool => Some(Self::Int(i128::from(value.is_true()))),
            ValueKind::Number if value.is_integer() => {
                i128::try_from(value.clone()).ok().map(Self::Int)
            }
            ValueKind::Number => f64::try_from(value.clone()).ok().map(Self::Float),
            _ => None,
        }
    }

    fn owner(&self) -> &'static str {
        match self {
            Self::Int(_) => "int",
            Self::Float(_) => "float",
        }
    }

    fn value(&self) -> Value {
        match *self {
            Self::Int(n) => Value::from(n),
            Self::Float(f) => Value::from(f),
        }
    }

    #[expect(clippy::cast_precision_loss, reason = "Python's int to float")]
    fn float(&self) -> f64 {
        match *self {
            Self::Int(n) => n as f64,
            Self::Float(f) => f,
        }
    }
}

/// Python's `left + right`, or `left - right` when not `add`, for the values Python's types hold,
/// with its `TypeError` sentence for the pairs it refuses. `None` leaves the pair to minijinja: an
/// undefined value, a big integer, an object of the engine's. A `Markup` operand escapes the plain
/// text it is added to, as `markupsafe` does.
pub(in crate::template) fn plus(
    left: &Value,
    right: &Value,
    add: bool,
) -> Option<Result<Value, String>> {
    let plain = |v: &Value| match v.kind() {
        ValueKind::None | ValueKind::Bool | ValueKind::String | ValueKind::Seq | ValueKind::Map => {
            true
        }
        ValueKind::Number => Number::of(v).is_some(),
        _ => false,
    };
    if !plain(left)
        || !plain(right)
        || crate::template::bigint::is_big(left)
        || crate::template::bigint::is_big(right)
    {
        return None;
    }
    let symbol = if add { '+' } else { '-' };
    let refused = || {
        Some(Err(format!(
            "unsupported operand type(s) for {symbol}: '{}' and '{}'",
            type_of(left),
            type_of(right)
        )))
    };
    if let (Some(a), Some(b)) = (Number::of(left), Number::of(right)) {
        return match (a, b) {
            (Number::Int(a), Number::Int(b)) => {
                let n = if add {
                    a.checked_add(b)
                } else {
                    a.checked_sub(b)
                };
                n.map(|n| Ok(Value::from(n)))
            }
            (a, b) => Some(Ok(Value::from(if add {
                a.float() + b.float()
            } else {
                a.float() - b.float()
            }))),
        };
    }
    if !add {
        return refused();
    }
    let (lk, rk) = (left.kind(), right.kind());
    if lk == ValueKind::String && rk == ValueKind::String {
        let text = |v: &Value, safe: bool| {
            let s = v.as_str().unwrap_or_default();
            if safe {
                s.to_string()
            } else {
                markup_escape(s)
            }
        };
        let safe = left.is_safe() || right.is_safe();
        if !safe {
            return Some(Ok(Value::from(format!("{left}{right}"))));
        }
        let joined = text(left, left.is_safe()) + &text(right, right.is_safe());
        return Some(Ok(Value::from_safe_string(joined)));
    }
    if lk == ValueKind::Seq && rk == ValueKind::Seq && left.is_tuple() == right.is_tuple() {
        let (Ok(l), Ok(r)) = (left.try_iter(), right.try_iter()) else {
            return None;
        };
        let joined: Vec<Value> = l.chain(r).collect();
        if let Err(e) = super::limits::check_items(joined.len() as u128) {
            return Some(Err(e.to_string()));
        }
        return Some(Ok(if left.is_tuple() {
            Value::from(Tuple::from(joined))
        } else {
            Value::from(joined)
        }));
    }
    if matches!(lk, ValueKind::String | ValueKind::Seq) {
        let own = type_of(left);
        return Some(Err(format!(
            "can only concatenate {own} (not \"{}\") to {own}",
            type_of(right)
        )));
    }
    // ansible-core's lazy list answers a number on its left with `NotImplemented`, which its own
    // `__radd__` then tries to iterate.
    if Number::of(left).is_some() && rk == ValueKind::Seq && !right.is_tuple() {
        return Some(Err("'NotImplementedType' object is not iterable".into()));
    }
    refused()
}

/// `markupsafe.escape` of a plain text.
fn markup_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&#34;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// The attribute `name` of a number; `None` when `value` is no number or has no such attribute.
pub(in crate::template) fn attribute(value: &Value, name: &str) -> Option<Value> {
    let number = Number::of(value)?;
    Some(match (name, &number) {
        ("real", _) | ("numerator", Number::Int(_)) => number.value(),
        ("imag", Number::Int(_)) => Value::from(0),
        ("imag", Number::Float(_)) => Value::from(0.0),
        ("denominator", Number::Int(_)) => Value::from(1),
        _ => return None,
    })
}

/// The method `name` of a number; `None` when `value` is no number or has no such method.
pub(super) fn call(value: &Value, name: &str, args: &[Value]) -> Option<Result<Value, Error>> {
    let number = Number::of(value)?;
    let call = Call::of(number.owner(), args);
    Some(match (name, number) {
        ("conjugate", n) => call.none(name).map(|()| n.value()),
        ("is_integer", Number::Int(_)) => call.none(name).map(|()| Value::from(true)),
        ("is_integer", Number::Float(f)) => call
            .none(name)
            .map(|()| Value::from(f.is_finite() && f.fract() == 0.0)),
        ("bit_length", Number::Int(n)) => call
            .none(name)
            .map(|()| Value::from(128 - n.unsigned_abs().leading_zeros())),
        ("bit_count", Number::Int(n)) => call
            .none(name)
            .map(|()| Value::from(n.unsigned_abs().count_ones())),
        ("as_integer_ratio", n) => call.none(name).and_then(|()| ratio(&n)),
        ("to_bytes", Number::Int(n)) => to_bytes(n, &call),
        ("hex", Number::Float(f)) => call.none(name).map(|()| Value::from(float_hex(f))),
        (_, n) => Err(raise(format!(
            "object of type '{}' has no attribute '{name}'",
            n.owner()
        ))),
    })
}

/// The routed `*`. Python repeats a string or a list zero times for a count below one, where
/// minijinja refuses a negative count.
pub(in crate::template) fn mul(state: &State, left: Value, right: Value) -> Result<Value, Error> {
    if let (Some(a), Some(b)) = (Number::of(&left), Number::of(&right)) {
        match (a, b) {
            (Number::Int(a), Number::Int(b)) => {
                if let Some(n) = a.checked_mul(b) {
                    return Ok(Value::from(n));
                }
            }
            (Number::Float(a), Number::Float(b)) => return Ok(Value::from(a * b)),
            #[expect(clippy::cast_precision_loss, reason = "Python's int times float")]
            (Number::Int(n), Number::Float(f)) | (Number::Float(f), Number::Int(n)) => {
                return Ok(Value::from(n as f64 * f));
            }
        }
    }
    let repeated = |v: &Value| matches!(v.kind(), ValueKind::String | ValueKind::Seq);
    let count = |v: &Value| match Number::of(v) {
        Some(Number::Int(n)) => Some(n),
        _ => None,
    };
    for (items, n) in [(&left, &right), (&right, &left)] {
        if repeated(items) && count(n).is_some_and(|n| n <= 0) {
            return Ok(if items.kind() == ValueKind::String {
                Value::from("")
            } else {
                Value::from(Vec::<Value>::new())
            });
        }
    }
    // minijinja's own operator, through an expression of the same environment, which the
    // routing never touches.
    state
        .env()
        .compile_expression("l * r")?
        .eval(context! { l => left, r => right })
}

/// `as_integer_ratio()`: the smallest integers whose quotient is the number exactly.
fn ratio(number: &Number) -> Result<Value, Error> {
    let pair = |n: i128, d: i128| Value::from(Tuple::from(vec![Value::from(n), Value::from(d)]));
    let f = match *number {
        Number::Int(n) => return Ok(pair(n, 1)),
        Number::Float(f) => f,
    };
    if f.is_nan() {
        return Err(raise("cannot convert NaN to integer ratio"));
    }
    if f.is_infinite() {
        return Err(raise("cannot convert Infinity to integer ratio"));
    }
    let (mantissa, exponent) = parts(f);
    if mantissa == 0 {
        return Ok(pair(0, 1));
    }
    let shift = mantissa.trailing_zeros().min(exponent.unsigned_abs());
    let (mantissa, exponent) = (
        mantissa >> shift,
        exponent + i32::try_from(shift).unwrap_or(0),
    );
    let sign = if f < 0.0 { -1 } else { 1 };
    match u32::try_from(exponent) {
        // A float past 2**127 has no ratio an `i128` holds.
        Ok(up) => i128::from(mantissa)
            .checked_shl(up)
            .filter(|n| n >> up == i128::from(mantissa))
            .map(|n| pair(sign * n, 1))
            .ok_or_else(|| raise("cannot convert a float this large to integer ratio")),
        Err(_) => 1i128
            .checked_shl(exponent.unsigned_abs())
            .map(|d| pair(sign * i128::from(mantissa), d))
            .ok_or_else(|| raise("cannot convert a float this small to integer ratio")),
    }
}

/// The finite `f` as `mantissa * 2**exponent`, sign dropped.
fn parts(f: f64) -> (u64, i32) {
    let bits = f.to_bits();
    let raw = i32::try_from((bits >> 52) & 0x7ff).unwrap_or(0);
    let fraction = bits & ((1 << 52) - 1);
    if raw == 0 {
        (fraction, -1074)
    } else {
        (fraction | (1 << 52), raw - 1075)
    }
}

/// `int.to_bytes(length=1, byteorder='big', *, signed=False)`.
fn to_bytes(n: i128, call: &Call<'_>) -> Result<Value, Error> {
    let slots = call.named("to_bytes", &["length", "byteorder", "signed"])?;
    let length = slots[0].map_or(Ok(1), index)?;
    let order = slots[1].map_or(Ok("big"), |v| text(v, "to_bytes() argument 'byteorder'"))?;
    let signed = slots[2].is_some_and(Value::is_true);
    let length =
        usize::try_from(length).map_err(|_| raise("length argument must be non-negative"))?;
    if order != "big" && order != "little" {
        return Err(raise("byteorder must be either 'little' or 'big'"));
    }
    if n < 0 && !signed {
        return Err(raise("can't convert negative int to unsigned"));
    }
    let fits = if length >= 16 {
        true
    } else if signed {
        let half = 1i128 << (length * 8).saturating_sub(1);
        (length > 0 && (-half..half).contains(&n)) || n == 0
    } else {
        n >> (length * 8) == 0
    };
    if !fits {
        return Err(raise("int too big to convert"));
    }
    let fill = if n < 0 { 0xff } else { 0 };
    let mut out: Vec<u8> = n.to_le_bytes().to_vec();
    out.resize(length, fill);
    if order == "big" {
        out.reverse();
    }
    Ok(super::bytes::Bytes::value(out))
}

/// `float.hex()`: `0x1.8000000000000p+0`, `-0x0.0p+0`, `inf`.
fn float_hex(f: f64) -> String {
    if f.is_nan() {
        return "nan".to_string();
    }
    let sign = if f.is_sign_negative() { "-" } else { "" };
    if f.is_infinite() {
        return format!("{sign}inf");
    }
    if f == 0.0 {
        return format!("{sign}0x0.0p+0");
    }
    let bits = f.to_bits();
    let raw = (bits >> 52) & 0x7ff;
    let fraction = bits & ((1 << 52) - 1);
    let (lead, exponent) = if raw == 0 {
        (0, -1022)
    } else {
        (1, i64::try_from(raw).unwrap_or(0) - 1023)
    };
    format!("{sign}0x{lead}.{fraction:013x}p{exponent:+}")
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    #[rstest]
    #[case(1.5, "0x1.8000000000000p+0")]
    #[case(-0.1, "-0x1.999999999999ap-4")]
    #[case(0.0, "0x0.0p+0")]
    #[case(5e-324, "0x0.0000000000001p-1022")]
    #[case(f64::NEG_INFINITY, "-inf")]
    fn float_hex(#[case] f: f64, #[case] want: &str) {
        assert_eq!(super::float_hex(f), want);
    }
}
