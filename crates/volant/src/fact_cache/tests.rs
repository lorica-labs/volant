// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use rstest::rstest;

fn cache(dir: &Path, timeout: i64) -> Files {
    Files {
        dir: dir.to_path_buf(),
        prefix: "pfx_".into(),
        timeout,
        metadata: true,
    }
}

#[test]
fn a_file_is_what_the_reference_writes() {
    let dir = tempfile::tempdir().unwrap();
    let facts = json!({"ansible_x": "é\u{1F600}\u{7f}", "n": [1, {"a": null}]});
    cache(dir.path(), 0)
        .write("h1", facts.as_object().unwrap())
        .unwrap();
    let text = std::fs::read_to_string(dir.path().join("pfx_s1_h1")).unwrap();
    assert_eq!(
        text,
        r#"{"__payload__": "{\"ansible_x\": \"\\u00e9\\ud83d\\ude00\\u007f\", \"n\": [1, {\"a\": null}]}"}"#
    );
    let back = cache(dir.path(), 0).read("h1").unwrap().unwrap();
    assert_eq!(Value::from(back), facts);
}

/// Under `persist_metadata = false` the file has the host's name alone and the plain facts.
#[test]
fn without_metadata_a_file_holds_the_plain_facts() {
    let dir = tempfile::tempdir().unwrap();
    let plain = Files {
        metadata: false,
        ..cache(dir.path(), 0)
    };
    let facts = json!({"s": tag(&json!("v"), None), "n": [1, {"a": null}]});
    plain.write("h1", facts.as_object().unwrap()).unwrap();
    let text = std::fs::read_to_string(dir.path().join("pfx_h1")).unwrap();
    assert_eq!(text, r#"{"s": "v", "n": [1, {"a": null}]}"#);
    let back = plain.read("h1").unwrap().unwrap();
    assert_eq!(Value::from(back), json!({"s": "v", "n": [1, {"a": null}]}));
}

/// A `set_fact` value comes back from the file with the place it was written and its trust.
#[test]
fn a_set_fact_value_comes_back_with_its_tags() {
    let id = crate::tags::intern(crate::tags::TagSet {
        origin: Some(crate::tags::origin_at("/p.yml", 3, 9)),
        trusted: true,
        ..crate::tags::TagSet::default()
    });
    let tree = crate::tags::TagTree::Leaf(id);
    let facts =
        json!({"s": tag(&json!("v"), Some(&tree)), "d": tag(&json!({"k": [1, true]}), None)});
    assert_eq!(
        facts["s"],
        json!({"value": "v", "tags": [{"path": "/p.yml", "line_num": 3, "col_num": 9, "__ansible_type": "Origin"}, {"__ansible_type": "TrustedAsTemplate"}], "__ansible_type": "_AnsibleTaggedStr"})
    );
    let dir = tempfile::tempdir().unwrap();
    cache(dir.path(), 0)
        .write("h", facts.as_object().unwrap())
        .unwrap();
    let back = cache(dir.path(), 0).read("h").unwrap().unwrap();
    assert_eq!(split(back["s"].clone()), (json!("v"), Some(tree)));
    assert_eq!(split(back["d"].clone()), (json!({"k": [1, true]}), None));
}

#[rstest]
#[case::empty("", "Expecting value: line 1 column 1 (char 0)")]
#[case::text("bad", "Expecting value: line 1 column 1 (char 0)")]
fn a_corrupt_file_is_erased_and_reported(#[case] body: &str, #[case] why: &str) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("pfx_s1_h");
    std::fs::write(&file, body).unwrap();
    let failure = cache(dir.path(), 0).read("h").unwrap_err();
    let shown = file.display();
    assert_eq!(
        failure.warning.unwrap(),
        format!(
            "error in 'jsonfile' cache plugin while trying to read {shown} : b'{why}'. Most likely a corrupt file, so erasing and failing."
        )
    );
    assert_eq!(
        failure.error,
        format!(
            "The cache file {shown} was corrupt, or did not otherwise contain valid data. It has been removed, so you can re-run your command now."
        )
    );
    assert!(!file.exists());
}

#[test]
fn a_bad_payload_is_the_references_unguarded_crash() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("pfx_s1_h"), r#"{"__payload__": "zzz"}"#).unwrap();
    let failure = cache(dir.path(), 0).read("h").unwrap_err();
    assert!(failure.warning.is_none());
    assert_eq!(
        failure.error,
        "Unexpected Exception, this is probably a bug: Expecting value: line 1 column 1 (char 0)"
    );
}

#[rstest]
#[case::never(0, false)]
#[case::fresh(3600, false)]
#[case::always(-1, true)]
fn the_timeout_is_the_age_of_the_file(#[case] timeout: i64, #[case] expired: bool) {
    let dir = tempfile::tempdir().unwrap();
    let c = cache(dir.path(), timeout);
    c.write("h", &Map::new()).unwrap();
    assert_eq!(c.read("h").unwrap().is_none(), expired);
}

#[test]
fn a_flush_removes_only_the_hosts_it_is_given() {
    let dir = tempfile::tempdir().unwrap();
    let c = cache(dir.path(), 0);
    c.write("a", &Map::new()).unwrap();
    std::fs::write(dir.path().join("pfx_s1_other"), "x").unwrap();
    c.flush(["a", "missing"]).unwrap();
    assert!(!dir.path().join("pfx_s1_a").exists());
    assert!(dir.path().join("pfx_s1_other").exists());
}

