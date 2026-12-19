// SPDX-License-Identifier: GPL-3.0-or-later
//! Cases measured on ansible-core 2.22.1.

use super::*;
use crate::value::json;

/// [`mask_map`] over a value that is a mapping.
fn masked(value: &Value) -> Option<Value> {
    let Value::Object(map) = value else {
        unreachable!("a mapping")
    };
    mask_map(map).map(Value::from)
}

#[test]
fn nothing_registered_borrows() {
    assert!(matches!(mask("plain text"), Cow::Borrowed(_)));
    assert_eq!(masked(&json!({"a": "b"})), None);
}

#[test]
fn short_secrets_are_masked_inside_words() {
    register("ab");
    assert_eq!(mask("xyabcabz"), "xy$REDACTED$c$REDACTED$z");
    assert_eq!(mask_with("xyabcabz", "***"), "xy***c***z");
}

#[test]
fn values_are_stripped_and_blank_ones_ignored() {
    register("  \t\n");
    assert!(!any());
    register(" s3cret\n");
    assert_eq!(mask("a s3cret b"), "a $REDACTED$ b");
}

#[test]
fn overlapping_and_touching_occurrences_merge() {
    register_all(["abc", "bcd", "xy"]);
    assert_eq!(mask("abcd-abcxy"), "$REDACTED$-$REDACTED$");
}

#[test]
fn json_escaped_forms_are_masked() {
    register("p\"é\n");
    assert_eq!(mask(r#"{"pw": "p\"\u00e9"}"#), r#"{"pw": "$REDACTED$"}"#);
    register("q\"é");
    assert_eq!(mask(r#"{"pw": "q\"é"}"#), r#"{"pw": "$REDACTED$"}"#);
    assert_eq!(in_json(r#"{"a": "q\"\u00e9", "b": "q\"é"}"#), ["q\"é"]);
}

#[test]
fn escapes_follow_python() {
    assert_eq!(
        json_form("a\u{7f}\u{1}\u{1F600}\u{8}", true),
        r"a\u007f\u0001\ud83d\ude00\b"
    );
    assert_eq!(json_form("a\u{7f}\u{1}é\\", false), "a\u{7f}\\u0001é\\\\");
}

#[test]
fn a_helper_is_told_each_secret_once() {
    let mut seen = 0;
    assert_eq!(told(b"{\"id\":1}", &mut seen).as_ref(), b"{\"id\":1}");
    register("pw");
    assert_eq!(
        told(b"{\"id\":2}", &mut seen).as_ref(),
        b"{\"secrets\":[\"pw\"],\"id\":2}"
    );
    assert_eq!(told(b"{\"id\":3}", &mut seen).as_ref(), b"{\"id\":3}");
}

#[test]
fn since_hands_out_new_secrets_once() {
    register_all(["one", "two"]);
    let (seen, new) = since(0);
    assert_eq!(
        (seen, new.as_slice()),
        (2, ["one".to_string(), "two".to_string()].as_slice())
    );
    assert_eq!(since(seen), (2, Vec::new()));
}

#[test]
fn results_mask_keys_numbers_and_lines() {
    register_all(["ab", "4242"]);
    let result = json!({
        "num": 4242,
        "flag": true,
        "xab": 1,
        "x$REDACTED$": 2,
        "stdout": "out ab\nline two",
        "stdout_lines": ["out ab", "line two"],
        "kept": ["no", "ab"],
    });
    let shown = masked(&result).expect("masked");
    assert_eq!(
        shown,
        json!({
            "num": "$REDACTED$",
            "flag": true,
            "x$REDACTED$": 1,
            "x$REDACTED$ (2)": 2,
            "stdout": "out $REDACTED$\nline two",
            "stdout_lines": ["out $REDACTED$", "line two"],
            "kept": ["no", "$REDACTED$"],
        })
    );
    assert_eq!(masked(&json!({"plain": [1, "x"]})), None);
}

#[test]
fn a_secret_across_lines_is_masked_in_the_rebuilt_lines() {
    register("a\nb");
    let shown = masked(&json!({"stdout": "1 a\nb 2", "stdout_lines": ["1 a", "b 2"]}));
    assert_eq!(
        shown,
        Some(json!({"stdout": "1 $REDACTED$ 2", "stdout_lines": ["1 $REDACTED$ 2"]}))
    );
}

/// A line made before a later secret was registered shows that secret in clear.
#[test]
fn a_line_is_masked_with_the_secrets_known_when_it_was_made() {
    register("Early0001");
    let known = generation();
    register("Late0002 é");
    let line = "Early0001 Late0002 é Late0002 \\u00e9";
    assert_eq!(
        as_of(known, || mask(line).into_owned()),
        "$REDACTED$ Late0002 é Late0002 \\u00e9"
    );
    assert_eq!(mask(line), "$REDACTED$ $REDACTED$ $REDACTED$");
}
