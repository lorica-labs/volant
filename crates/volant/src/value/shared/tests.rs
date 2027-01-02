// SPDX-License-Identifier: GPL-3.0-or-later
use std::sync::Arc;

use super::macros::json;
use super::{Value, from_value, to_value};

/// Texts `serde_json` reads and writes back its own way: each must come out of this type the
/// same.
const DOCUMENTS: &[&str] = &[
    r#"{"b":1,"a":[null,true,false,"x\ny\u0001é"],"c":{}}"#,
    "[0,-0,-1,1.50,1.0,1e3,1E+3,-0.0,9223372036854775807,9223372036854775808]",
    "[123456789012345678901234567890,0.1000000000000000055511151231257827]",
    r#"{"k":1,"k":2}"#,
];

#[test]
fn reads_and_writes_the_bytes_serde_json_does() {
    for text in DOCUMENTS {
        let theirs: serde_json::Value = serde_json::from_str(text).unwrap();
        let ours: Value = serde_json::from_str(text).unwrap();
        let written = serde_json::to_string(&theirs).unwrap();
        assert_eq!(serde_json::to_string(&ours).unwrap(), written, "{text}");
        assert_eq!(
            serde_json::to_string(&Value::from(theirs.clone())).unwrap(),
            written
        );
        assert_eq!(serde_json::to_value(&ours).unwrap(), theirs, "{text}");
        assert_eq!(format!("{ours:?}"), format!("{theirs:?}"), "{text}");
        assert_eq!(format!("{ours:#}"), format!("{theirs:#}"), "{text}");
    }
}

#[test]
fn numbers_compare_and_read_as_serde_json_s_do() {
    let texts = [
        "0",
        "-0",
        "1",
        "1.0",
        "1.00",
        "1e3",
        "-5",
        "18446744073709551615",
        "1e400",
    ];
    for a in texts {
        let ours: Value = serde_json::from_str(a).unwrap_or(Value::Null);
        let theirs: serde_json::Value = serde_json::from_str(a).unwrap_or_default();
        assert_eq!(ours.as_i64(), theirs.as_i64(), "{a}");
        assert_eq!(ours.as_u64(), theirs.as_u64(), "{a}");
        assert_eq!(ours.as_f64(), theirs.as_f64(), "{a}");
        assert_eq!(ours.is_i64(), theirs.is_i64(), "{a}");
        assert_eq!(ours.is_f64(), theirs.is_f64(), "{a}");
        for b in texts {
            let other: Value = serde_json::from_str(b).unwrap_or(Value::Null);
            let their_other: serde_json::Value = serde_json::from_str(b).unwrap_or_default();
            assert_eq!(ours == other, theirs == their_other, "{a} == {b}");
        }
    }
    assert_eq!(
        Value::from(2.5),
        serde_json::from_str::<Value>("2.5").unwrap()
    );
    assert_eq!(Value::from(f64::NAN), Value::Null);
    // What `serde_json` refuses is refused: a number text behind its private key, and a list
    // index with a sign or a leading zero.
    for text in ["x", "01"] {
        let document = format!(r#"{{"$serde_json::private::Number": "{text}"}}"#);
        assert!(
            serde_json::from_str::<serde_json::Value>(&document).is_err(),
            "{text}"
        );
        assert!(serde_json::from_str::<Value>(&document).is_err(), "{text}");
    }
    let list = json!([1, 2]);
    for pointer in ["/+1", "/01"] {
        assert_eq!(list.pointer(pointer), None, "{pointer}");
    }
    assert_eq!(list.pointer("/1"), Some(&json!(2)));
}

#[test]
fn a_copy_shares_and_a_write_copies_only_its_path() {
    let mut a = json!({"list": [[1, 2], [3]], "other": {"k": "v"}});
    assert_eq!(size_of::<Value>(), 16);
    let b = a.clone();
    a["list"][0] = json!(9);
    assert_eq!(b, json!({"list": [[1, 2], [3]], "other": {"k": "v"}}));
    assert_eq!(a["list"], json!([9, [3]]));
    let (Value::Object(x), Value::Object(y)) = (&a["other"], &b["other"]) else {
        panic!("mappings")
    };
    assert!(Arc::ptr_eq(x, y), "an untouched mapping is still shared");
}

#[test]
fn json_shares_what_already_holds_values() {
    let list = json!([1, "two", null]);
    let items = vec![list.clone()];
    let wrapped = json!({"a": list, "b": &items, "c": 1 + 1, "d": "s", "e": items.len()});
    assert_eq!(
        wrapped,
        json!({"a": [1, "two", null], "b": [[1, "two", null]], "c": 2, "d": "s", "e": 1})
    );
    let (Value::Array(x), Value::Array(y)) = (&list, &wrapped["a"]) else {
        panic!("lists")
    };
    assert!(Arc::ptr_eq(x, y));
    assert_eq!(
        from_value::<Vec<u8>>(&to_value([1u8, 2]).unwrap()).unwrap(),
        [1, 2]
    );
}

/// Every JSON file the tests record, the answers of the reference among them.
#[test]
fn round_trips_every_recorded_document() {
    let mut pending = vec![std::path::PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests"
    ))];
    let mut checked = 0;
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(theirs) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            let ours: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(
                serde_json::to_string(&ours).unwrap(),
                serde_json::to_string(&theirs).unwrap(),
                "{}",
                path.display()
            );
            checked += 1;
        }
    }
    assert!(checked > 100, "only {checked} documents found");
}

/// A set finds a value it holds whatever the order of its mappings' keys, as `==` does.
#[test]
fn equal_values_hash_alike() {
    let mut held = std::collections::HashSet::new();
    assert!(held.insert(json!({"a": 1, "b": [{"c": "x", "d": null}]})));
    assert!(!held.insert(json!({"b": [{"d": null, "c": "x"}], "a": 1})));
    assert!(held.insert(json!({"a": "1", "b": [{"c": "x", "d": null}]})));
    assert!(held.insert(json!([1, 2])) && held.insert(json!([2, 1])));
}
