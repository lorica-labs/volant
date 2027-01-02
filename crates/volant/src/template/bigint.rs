// SPDX-License-Identifier: GPL-3.0-or-later
//! Integers wider than 128 bits, and the two conversions between JSON and template values.
//!
//! A module can return any Python integer: `community.crypto` reports an RSA modulus of 4096
//! bits. `serde_json` keeps such a number as text (the `arbitrary_precision` feature), so a
//! result, a variable or a `to_json` prints every digit. A template value has no number that
//! wide, so one becomes a [`BigInt`] that prints as the same digits and goes back to JSON as a
//! number. Arithmetic on it fails; arithmetic up to 128 bits is native.
//!
//! `Value::from(Serde(..))` cannot read a `serde_json::Number` in this mode: the number
//! serializes as a one-field struct. [`to_template`] and [`to_json`] replace it for every
//! JSON value, and for every template value, that crosses the boundary.

use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;

use minijinja::value::{DynObject, Object, ObjectRepr, Value, ValueKind};

/// An integer outside `i128` and `u128`: its sign and its decimal digits without leading zeros.
#[derive(Debug)]
struct BigInt {
    negative: bool,
    digits: String,
}

impl BigInt {
    /// The size of the number, ignoring its sign, against the digits of another.
    fn magnitude_cmp(&self, digits: &str) -> Ordering {
        self.digits
            .len()
            .cmp(&digits.len())
            .then_with(|| self.digits.as_str().cmp(digits))
    }

    fn order(&self, other: &Self) -> Ordering {
        let by_size = self.magnitude_cmp(&other.digits);
        match (self.negative, other.negative) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => by_size,
            (true, true) => by_size.reverse(),
        }
    }

    fn sign(&self) -> Ordering {
        if self.negative {
            Ordering::Less
        } else {
            Ordering::Greater
        }
    }

    fn number(&self) -> crate::value::Number {
        self.to_string()
            .parse()
            .expect("decimal digits are a JSON number")
    }
}

impl fmt::Display for BigInt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.negative {
            f.write_str("-")?;
        }
        f.write_str(&self.digits)
    }
}

impl Object for BigInt {
    fn repr(self: &Arc<Self>) -> ObjectRepr {
        ObjectRepr::Plain
    }

    fn render(self: &Arc<Self>, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }

    fn custom_cmp(self: &Arc<Self>, other: &DynObject) -> Option<Ordering> {
        Some(self.order(other.downcast_ref::<Self>()?))
    }
}

/// The template value of an integer written in decimal, with an optional sign: native when it
/// fits 128 bits, a [`BigInt`] when it does not. `None` when `text` is not such an integer.
pub(crate) fn integer(text: &str) -> Option<Value> {
    let (negative, body) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if let Ok(n) = text.parse::<i128>() {
        return Some(Value::from(n));
    }
    if let Ok(n) = text.parse::<u128>() {
        return Some(Value::from(n));
    }
    let digits = body.trim_start_matches('0').to_string();
    Some(Value::from_object(BigInt { negative, digits }))
}

/// `<` between a wide integer and another number, as Python orders them, exactly: `None` when
/// neither side is a wide integer or the other side is no number, `Some(None)` against `nan`.
pub(crate) fn order(a: &Value, b: &Value) -> Option<Option<Ordering>> {
    match (
        a.downcast_object_ref::<BigInt>(),
        b.downcast_object_ref::<BigInt>(),
    ) {
        (Some(x), Some(y)) => Some(Some(x.order(y))),
        (Some(x), None) => against(x, b),
        (None, Some(y)) => against(y, a).map(|order| order.map(Ordering::reverse)),
        (None, None) => None,
    }
}

