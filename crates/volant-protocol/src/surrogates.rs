// SPDX-License-Identifier: GPL-3.0-or-later
//! Text that is not UTF-8, which Python keeps in a string as lone surrogates and a Rust string
//! cannot hold.
//!
//! ansible-core refuses a module's result that has some, unless `MODULE_STRICT_UTF8_RESPONSE` is
//! off, and its display prints one `?` for each run of them. Measured on ansible-core 2.22.1.

use std::borrow::Cow;

use serde_json::Value;

/// The key of a result whose text was not UTF-8 and holds `?` in its place: why the reference
/// refuses such a result, or an empty string for one it never refuses, as `raw`'s.
pub const NOT_UTF8: &str = "_volant_not_utf8";

/// Where a lone surrogate is kept while the text is parsed: the first of 2048 private-use
/// characters, one per surrogate, which no JSON text writes.
const BASE: u32 = 0xF_0000;

/// `text` with each escaped surrogate that has no partner turned into its private-use stand-in,
/// and whether there was one.
pub fn stand_in(text: &str) -> (Cow<'_, str>, bool) {
    if !text.contains("\\u") {
        return (Cow::Borrowed(text), false);
    }
    let escape = |at: usize| -> Option<u32> {
        let hex = text.get(at..at + 6)?.strip_prefix("\\u")?;
        u32::from_str_radix(hex, 16).ok()
    };
    let mut out = String::with_capacity(text.len());
    let mut found = false;
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        out.push(c);
        if c != '\\' {
            continue;
        }
        match escape(at) {
            Some(0xD800..=0xDBFF) if matches!(escape(at + 6), Some(0xDC00..=0xDFFF)) => {
                // A pair is one character, which the decoder reads itself.
                out.push_str(&text[at + 1..at + 12]);
                chars.nth(10);
            }
            Some(code @ 0xD800..=0xDFFF) => {
                out.pop();
                out.extend(char::from_u32(BASE + code - 0xD800));
                found = true;
                chars.nth(4);
            }
            // Any other escape, `\\` included, is copied whole so its second character does
            // not start one.
            _ => {
                if let Some((_, next)) = chars.next() {
                    out.push(next);
                }
            }
        }
    }
    (Cow::Owned(out), found)
}

/// The surrogate `c` stands in for, if it is a stand-in.
fn surrogate(c: char) -> Option<u32> {
    let code = u32::from(c);
    (BASE..BASE + 0x800)
        .contains(&code)
        .then(|| code - BASE + 0xD800)
}

/// Why the reference refuses `text`, when it has a stand-in: the first run of them, named as
/// Python's UTF-8 codec names it.
pub fn refusal(text: &str) -> Option<String> {
    let first = text.chars().position(|c| surrogate(c).is_some())?;
    let run: Vec<u32> = text.chars().skip(first).map_while(surrogate).collect();
    Some(refused(first, run[0], run.len()))
}

/// The refusal of a run of `len` surrogates, `code` the first, at character `first`.
fn refused(first: usize, code: u32, len: usize) -> String {
    let place = if len == 1 {
        format!("character '\\u{code:x}' in position {first}")
    } else {
        format!("characters in position {first}-{}", first + len - 1)
    };
    format!(
        "Refusing to deserialize an invalid UTF8 string value: 'utf-8' codec can't encode {place}: surrogates not allowed"
    )
}

/// `text` as the reference's display prints it, one `?` for each run of stand-ins.
pub fn shown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut within = false;
    for c in text.chars() {
        let lone = surrogate(c).is_some();
        if !lone {
            out.push(c);
        } else if !within {
            out.push('?');
        }
        within = lone;
    }
    out
}

