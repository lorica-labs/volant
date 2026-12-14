// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::value::json;

fn trusted_at(line: u32) -> TagSetId {
    intern(TagSet {
        origin: Some(origin_at("/play.yml", line, 3)),
        trusted: true,
        ..TagSet::default()
    })
}

#[test]
fn interning_gives_one_id_per_distinct_set() {
    assert_eq!(trusted_at(1), trusted_at(1));
    assert_ne!(trusted_at(1), trusted_at(2));
    assert_eq!(intern(TagSet::default()), TagSetId::NONE);
    assert_eq!(
        get(trusted_at(1)).origin,
        Some(origin_at("/play.yml", 1, 3))
    );
}

#[test]
fn an_origin_reads_as_ansible_core_prints_it() {
    assert_eq!(origin_text(origin_at("/play.yml", 4, 7)), "/play.yml:4:7");
    assert_eq!(origin_text(origin_at("/play.yml", 4, 0)), "/play.yml:4");
    assert_eq!(origin_text(origin_at("/play.yml", 0, 0)), "/play.yml");
    let described = origin_described("<environment variable 'HOME'>");
    assert_eq!(origin_text(described), "<environment variable 'HOME'>");
    assert_eq!(origin_place(described), None);
}

#[test]
fn names_come_sorted_as_tag_names_sorts_them() {
    let every = intern(TagSet {
        origin: Some(origin_described("<x>")),
        trusted: true,
        source_encrypted: true,
        from_host: false,
        masked: None,
        vaulted: Some(Arc::from("$ANSIBLE_VAULT;1.1;AES256")),
        deprecated: Some(Arc::new(Deprecated {
            msg: "old".into(),
            help_text: None,
            date: None,
            version: None,
            deprecator: None,
        })),
    });
    assert_eq!(
        names(every),
        [
            "Deprecated",
            "Origin",
            "SourceWasEncrypted",
            "TrustedAsTemplate",
            "VaultedValue"
        ]
    );
    assert!(names(TagSetId::NONE).is_empty());
}

fn map(entries: Vec<(&str, TagTree)>) -> TagTree {
    let entries = entries
        .into_iter()
        .map(|(k, t)| (k.to_string(), t))
        .collect();
    TagTree::Node(TagSetId::NONE, Children::Map(entries))
}

#[test]
fn a_merge_keeps_each_leaf_s_tags_and_the_new_side_wins_a_shared_key() {
    let old = json!({"a": {"x": 1, "y": 2}, "b": 3});
    let new = json!({"a": {"y": 20, "z": 30}, "c": 4});
    let mine = map(vec![
        (
            "a",
            map(vec![
                ("x", TagTree::Leaf(trusted_at(10))),
                ("y", TagTree::Leaf(trusted_at(11))),
            ]),
        ),
        ("b", TagTree::Leaf(trusted_at(12))),
    ]);
    let theirs = map(vec![
        ("a", map(vec![("z", TagTree::Leaf(trusted_at(21)))])),
        ("c", TagTree::Leaf(trusted_at(22))),
    ]);
    let merged = merge(Some(&mine), Some(&theirs), &old, &new).unwrap();
    let a = merged.at("a").unwrap();
    assert_eq!(a.at("x").map(TagTree::own), Some(trusted_at(10)));
    // `y` came from `new`, whose `y` has no tags: the old tags must not stay.
    assert_eq!(a.at("y"), None);
    assert_eq!(a.at("z").map(TagTree::own), Some(trusted_at(21)));
    assert_eq!(merged.at("b").map(TagTree::own), Some(trusted_at(12)));
    assert_eq!(merged.at("c").map(TagTree::own), Some(trusted_at(22)));
}

#[test]
fn a_value_replaced_by_a_merge_takes_the_new_tree_or_none() {
    let mine = TagTree::Leaf(trusted_at(30));
    assert_eq!(merge(Some(&mine), None, &json!("old"), &json!("new")), None);
    let theirs = TagTree::Leaf(trusted_at(31));
    let merged = merge(Some(&mine), Some(&theirs), &json!({"k": 1}), &json!([1]));
    assert_eq!(merged, Some(theirs));
}

#[test]
fn a_node_without_tags_is_no_tree() {
    assert_eq!(TagTree::node(TagSetId::NONE, Children::Seq(vec![])), None);
    let seq = TagTree::node(
        TagSetId::NONE,
        Children::Seq(vec![(2, TagTree::Leaf(trusted_at(40)))]),
    );
    assert_eq!(
        seq.unwrap().index(2).map(TagTree::own),
        Some(trusted_at(40))
    );
}

fn line_of(tree: Option<&TagTree>) -> Option<u32> {
    let origin = get(tree?.own()).origin?;
    origin_place(origin).map(|(_, line, _)| line)
}

#[test]
fn a_value_written_without_its_tree_drops_the_old_one() {
    let mut layer = Tagged::default();
    layer.insert(
        "x".into(),
        json!("{{ a }}"),
        Some(TagTree::Leaf(trusted_at(50))),
    );
    layer.insert("x".into(), json!("{{ a }}"), None);
    assert_eq!(layer.tree("x"), None);
    layer.insert("y".into(), json!(1), Some(TagTree::Leaf(trusted_at(51))));
    layer.overlay(&Tagged::from(json!({"y": 2}).as_object().unwrap().clone()));
    assert_eq!(layer.tree("y"), None);
    // A layer laid over another one: its untagged names drop the trees under them, the names
    // left out keep theirs.
    let mut low = Tagged::default();
    low.insert("a".into(), json!(1), Some(TagTree::Leaf(trusted_at(52))));
    low.insert("b".into(), json!(1), Some(TagTree::Leaf(trusted_at(53))));
    let mut high = Tagged::default();
    high.insert("a".into(), json!(2), None);
    high.insert("b".into(), json!(2), None);
    high.insert("c".into(), json!(2), Some(TagTree::Leaf(trusted_at(54))));
    low.extend_except(&high, &["b".to_string()].into());
    assert_eq!(low.tree("a"), None);
    assert_eq!(line_of(low.tree("b")), Some(53));
    assert_eq!(line_of(low.tree("c")), Some(54));
}