#[test]
fn the_settings_that_cannot_make_a_cache_say_so() {
    let mut config = Config {
        fact_caching: "jsonfile".into(),
        ..Config::default()
    };
    let (none, warnings) = Files::open(&config);
    assert!(none.is_none());
    assert_eq!(
        warnings,
        ["Required config '_uri' for 'jsonfile' cache plugin not provided."]
    );
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("f");
    std::fs::write(&blocker, "").unwrap();
    config.fact_caching_connection = Some(blocker.join("fc"));
    let (none, warnings) = Files::open(&config);
    assert!(none.is_none());
    assert!(
        warnings[0]
            .starts_with("Error in 'jsonfile' cache plugin while trying to create cache dir '"),
        "{warnings:?}"
    );
}
/// The reference's own file comes out of a read and a write byte for byte, and each tagged
/// value of it is tagged again the same way from the tags read off it.
#[test]
fn the_reference_s_file_is_written_back_byte_for_byte() {
    let text = include_str!("../../tests/golden/fact_cache/pfx_s1_hostA");
    let dir = tempfile::tempdir().unwrap();
    let c = cache(dir.path(), 0);
    std::fs::write(dir.path().join("pfx_s1_hostA"), text).unwrap();
    let payload = serde_json::from_str::<Value>(
        serde_json::from_str::<Value>(text).unwrap()["__payload__"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        dumps(&json!({ "__payload__": dumps(&payload) })),
        text,
        "the writer spells the reference's file as the reference does"
    );
    // The file is named `s1_<host>`: read it under that name, write it back, compare.
    std::fs::rename(dir.path().join("pfx_s1_hostA"), dir.path().join("pfx_s1_h")).unwrap();
    let facts = c.read("h").unwrap().unwrap();
    for value in facts.values().filter(|v| v.get("__ansible_type").is_some()) {
        let (plain, tree) = split(value.clone());
        assert_eq!(&tag(&plain, tree.as_ref()), value);
    }
    c.write("h", &facts).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("pfx_s1_h")).unwrap(),
        text
    );
}

/// A `set_fact` value the YAML loader accepts comes back from the file, though the writer doubles
/// its depth past the recursion limit of `serde_json`.
#[test]
fn a_deeply_nested_fact_comes_back_from_the_file() {
    let mut value = json!("x");
    for _ in 0..254 {
        value = json!([value]);
    }
    let facts = json!({"deep": tag(&value, None)});
    let dir = tempfile::tempdir().unwrap();
    cache(dir.path(), 0)
        .write("h", facts.as_object().unwrap())
        .unwrap();
    let back = cache(dir.path(), 0).read("h").unwrap().unwrap();
    assert_eq!(split(back["deep"].clone()).0, value);
}

/// A value too deep to read back is not written, so that no file of ours fails the next run.
#[test]
fn a_fact_too_deep_to_read_back_is_not_written() {
    let mut value = json!("x");
    for _ in 0..600 {
        value = json!([value]);
    }
    let facts = json!({"deep": tag(&value, None)});
    let dir = tempfile::tempdir().unwrap();
    assert!(
        cache(dir.path(), 0)
            .write("h", facts.as_object().unwrap())
            .is_err()
    );
    assert!(!dir.path().join("pfx_s1_h").exists());
}

/// A file that was written deeper than `serde_json` reads by default still reads, and a file
/// deeper than the loader allows, which only another program writes, is ignored, not an error.
#[rstest]
#[case::a_file_an_earlier_run_wrote(300, true)]
#[case::a_file_no_loader_value_makes(1100, false)]
fn a_deep_file_is_read_or_ignored(#[case] levels: usize, #[case] read: bool) {
    let dir = tempfile::tempdir().unwrap();
    let payload = format!("{{\"k\": {}1{}}}", "[".repeat(levels), "]".repeat(levels));
    let body = dumps(&json!({ "__payload__": payload }));
    std::fs::write(dir.path().join("pfx_s1_h"), body).unwrap();
    let back = cache(dir.path(), 0).read("h").unwrap();
    assert_eq!(back.is_some(), read);
    assert!(dir.path().join("pfx_s1_h").exists());
}

/// The form ansible-core 2.22.1 caches a date in, with the type it reads it back by, and back.
#[rstest]
#[case::date("2024-03-02", "AnsibleSerializableDate", "_AnsibleTaggedDate", false)]
#[case::aware(
    "2024-03-02T10:11:12+02:00",
    "AnsibleSerializableDateTime",
    "_AnsibleTaggedDateTime",
    true
)]
#[case::time("10:11:12", "AnsibleSerializableTime", "_AnsibleTaggedTime", true)]
fn a_cached_date_keeps_its_type(
    #[case] iso: &str,
    #[case] plain: &str,
    #[case] tagged: &str,
    #[case] fold: bool,
) {
    let date = Value::from(crate::yaml::date_data(iso));
    let cached = tag(&date, None);
    let mut inner = json!({"iso8601": iso, "__ansible_type": plain});
    if fold {
        inner["fold"] = json!(0);
    }
    assert_eq!(
        cached,
        json!({"value": inner, "tags": [], "__ansible_type": tagged})
    );
    assert_eq!(split(cached), (date, None));
    assert_eq!(split(inner).0, Value::from(crate::yaml::date_data(iso)));
}