/// Every string of `value` as it is [`shown`], and the [`refusal`] of the first that changed.
pub fn settle(value: &mut Value) -> Option<String> {
    let text = |s: &mut String| {
        let why = refusal(s)?;
        *s = shown(s);
        Some(why)
    };
    match value {
        Value::String(s) => text(s),
        Value::Array(items) => items
            .iter_mut()
            .fold(None, |first, item| first.or(settle(item))),
        Value::Object(map) => {
            let mut first = None;
            for (mut key, mut item) in std::mem::take(map) {
                let (named, held) = (text(&mut key), settle(&mut item));
                first = first.or(named).or(held);
                map.insert(key, item);
            }
            first
        }
        _ => None,
    }
}

/// `bytes` as text, one `?` for each run of bytes that are not UTF-8, and the [`refusal`] of the
/// first run.
pub fn decode(bytes: Vec<u8>) -> (String, Option<String>) {
    let bytes = match String::from_utf8(bytes) {
        Ok(text) => return (text, None),
        Err(err) => err.into_bytes(),
    };
    let mut out = String::with_capacity(bytes.len());
    // Where the first run starts, its first byte and its length, and whether it is over.
    let (mut run, mut over) = (None::<(usize, u8, usize)>, false);
    let mut within = false;
    for chunk in bytes.utf8_chunks() {
        if !chunk.valid().is_empty() {
            out.push_str(chunk.valid());
            (within, over) = (false, run.is_some());
        }
        let Some(&byte) = chunk.invalid().first() else {
            continue;
        };
        match &mut run {
            None => run = Some((out.chars().count(), byte, chunk.invalid().len())),
            Some((_, _, len)) if !over => *len += chunk.invalid().len(),
            Some(_) => {}
        }
        if !within {
            out.push('?');
        }
        within = true;
    }
    let why = run.map(|(first, byte, len)| refused(first, 0xDC00 + u32::from(byte), len));
    (out, why)
}

/// JSON written in `bytes`, each byte that is not UTF-8 as the escape of its surrogate, for
/// [`stand_in`].
pub fn escaped(bytes: Vec<u8>) -> String {
    use std::fmt::Write as _;
    String::from_utf8(bytes).unwrap_or_else(|err| {
        let mut out = String::new();
        for chunk in err.as_bytes().utf8_chunks() {
            out.push_str(chunk.valid());
            for byte in chunk.invalid() {
                let _ = write!(out, "\\udc{byte:02x}");
            }
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use super::{decode, escaped, settle, stand_in};
    use rstest::rstest;

    /// Measured on ansible-core 2.22.1 with `printf` under `command`.
    #[rstest]
    #[case::text(b"a\xc3\xa9", "a\u{e9}", None)]
    #[case::one(b"abc\xe9=1", "abc?=1", Some("character '\\udce9' in position 3"))]
    #[case::a_run(b"a\xe9\xeab\xe9", "a?b?", Some("characters in position 1-2"))]
    #[case::cut_short(
        b"\xc3\xa9\xc3 \xf0\x9f\x98 \xc0\x80 \xed\xa0\x80 z",
        "\u{e9}? ? ? ? z",
        Some("character '\\udcc3' in position 1")
    )]
    #[case::an_icon(b"\xf3\xb0\x93\xa9", "\u{f04e9}", None)]
    fn bytes_read_as_the_reference_shows_and_refuses_them(
        #[case] bytes: &[u8],
        #[case] shown: &str,
        #[case] place: Option<&str>,
    ) {
        let why = place.map(|place| {
            format!(
                "Refusing to deserialize an invalid UTF8 string value: 'utf-8' codec can't encode {place}: surrogates not allowed"
            )
        });
        assert_eq!(decode(bytes.to_vec()), (shown.to_string(), why.clone()));
        // A module's JSON holding the same bytes, as they are, reads the same.
        let json = [b"[\"", bytes, b"\"]"].concat();
        let text = escaped(json);
        let (text, lone) = stand_in(&text);
        let mut value = serde_json::from_str(&text).unwrap();
        if lone {
            assert_eq!(settle(&mut value), why);
        }
        assert_eq!((lone, value), (why.is_some(), serde_json::json!([shown])));
    }
}