#[test]
fn a_hash_merge_keeps_the_origins_of_both_sides() {
    crate::vars::set_hash_merge(true);
    let tree = |key: &str, line| map(vec![(key, TagTree::Leaf(trusted_at(line)))]);
    let mut low = Tagged::default();
    low.insert("x".into(), json!({"a": 1}), Some(tree("a", 60)));
    let mut high = Tagged::default();
    high.insert("x".into(), json!({"b": 2}), Some(tree("b", 61)));
    low.extend(&high);
    crate::vars::set_hash_merge(false);
    assert_eq!(low.get("x"), Some(&json!({"a": 1, "b": 2})));
    let x = low.tree("x");
    assert_eq!(line_of(x.and_then(|t| t.at("a"))), Some(60));
    assert_eq!(line_of(x.and_then(|t| t.at("b"))), Some(61));
}

#[test]
fn loaded_strings_are_trusted_and_unsafe_ones_are_not() {
    let text = "a: text\nb: !unsafe '{{ x }}'\nn: 3\n";
    let (docs, origins) = crate::yaml::load_with_origins(text, "t.yml").unwrap();
    let tree = crate::yaml::tags_of(&docs[0], &origins, Some("/t.yml"), true).unwrap();
    let a = get(tree.at("a").unwrap().own());
    assert!(a.trusted);
    assert_eq!(line_of(tree.at("a")), Some(1));
    let b = get(tree.at("b").unwrap().own());
    assert!(!b.trusted);
    assert_eq!(line_of(tree.at("b")), Some(2));
    assert!(!get(tree.at("n").unwrap().own()).trusted);
}

#[test]
fn an_extra_variable_comes_from_the_cli_option_and_is_trusted() {
    let vars = crate::vars::parse_extra_vars(&["k=v".into()], std::path::Path::new(".")).unwrap();
    let set = get(vars.tree("k").unwrap().own());
    assert!(set.trusted);
    assert_eq!(origin_text(set.origin.unwrap()), "<CLI option '-e'>");
}

/// Renders that read one name at once share one conversion: each kept its own when they raced.
#[test]
fn a_name_read_at_once_by_many_renders_is_converted_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let layer = Tagged::default();
    let made = AtomicUsize::new(0);
    let start = std::sync::Barrier::new(8);
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                start.wait();
                layer.converted("x", || {
                    made.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    minijinja::Value::from(1)
                })
            });
        }
    });
    assert_eq!(made.load(Ordering::SeqCst), 1);
}

/// A thread reads the table's own blocks of sets, past the first block too: a copy of the sets
/// for each thread grew with threads times loaded values.
#[test]
fn threads_share_the_table_s_sets() {
    let ids: Vec<TagSetId> = (0..2 * BLOCK)
        .map(|n| {
            intern(TagSet {
                vaulted: Some(Arc::from(format!("shared-{n}"))),
                ..TagSet::default()
            })
        })
        .collect();
    let last = *ids.last().expect("ids");
    let block = std::thread::spawn(move || {
        for (n, &id) in ids.iter().enumerate() {
            assert_eq!(get(id).vaulted.as_deref(), Some(&*format!("shared-{n}")));
        }
        SEEN.with_borrow(|seen| Arc::clone(&seen[last.0 as usize / BLOCK]))
    })
    .join()
    .expect("the reader");
    assert!(Arc::ptr_eq(&block, &tables().sets[last.0 as usize / BLOCK]));
}

/// A known origin is found under the read lock: its borrowed key hashes as the origin does.
#[test]
fn a_known_origin_is_found_without_the_write_lock() {
    let id = origin_at("/known/origin.yml", 3, 4);
    let key = OriginKey {
        path: Some("/known/origin.yml"),
        description: None,
        line: 3,
        col: 4,
    };
    assert_eq!(tables().origins.get_index_of(&key), Some(id.0 as usize));
}

/// A child found by its place in a walk is the one a search by name finds, even when the
/// mapping's order differs or two children share a name.
#[test]
fn a_child_found_by_place_is_the_one_found_by_name() {
    let leaf = |n: u32| TagTree::Leaf(TagSetId(n));
    let names: Vec<String> = (0..12).map(|i| format!("k{i}")).collect();
    let unique: Entries = names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.clone(), leaf(i as u32)))
        .collect();
    for (at, name) in names.iter().enumerate() {
        assert_eq!(unique.get_nth(at, name), unique.get(name));
        assert_eq!(unique.get_nth(11 - at, name), unique.get(name));
    }
    let mut twice: Vec<(String, TagTree)> = names.iter().map(|n| (n.clone(), leaf(1))).collect();
    twice.push(("k3".into(), leaf(2)));
    let twice = Entries::from(twice);
    assert_eq!(twice.get_nth(12, "k3"), Some(&leaf(1)));
}
