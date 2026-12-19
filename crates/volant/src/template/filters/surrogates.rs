// SPDX-License-Identifier: GPL-3.0-or-later
//! `\udc80` and the other lone surrogates a JSON text may escape, which Python's decoder keeps
//! in its string and a Rust string cannot hold.
//!
//! Measured on ansible-core 2.19.12 with `'"hi \udc80 mom"' | from_json`: with
//! `MODULE_STRICT_UTF8_RESPONSE` on, the default, the filter fails, naming the character and its
//! position. Off, the string keeps it, and the display prints `?` in its place with a warning.

use std::sync::Arc;
use std::sync::Mutex;

pub(super) use volant_protocol::surrogates::stand_in;
use volant_protocol::surrogates::{refusal, shown};

/// Every string of `value` with its stand-ins resolved: an error under
/// `MODULE_STRICT_UTF8_RESPONSE`, `?` otherwise.
pub(super) fn resolve(value: &mut crate::value::Value) -> Result<(), String> {
    use crate::value::Value;
    match value {
        Value::String(s) => text(Arc::make_mut(s)),
        Value::Array(items) => Arc::make_mut(items).iter_mut().try_for_each(resolve),
        Value::Object(map) => {
            let entries = std::mem::take(map);
            for (mut key, mut item) in Arc::unwrap_or_clone(entries) {
                text(&mut key)?;
                resolve(&mut item)?;
                Arc::make_mut(map).insert(key, item);
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn text(s: &mut String) -> Result<(), String> {
    let Some(refusal) = refusal(s) else {
        return Ok(());
    };
    if crate::config::strict_utf8() {
        return Err(refusal);
    }
    *s = shown(s);
    warn_replaced();
    Ok(())
}

/// The reference's warning for text that is not UTF-8, shown as `?`. Said once, as its display
/// drops a warning it has already shown.
pub(crate) fn warn_replaced() {
    static SHOWN: Mutex<bool> = Mutex::new(false);
    let mut shown = SHOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !*shown {
        *shown = true;
        eprintln!(
            "[WARNING]: Non UTF-8 encoded data replaced with \"?\" while displaying text to stdout/stderr."
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{resolve, stand_in};

    /// A pair is left to the decoder; a lone surrogate, high or low, is refused with its place,
    /// in the words of ansible-core 2.19.12's strict check.
    #[test]
    fn a_lone_surrogate_is_refused_where_it_stands() {
        let refusal = |json: &str| {
            let (text, lone) = stand_in(json);
            let mut value: crate::value::Value = serde_json::from_str(&text).unwrap();
            (lone, resolve(&mut value).err(), value)
        };
        assert_eq!(
            refusal(r#""\ud83d\ude00 \\udc80""#),
            (false, None, crate::value::json!("😀 \\udc80"))
        );
        let refused =
            "Refusing to deserialize an invalid UTF8 string value: 'utf-8' codec can't encode";
        assert_eq!(
            refusal(r#"["ok", {"k": "hi \udc80 mom"}]"#).1,
            Some(format!(
                "{refused} character '\\udc80' in position 3: surrogates not allowed"
            ))
        );
        assert_eq!(
            refusal(r#""ab\ud800\udbff""#).1,
            Some(format!(
                "{refused} characters in position 2-3: surrogates not allowed"
            ))
        );
    }
}