/// A wide integer against a value that is no wide integer. Every native integer and every float
/// below 2^127 in size is smaller in size than it, so its sign decides; a float past that holds
/// no fraction, and `{:.0}` prints its digits exactly.
fn against(big: &BigInt, other: &Value) -> Option<Option<Ordering>> {
    match other.kind() {
        ValueKind::Bool => Some(Some(big.sign())),
        ValueKind::Number if other.is_integer() => Some(Some(big.sign())),
        ValueKind::Number => {
            let f = f64::try_from(other.clone()).ok()?;
            if f.is_nan() {
                return Some(None);
            }
            let same_sign = f.is_sign_negative() == big.negative;
            if !same_sign || f.abs() < 2f64.powi(127) {
                return Some(Some(big.sign()));
            }
            if f.is_infinite() {
                return Some(Some(big.sign().reverse()));
            }
            let size = big.magnitude_cmp(&format!("{:.0}", f.abs()));
            Some(Some(if big.negative { size.reverse() } else { size }))
        }
        _ => None,
    }
}

/// Whether `value` is an integer too wide for a native template number.
pub(crate) fn is_big(value: &Value) -> bool {
    value.downcast_object_ref::<BigInt>().is_some()
}

fn number(n: &crate::value::Number) -> Value {
    if let Some(i) = n.as_i64() {
        return Value::from(i);
    }
    if let Some(u) = n.as_u64() {
        return Value::from(u);
    }
    let text = n.text();
    let text: &str = &text;
    if !text.contains(['.', 'e', 'E'])
        && let Some(value) = integer(text)
    {
        return value;
    }
    Value::from(text.parse::<f64>().unwrap_or(f64::NAN))
}

/// The template value of a JSON value, every integer exact.
pub(crate) fn to_template(value: &crate::value::Value) -> Value {
    use crate::value::Value as Json;
    if let Some(text) = json_non_finite(value) {
        return Value::from(text.parse::<f64>().unwrap_or(f64::NAN));
    }
    if let Some(date) = value.as_str().and_then(super::clock::from_wrapper) {
        return date;
    }
    match value {
        Json::Null => Value::from(()),
        Json::Bool(b) => Value::from(*b),
        Json::Number(n) => number(n),
        // A `!!binary` value is held as base64 in a wrapper, and read as its bytes.
        Json::String(s) if s.as_str() == crate::vars::omit_token() => super::omit::value(),
        Json::String(s) => crate::yaml::binary_text(s)
            .and_then(|data| volant_protocol::encoding::b64_decode(&data).ok())
            .map_or_else(
                || Value::from(s.as_str()),
                super::pymethods::bytes::Bytes::value,
            ),
        Json::Array(items) => items.iter().map(to_template).collect(),
        Json::Object(map) => match crate::template::typed_keys::keys(map) {
            Some(keys) => Value::from_pairs(keys.into_iter().zip(map.values().map(to_template))),
            None => Value::from_pairs(
                map.iter()
                    .map(|(key, item)| (Value::from(key.as_str()), to_template(item))),
            ),
        },
    }
}

/// What to add to an operator's refusal, when the operand it names is an object: the value of an
/// integer wider than 128 bits is one to minijinja, which names no limit.
pub(crate) fn refusal_note(err: &minijinja::Error) -> &'static str {
    let refused = err.kind() == minijinja::ErrorKind::InvalidOperation
        && err
            .detail()
            .is_some_and(|d| d.starts_with("tried to use ") && d.contains("types plain object"));
    if refused {
        " (an integer wider than 128 bits takes part in no arithmetic)"
    } else {
        ""
    }
}

/// A NaN or an infinity, as Python's `json.dumps` writes it. JSON has no such number: see
/// [`non_finite_json`] for how it travels.
fn non_finite(value: &Value) -> Option<&'static str> {
    if value.kind() != ValueKind::Number || value.is_integer() {
        return None;
    }
    let f = f64::try_from(value.clone()).ok()?;
    if f.is_nan() {
        Some("NaN")
    } else if f.is_infinite() {
        Some(if f > 0.0 { "Infinity" } else { "-Infinity" })
    } else {
        None
    }
}

/// A NaN or an infinity as Python's `str` prints it: `nan`, `inf`, `-inf`.
pub(crate) fn python_non_finite(value: &Value) -> Option<&'static str> {
    non_finite(value).map(|text| match text {
        "NaN" => "nan",
        "Infinity" => "inf",
        _ => "-inf",
    })
}

/// The JSON value of a template value, every integer exact, a NaN or an infinity kept as the
/// number Python writes. Built by hand: `serde_json::to_value` reads a number's text again and
/// refuses `NaN`.
pub(crate) fn to_json(value: &Value) -> Result<crate::value::Value, serde_json::Error> {
    use crate::value::Value as Json;
    if let Some(big) = value.downcast_object_ref::<BigInt>() {
        return Ok(Json::Number(big.number()));
    }
    if let Some(text) = non_finite(value) {
        return Ok(non_finite_json(text));
    }
    if let Some(kept) = super::clock::kept(value) {
        return Ok(Json::from(kept));
    }
    if super::omit::is(value) {
        return Ok(Json::String(crate::vars::omit_token().to_string().into()));
    }
    // `omit` inside a list or a mapping takes its place out, at any depth, as the reference
    // finalizes a template's result.
    match value.kind() {
        ValueKind::Seq | ValueKind::Iterable => {
            let mut items = Vec::new();
            if let Ok(iter) = value.try_iter() {
                for item in iter.filter(|item| !super::omit::is(item)) {
                    items.push(to_json(&item)?);
                }
            }
            Ok(Json::from(items))
        }
        ValueKind::Map => {
            let mut map = crate::value::Map::new();
            // A number, a boolean or `None` as a key is held as its text and remembered typed.
            let mut typed = Vec::new();
            if let Ok(keys) = value.try_iter() {
                for key in keys {
                    let item = value.get_item(&key).unwrap_or(Value::UNDEFINED);
                    if super::omit::is(&item) {
                        continue;
                    }
                    let name = match (key.as_str(), crate::template::typed_keys::of_template(&key))
                    {
                        (Some(text), _) => text.to_string(),
                        (None, Some((text, kind))) => {
                            typed.push((text.clone(), kind));
                            text
                        }
                        (None, None) => {
                            return Err(serde::ser::Error::custom("key must be a string"));
                        }
                    };
                    map.insert(name, to_json(&item)?);
                }
            }
            crate::template::typed_keys::remember(&map, &typed);
            Ok(Json::from(map))
        }
        _ => {
            if let Some(why) = super::context::unreadable(value) {
                return Err(serde::ser::Error::custom(why));
            }
            if value.is_safe() {
                super::markup::note();
            }
            crate::value::to_value(value)
        }
    }
}

/// What a NaN or an infinity is held as in a `serde_json::Value`, which has no such number and
/// builds none: a string no playbook writes, after the engine's own `\u{0}volant:` prefix. The
/// writers of JSON text put it back as the bare `NaN`, `Infinity` or `-Infinity` Python's
/// `json.dumps` writes ([`json_text`]), and a read turns it back into the float ([`to_template`]).
const NON_FINITE_PREFIX: &str = "\u{0}volant:float:";

/// `text`, one of `NaN`, `Infinity` and `-Infinity`, as a `serde_json::Value` holds it.
pub(crate) fn non_finite_json(text: &str) -> crate::value::Value {
    crate::value::Value::from(format!("{NON_FINITE_PREFIX}{text}"))
}

/// `NaN`, `Infinity` or `-Infinity` when `value` holds one: see [`non_finite_json`].
pub(crate) fn json_non_finite(value: &crate::value::Value) -> Option<&str> {
    value
        .as_str()?
        .strip_prefix(NON_FINITE_PREFIX)
        .filter(|text| matches!(*text, "NaN" | "Infinity" | "-Infinity"))
}

/// `value` as JSON text, a NaN or an infinity written as the bare word Python's `json.loads`
/// reads.
pub(crate) fn json_text(value: &crate::value::Value) -> String {
    let mut text = value.to_string();
    // A date the YAML loader wrapped is written as the ISO text it holds, as the reference
    // writes a `date`. Once: a longer text may hold the same words.
    if text.contains(" | volant_date }}") {
        text = dates_as_text(value).to_string();
    }
    // serde_json writes the prefix's NUL as `\u0000`.
    if !text.contains(r"\u0000volant:float:") {
        return text;
    }
    ["NaN", "Infinity", "-Infinity"]
        .iter()
        .fold(text, |text, word| {
            text.replace(&format!(r#""\u0000volant:float:{word}""#), word)
        })
}

/// `value` with each date the loader wrapped read as its ISO text.
pub(crate) fn dates_as_text(value: &crate::value::Value) -> crate::value::Value {
    use crate::value::Value as Json;
    match value {
        Json::String(s) => crate::yaml::date_text(s).map_or_else(|| value.clone(), Json::from),
        Json::Array(items) => {
            Json::Array(items.iter().map(dates_as_text).collect::<Vec<_>>().into())
        }
        Json::Object(map) => Json::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), dates_as_text(v)))
                .collect::<crate::value::Map>()
                .into(),
        ),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case("0", "0")]
    #[case(
        "-170141183460469231731687303715884105728",
        "-170141183460469231731687303715884105728"
    )]
    #[case(
        "340282366920938463463374607431768211455",
        "340282366920938463463374607431768211455"
    )]
    #[case(
        "340282366920938463463374607431768211456",
        "340282366920938463463374607431768211456"
    )]
    #[case(
        "-170141183460469231731687303715884105729",
        "-170141183460469231731687303715884105729"
    )]
    #[case("+00000000000000000000000000000000000000000000000000000001", "1")]
    #[case(
        "-00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000001",
        "-1"
    )]
    fn integers_print_every_digit(#[case] text: &str, #[case] printed: &str) {
        assert_eq!(integer(text).expect("an integer").to_string(), printed);
    }

    #[rstest]
    #[case("")]
    #[case("-")]
    #[case("1.5")]
    #[case("1e5")]
    #[case("12a")]
    fn text_that_is_not_an_integer_is_refused(#[case] text: &str) {
        assert!(integer(text).is_none());
    }

    #[rstest]
    #[case("340282366920938463463374607431768211456", true)]
    #[case("340282366920938463463374607431768211455", false)]
    #[case("-170141183460469231731687303715884105729", true)]
    #[case("12345", false)]
    fn only_what_no_native_number_holds_is_big(#[case] text: &str, #[case] big: bool) {
        assert_eq!(is_big(&integer(text).unwrap()), big);
    }

    #[rstest]
    #[case(
        "340282366920938463463374607431768211456",
        "340282366920938463463374607431768211457",
        Ordering::Less
    )]
    #[case(
        "-340282366920938463463374607431768211457",
        "-340282366920938463463374607431768211456",
        Ordering::Less
    )]
    #[case(
        "-340282366920938463463374607431768211457",
        "340282366920938463463374607431768211457",
        Ordering::Less
    )]
    #[case(
        "340282366920938463463374607431768211457",
        "-340282366920938463463374607431768211457",
        Ordering::Greater
    )]
    #[case(
        "1000000000000000000000000000000000000000",
        "999999999999999999999999999999999999999999",
        Ordering::Less
    )]
    #[case(
        "340282366920938463463374607431768211456",
        "340282366920938463463374607431768211456",
        Ordering::Equal
    )]
    fn big_integers_compare_as_numbers(#[case] a: &str, #[case] b: &str, #[case] order: Ordering) {
        let (a, b) = (integer(a).unwrap(), integer(b).unwrap());
        assert_eq!(a.partial_cmp(&b), Some(order));
        assert_eq!(a == b, order == Ordering::Equal);
    }

    #[rstest]
    #[case(r#"{"n":1267650600228229401496703205377,"l":[-1,18446744073709551616],"f":1.5}"#)]
    #[case(&format!(r#"{{"n":{}}}"#, "9".repeat(1234)))]
    #[case(&format!("[-{}, 0, 7]", "1".repeat(80)))]
    #[case("[9223372036854775808, 18446744073709551615, -9223372036854775809]")]
    fn json_survives_a_round_trip_through_a_template_value(#[case] text: &str) {
        let json: crate::value::Value = serde_json::from_str(text).unwrap();
        let back = to_json(&to_template(&json)).unwrap();
        assert_eq!(back.to_string(), json.to_string());
    }
}
