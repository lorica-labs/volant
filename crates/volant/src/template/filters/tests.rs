// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::testing::templar;

/// `to_json` and `to_nice_json` write what `json.dumps` writes: ASCII escapes, separators, indent
/// and key order.
#[test]
fn python_json_matches_json_dumps() {
    {
        // `json.dumps` with its default `ensure_ascii`: DEL, a character past ASCII and one
        // outside the basic plane (a surrogate pair), and the escapes below space as serde writes
        // them, which are Python's as well.
        let v = crate::value::json!("a\u{7f}é\u{1F600}\u{1}");
        assert_eq!(
            python_json(&v, None, false, true, 0),
            concat!(
                "\"a", "\\u007f", "\\u00e9", "\\ud83d", "\\ude00", "\\u0001", "\""
            ),
        );
        assert_eq!(
            python_json(&v, None, false, false, 0),
            "\"a\u{7f}é\u{1F600}\\u0001\""
        );
    }
    {
        let v = crate::value::json!({"b": 1, "a": [1, 2]});
        assert_eq!(
            python_json(&v, None, false, false, 0),
            r#"{"b": 1, "a": [1, 2]}"#
        );
        assert_eq!(
            python_json(&v, Some(4), true, false, 0),
            "{\n    \"a\": [\n        1,\n        2\n    ],\n    \"b\": 1\n}"
        );
    }
    {
        use crate::value::json;
        let render = |text: &str| render(text, json!({}));
        assert_eq!(
            render("{{ {'é': 1, 'b': 'ü'} | to_json }}"),
            Ok(json!(r#"{"\u00e9": 1, "b": "\u00fc"}"#))
        );
        assert_eq!(
            render("{{ {'é': 1} | to_nice_json }}"),
            Ok(json!(concat!("{\n    \"", r"\u00e9", "\": 1\n}")))
        );
        assert_eq!(
            render("{{ {'é': 1} | to_json(ensure_ascii=False) }}"),
            Ok(json!(r#"{"é": 1}"#))
        );
        assert_eq!(
            render("{{ {'é': 1} | to_nice_json(ensure_ascii=False) }}"),
            Ok(json!("{\n    \"é\": 1\n}"))
        );
    }
}

fn render(text: &str, vars: crate::value::Value) -> Result<crate::value::Value, String> {
    templar()
        .render(text, vars.as_object().unwrap())
        .map_err(|e| e.0)
}

fn text(text: &str) -> String {
    match render(text, crate::value::json!({})).unwrap() {
        crate::value::Value::String(s) => s.to_string(),
        other => other.to_string(),
    }
}

/// Each line is one the reference printed (ansible-core 2.19.12): the text filters, `comment`, the set
/// filters, `flatten`, `from_yaml`, `quote`, `regex_escape`, `default(none)` and the back references.
#[test]
#[expect(clippy::too_many_lines)]
fn the_filters_print_what_the_reference_printed() {
    {
        assert_eq!(
            text("{{ 'YWJj' | b64decode }} {{ 'abc' | b64encode }}"),
            "abc YWJj"
        );
        assert_eq!(
            text(
                "{{ [3,1,2,1] | difference([2]) }} {{ [3,1,2,1] | intersect([1,3]) }} {{ [3,1] | union([1,4]) }}"
            ),
            "[1, 3] [1, 3] [1, 3, 4]"
        );
        assert_eq!(
            text("{{ [1,[2,[3,[4]]]] | flatten }} {{ [1,[2,[3,[4]]]] | flatten(levels=1) }}"),
            "[1, 2, 3, 4] [1, 2, [3, [4]]]"
        );
        assert_eq!(
            text("{{ \"it's a b\" | quote }} {{ '' | quote }} {{ 'plain' | quote }}"),
            r#"'it'"'"'s a b' '' plain"#
        );
        assert_eq!(text("{{ 'a.b*c[d]' | regex_escape }}"), r"a\.b\*c\[d\]");
        assert_eq!(
            text("{{ 'volant' | to_uuid }}"),
            "69744a58-016b-51b4-91fb-2b5aaa59c628"
        );
        assert_eq!(
            text(
                "{{ 'x' | type_debug }} {{ 1 | type_debug }} {{ [1] | type_debug }} {{ {} | type_debug }} {{ none | type_debug }} {{ true | type_debug }} {{ 1.5 | type_debug }}"
            ),
            "str int list dict NoneType bool float"
        );
    }
    {
        let vars =
            crate::value::json!({"managed": "Ansible managed", "two": "two\nlines", "x": "x"});
        let r = |t: &str| render(t, vars.clone()).unwrap();
        assert_eq!(r("{{ managed | comment }}"), "#\n# Ansible managed\n#");
        assert_eq!(r("{{ two | comment('c') }}"), "//\n// two\n// lines\n//");
        assert_eq!(r("{{ x | comment(decoration='; ') }}"), ";\n; x\n;");
        // The block styles, and the parameters the port reads, from `core.py` itself.
        assert_eq!(r("{{ x | comment('cblock') }}"), "/*\n *\n * x\n *\n */");
        assert_eq!(r("{{ x | comment('xml') }}"), "<!--\n -\n - x\n -\n-->");
        assert_eq!(r("{{ x | comment('erlang') }}"), "%\n% x\n%");
        assert_eq!(
            r("{{ x | comment(prefix='', postfix_count=2, beginning='>>', end='<<') }}"),
            ">>\n# x\n#\n#\n<<"
        );
        let err = render("{{ x | comment('pascal') }}", vars).unwrap_err();
        assert!(err.contains("Invalid style 'pascal'."), "{err}");
    }
    {
        let r = |t: &str| render(t, crate::value::json!({})).unwrap();
        assert_eq!(
            r("{{ ['b','a','b'] | union(['c','a']) | sort }}"),
            crate::value::json!(["a", "b", "c"])
        );
        assert_eq!(
            r("{{ ['b','a'] | difference(['a']) }}"),
            crate::value::json!(["b"])
        );
        // A list of lists is not hashable, and the reference falls back to the input's order.
        assert_eq!(
            r("{{ [[1], [2]] | intersect([[2]]) }}"),
            crate::value::json!([[2]])
        );
    }
    {
        let r = |t: &str| render(t, crate::value::json!({})).unwrap();
        assert_eq!(
            r("{{ [1, none, 'None', 'null', [2, none]] | flatten }}"),
            crate::value::json!([1, 2])
        );
        assert_eq!(
            r("{{ [1, none, [2]] | flatten(skip_nulls=false) }}"),
            crate::value::json!([1, null, 2])
        );
        assert_eq!(
            r("{{ [1, [2]] | flatten(levels=0) }}"),
            crate::value::json!([1, [2]])
        );
    }
    {
        let vars = crate::value::json!({
            "doc": "a: 1\nb: [x, y]",
            "bad": "a: [1",
            "two": "a: 1\n---\nb: 2\n",
        });
        assert_eq!(
            render("{{ doc | from_yaml }}", vars.clone()).unwrap(),
            crate::value::json!({"a": 1, "b": ["x", "y"]})
        );
        assert!(
            render("{{ two | from_yaml }}", vars.clone())
                .unwrap_err()
                .contains("from_yaml: expected a single document in the stream"),
        );
        assert!(
            render("{{ bad | from_yaml }}", vars)
                .unwrap_err()
                .contains("from_yaml: invalid YAML"),
        );
        assert_eq!(
            render("{{ none | from_yaml }}", crate::value::json!({})).unwrap(),
            crate::value::Value::Null
        );
    }
    {
        assert_eq!(
            text("{{ 'a@b%c+d=e:f,g.h/i-j_k' | quote }}"),
            "a@b%c+d=e:f,g.h/i-j_k"
        );
        assert_eq!(text("{{ none | quote }}"), "''");
        assert_eq!(text("{{ 'é' | quote }}"), "'é'");
        assert_eq!(text("{{ 'a b-c_d' | regex_escape }}"), r"a\ b\-c_d");
        assert_eq!(
            text("{{ 'a.b[c]^$*+' | regex_escape('posix_basic') }}"),
            r"a\.b\[c\]\^\$\*+"
        );
        assert_eq!(
            text("{{ 'a.b[c]^$*+?|(x){1}-' | regex_escape('posix_extended') }}"),
            r"a\.b\[c\]\^\$\*\+\?\|\(x\)\{1\}-"
        );
    }
    {
        use crate::value::json;
        let render = |text: &str| render(text, json!({}));
        assert_eq!(
            render("{{ (nope | default(none)) is none }}"),
            Ok(json!(true))
        );
        assert_eq!(render("{{ nope | default(none) }}"), Ok(json!(null)));
        assert_eq!(render("{{ nope | default }}"), Ok(json!("")));
        assert_eq!(render("{{ '' | default('x', true) }}"), Ok(json!("x")));
        assert_eq!(render("{{ '' | default('x') }}"), Ok(json!("")));
    }
}

/// `b64decode`, `to_uuid` and an unknown or wrongly aliased filter fail naming what was wrong.
#[test]
fn a_bad_filter_call_fails_naming_what_was_wrong() {
    {
        let err = render("{{ 'not base64!' | b64decode }}", crate::value::json!({})).unwrap_err();
        assert!(err.contains("b64decode"), "{err}");
        // Whitespace is skipped, as `base64.b64decode` does without `validate=True`.
        assert_eq!(text("{{ 'YWJj ' | b64decode }}"), "abc");
        assert_eq!(text("{{ ' YW\tJj\n' | b64decode }}"), "abc");
        assert_eq!(text("{{ 'YWI_Pg==' | b64decode(urlsafe=true) }}"), "ab?>");
        assert_eq!(text("{{ 'ab?>' | b64encode(urlsafe=true) }}"), "YWI_Pg==");
        let err = render(
            "{{ 'x' | to_uuid(namespace='bogus') }}",
            crate::value::json!({}),
        )
        .unwrap_err();
        assert!(
            err.contains("Invalid value 'bogus' for 'namespace'"),
            "{err}"
        );
        // The namespace in any spelling `uuid.UUID` reads: braces, `urn:uuid:`, no hyphens.
        assert_eq!(
            text("{{ 'volant' | to_uuid(namespace='{361e6d51faec444a9079341386da8e2e}') }}"),
            "69744a58-016b-51b4-91fb-2b5aaa59c628"
        );
    }
    {
        let t = templar();
        let err = t
            .render("{{ 1 | some_unknown_filter }}", &crate::value::Map::new())
            .unwrap_err();
        assert!(err.0.contains("some_unknown_filter"), "{err}");
    }
    {
        let err = render(
            "{{ 'x' | ansible.builtin.ipwrap }}",
            crate::value::json!({}),
        )
        .unwrap_err();
        assert!(err.contains("unknown filter"), "{err}");
    }
}

/// `ipwrap` brackets an IPv6 address before its prefix and leaves anything else, or a prefix that
/// does not parse, alone.
#[test]
fn ipwrap_brackets_ipv6_and_nothing_else() {
    {
        assert_eq!(
            render(
                "{{ ['192.0.2.1', '2001:db8::1', 'example.org', '192.0.2.0/24', '2001:db8::/64', ''] | ansible.utils.ipwrap }}",
                crate::value::json!({})
            )
            .unwrap(),
            crate::value::json!([
                "192.0.2.1",
                "[2001:db8::1]",
                "example.org",
                "192.0.2.0/24",
                "[2001:db8::]/64",
                ""
            ])
        );
        assert_eq!(
            text("{{ '2001:db8::1' | ansible.utils.ipwrap }}"),
            "[2001:db8::1]"
        );
        assert_eq!(text("{{ 'host1' | ansible.utils.ipwrap }}"), "host1");
        assert_eq!(
            text("{{ '192.0.2.1' | ansible.utils.ipwrap }}"),
            "192.0.2.1"
        );
        let err = render("{{ 42 | ansible.utils.ipwrap }}", crate::value::json!({})).unwrap_err();
        assert!(
            err.contains(
                "The filter plugin 'ansible.utils.ipwrap' failed: Unrecognized type <<class 'int'>> for ipwrap filter <value>"
            ),
            "{err}"
        );
    }
    {
        assert_eq!(
            text("{{ '2001:db8::/129' | ansible.utils.ipwrap }}"),
            "2001:db8::/129"
        );
        assert_eq!(
            text("{{ '2001:db8::/abc' | ansible.utils.ipwrap }}"),
            "2001:db8::/abc"
        );
        // 128 itself, the last valid one, still wraps.
        assert_eq!(
            text("{{ '2001:db8::/128' | ansible.utils.ipwrap }}"),
            "[2001:db8::]/128"
        );
    }
}

/// One expression per name the k3s-ansible roles call, as the reference answered, and the
/// `ansible.builtin` alias of a filter and a test.
#[test]
#[expect(clippy::too_many_lines)]
fn every_name_k3s_ansible_calls_answers_under_its_alias_too() {
    {
        use crate::value::json;
        let rows = [
            (
                "{{ '2001:db8::1' | ansible.utils.ipwrap }}",
                json!("[2001:db8::1]"),
            ),
            ("{{ 'YWJj' | b64decode }}", json!("abc")),
            ("{{ '/a/b/c.tar' | basename }}", json!("c.tar")),
            ("{{ 'yes' | bool }}", json!(true)),
            (
                "{{ {'a': 1} | combine({'b': 2}) }}",
                json!({"a": 1, "b": 2}),
            ),
            ("{{ missing | default('d') }}", json!("d")),
            ("{{ ['x', 'y'] | first }}", json!("x")),
            ("{{ [[1], [1, 2]] | flatten }}", json!([1, 1, 2])),
            ("{{ 'a: 1' | from_yaml }}", json!({"a": 1})),
            ("{{ [1, 2] | length }}", json!(2)),
            ("{{ 'ab' | list }}", json!(["a", "b"])),
            ("{{ [{'a': 1}] | map(attribute='a') | list }}", json!([1])),
            ("{{ '10.0.0.1' | regex_escape }}", json!(r"10\.0\.0\.1")),
            ("{{ 'abc' | regex_replace('b', '') }}", json!("ac")),
            (
                "{{ 'k3s version v1.2.3' | regex_search('v[0-9.]+') }}",
                json!("v1.2.3"),
            ),
            (
                "{{ [{'s': {'e': true}, 'i': 1}, {'s': {'e': false}, 'i': 2}] | selectattr('s.e') | map(attribute='i') | list }}",
                json!([1]),
            ),
            (
                "{{ [{'d': 1}, {}] | selectattr('d', 'defined') | map(attribute='d') | list }}",
                json!([1]),
            ),
            ("{{ 'a,b' | split(',') }}", json!(["a", "b"])),
            ("{{ 1 | string }}", json!("1")),
            ("{{ true | ternary('t', 'f') }}", json!("t")),
            ("{{ {'a': 1} | to_nice_yaml }}", json!("a: 1\n")),
            ("{{ ' x ' | trim }}", json!("x")),
            ("{{ [1, 1, 2] | unique | list }}", json!([1, 2])),
            (
                "{{ ['a', 'b'] | map('extract', {'a': 1, 'b': 2}) | list }}",
                json!([1, 2]),
            ),
            (
                "{{ 'k3s version v1.30.2+k3s1 (abc)'.split(' ')[2] }}",
                json!("v1.30.2+k3s1"),
            ),
            ("{{ 'a b  c'.split() | length }}", json!(3)),
            ("{{ missing is defined }}", json!(false)),
            ("{{ false is false }}", json!(true)),
            ("{{ 'Archlinux' is match('Arch') }}", json!(true)),
            ("{{ 'aarch64' is search('arch') }}", json!(true)),
            ("{{ missing is undefined }}", json!(true)),
            ("{{ '2.19.12' is version('2.15', '>=') }}", json!(true)),
            (
                "{{ '2.19.12' is version_compare('2.15', '>=') }}",
                json!(true),
            ),
            (
                "{{ 'v1.30.2+k3s1' is version('v1.31.0+k3s1', '<') }}",
                json!(true),
            ),
            (
                "{{ 'v1.31.0+k3s1' is version('v1.31.0+k3s1', '<=') }}",
                json!(true),
            ),
            (
                "{{ '6.8.0-45-generic' is version('6.18', '>=') }}",
                json!(false),
            ),
            ("{{ '1.8.7' is version('1.8.5', '<') }}", json!(false)),
        ];
        let failed: Vec<String> = rows
            .iter()
            .filter_map(|(expr, want)| match render(expr, json!({})) {
                Ok(got) if &got == want => None,
                other => Some(format!("{expr} -> {other:?}")),
            })
            .collect();
        assert!(failed.is_empty(), "{failed:#?}");
    }
    {
        assert_eq!(
            render(
                "{{ missing | ansible.builtin.default('y') }}",
                crate::value::json!({})
            )
            .unwrap(),
            crate::value::json!("y")
        );
        assert_eq!(
            render(
                "{{ 'a b' is ansible.builtin.match('a') }}",
                crate::value::json!({})
            )
            .unwrap(),
            crate::value::json!(true)
        );
    }
}

/// `extract`'s vectors, each produced by ansible-core 2.19.12 on localhost.
#[test]
fn extract_reads_container_item_then_each_more_key() {
    use crate::value::json;
    let r = |t: &str| render(t, json!({}));
    assert_eq!(
        r("{{ 'a' | extract({'a': {'x': {'y': 5} } }, ['x', 'y']) }}"),
        Ok(json!(5))
    );
    assert_eq!(
        r("{{ 'a' | extract({'a': {'xy': 7} }, 'xy') }}"),
        Ok(json!(7))
    );
    assert_eq!(r("{{ 'a' | extract({'a': 7}, none) }}"), Ok(json!(7)));
    assert_eq!(
        r("{{ [0, 2] | map('extract', ['p', 'q', 'r']) | list }}"),
        Ok(json!(["p", "r"]))
    );
    assert_eq!(
        r("{{ 'z' | extract({'a': 1}) | default('none') }}"),
        Ok(json!("none"))
    );
    assert_eq!(
        r("{{ 'z' | extract({'a': 1}, ['x', 'y']) | default('none') }}"),
        Ok(json!("none"))
    );
    assert_eq!(
        r("{{ 'a' | extract({'a': {'x': 1} }, ['nope', 'y']) | default('none') }}"),
        Ok(json!("none"))
    );
    assert_eq!(
        r("{{ 'z' | extract({'a': 1}) is defined }}"),
        Ok(json!(false))
    );
    // The reference: `object of type 'dict' has no attribute 'z'`, as an undefined variable.
    let err = r("{{ 'z' | extract({'a': 1}) }}").unwrap_err();
    assert!(err.starts_with(super::super::UNDEFINED), "{err}");
    // An undefined `morekeys` is a key that cannot be read, not an omitted argument: the
    // reference fails `'missing' is undefined` bare, and `default` catches it.
    let err = r("{{ 'a' | extract({'a': 1}, missing) }}").unwrap_err();
    assert_eq!(err, "'missing' is undefined");
    assert_eq!(
        r("{{ 'a' | extract({'a': 1}, missing) | default('d') }}"),
        Ok(json!("d"))
    );
    // The reference: `extract() takes from 3 to 4 positional arguments but 5 were given`.
    let err = r("{{ 'a' | extract({'a': 1}, 'x', 'y') }}").unwrap_err();
    assert!(err.contains("too many arguments"), "{err}");
    assert_eq!(
        r("{{ 'a' | ansible.builtin.extract({'a': 3}) }}"),
        Ok(json!(3))
    );
}

/// Measured on ansible-core 2.19.12 (Python 3.13): the groups of `re.findall`, the empty matches
/// of `re.sub`, a literal `$` in a replacement, and the arguments in their Python order.
#[test]
fn the_regex_filters_return_what_python_re_returned() {
    let rows = [
        (
            "{{ 'a1b2' | regex_findall('([a-z])[0-9]') }}",
            crate::value::json!(["a", "b"]),
        ),
        (
            "{{ 'a1b2' | regex_findall('([a-z])([0-9])') }}",
            crate::value::json!([["a", "1"], ["b", "2"]]),
        ),
        (
            "{{ 'a1b2' | regex_findall('((a)|(b))[0-9]') }}",
            crate::value::json!([["a", "a", ""], ["b", "", "b"]]),
        ),
        (
            "{{ 'ab12' | regex_findall('[a-z]*') }}",
            crate::value::json!(["ab", "", "", ""]),
        ),
        (
            "{{ 'aAbB' | regex_findall('([a-z])', false, true) }}",
            crate::value::json!(["a", "A", "b", "B"]),
        ),
        (
            "{{ 'abc' | regex_replace('b*', '-') }}",
            crate::value::json!("-a--c-"),
        ),
        (
            "{{ 'ab' | regex_replace('(a)', '$1') }}",
            crate::value::json!("$1b"),
        ),
        (
            "{{ 'aab' | regex_replace('a', 'x', count=1) }}",
            crate::value::json!("xab"),
        ),
        (
            "{{ 'ab' | regex_search('(a)|(b)', '\\1', '\\2') }}",
            crate::value::json!(["a", null]),
        ),
        (
            "{{ 12321 | regex_replace('2', 'x') }}",
            crate::value::json!("1x3x1"),
        ),
        (
            "{{ 'a{,1}' | regex_replace('a{,1}', 'x') }}",
            crate::value::json!("xx{x,x1x}x"),
        ),
        (
            "{{ 'ab' | regex_replace('[[:alpha:]]', 'x') }}",
            crate::value::json!("ab"),
        ),
    ];
    for (template, want) in rows {
        assert_eq!(
            render(template, crate::value::json!({})),
            Ok(want),
            "{template}"
        );
    }
}

/// Python syntax the engine lacks is refused by the construct's name, not answered wrongly.
/// The rows in `cases.yml` cover what both engines run.
#[test]
fn a_pattern_without_a_rust_counterpart_is_refused_by_name() {
    let rows = [
        (
            "{{ 'ab' | regex_replace('a++', 'x') }}",
            "possessive quantifier",
        ),
        (
            "{{ 'ab' | regex_replace('a{1,2}+', 'x') }}",
            "possessive quantifier",
        ),
        (
            "{{ 'ab' | regex_findall('(a)?(?(1)b|c)') }}",
            "conditional group",
        ),
        (
            "{{ 'ab' | regex_replace('\\N{LATIN SMALL LETTER A}', 'x') }}",
            "'\\N{name}'",
        ),
        ("{{ 'ab' | regex_replace('(?a)\\w', 'x') }}", "'(?a)'"),
        ("{{ 'ab' | regex_replace('(?x:a b)', 'x') }}", "'(?x:'"),
        ("{{ 'aaa' | regex_findall('a*?') }}", "lazy repeat"),
        ("{{ 'ab' | regex_findall('|ab') }}", "empty alternative"),
        (
            "{{ t | regex_search('b=2$') }}",
            "'$' before the final newline",
        ),
    ];
    for (template, construct) in rows {
        let vars = crate::value::json!({"t": "a=1\nb=2\n"});
        let err = render(template, vars).unwrap_err();
        assert!(
            err.contains("unsupported regular expression") && err.contains(construct),
            "{template}: {err}"
        );
    }
    // Python refuses these too, and says where.
    for (template, reason) in [
        (
            "{{ 'ab' | regex_findall('(') }}",
            "missing ), unterminated subpattern",
        ),
        ("{{ 'ab' | regex_findall('a**') }}", "multiple repeat"),
        ("{{ 'ab' | regex_findall('*a') }}", "nothing to repeat"),
        ("{{ 'ab' | regex_findall('[b-a]') }}", "bad character range"),
        ("{{ 'ab' | regex_findall('\\e') }}", "bad escape \\e"),
        (
            "{{ 'ab' | regex_findall('(?<n>a)') }}",
            "unknown extension ?<",
        ),
        (
            "{{ 'ab' | regex_findall('a(?i)b') }}",
            "global flags not at the start",
        ),
        ("{{ 'ab' | regex_findall('b\\z') }}", "bad escape \\z"),
        ("{{ 'ab' is regex('(') }}", "unterminated subpattern"),
    ] {
        let err = render(template, crate::value::json!({})).unwrap_err();
        assert!(err.contains(reason), "{template}: {err}");
    }
}

/// Python refuses a decimal text of more than 4300 digits, and the filter answers its default.
/// Past that size a power of two base is exact in Python and answers the default here.
#[test]
fn int_refuses_a_text_past_the_digit_limit() {
    let nines = |count: usize| format!("{{{{ '{}' | int(default=-1) }}}}", "9".repeat(count));
    assert_eq!(text(&nines(4301)), "-1");
    assert_eq!(text(&nines(4300)), "9".repeat(4300));
    let hex = format!(
        "{{{{ '{}' | int(base=16, default=-1) }}}}",
        "f".repeat(4301)
    );
    assert_eq!(text(&hex), "-1");
}

/// `int` strips the spaces Python's `int()` and `float()` strip, not the separators `\x1c` to
/// `\x1f`, and words a bad call as `do_int()` does. Measured on ansible-core 2.19.12.
#[test]
fn int_strips_and_refuses_as_python_does() {
    for (template, out) in [
        ("{{ '\x0b12\x0c' | int }}", "12"),
        ("{{ '\u{3000}12' | int }}", "12"),
        ("{{ ' \x1c12\x1f' | int }}", "0"),
        ("{{ '\x1c1.5' | int(default=4) }}", "4"),
    ] {
        assert_eq!(text(template), out, "{template}");
    }
    for (template, reason) in [
        (
            "{{ '1' | int(foo=1) }}",
            "do_int() got an unexpected keyword argument 'foo'",
        ),
        (
            "{{ '1' | int(1, 2, 3) }}",
            "do_int() takes from 1 to 3 positional arguments but 4 were given",
        ),
        (
            "{{ '1' | int(4, default=5) }}",
            "do_int() got multiple values for argument 'default'",
        ),
    ] {
        let err = render(template, crate::value::json!({})).unwrap_err();
        assert!(err.contains(reason), "{template}: {err}");
    }
}

/// `subelements` pairs each element with each value its path reaches, as tuples, and refuses a
/// path through something that is not a mapping in the reference's words.
#[test]
fn subelements_gives_tuples_and_the_references_errors() {
    let vars = crate::value::json!({"d": [{"n": "a", "g": ["x", "y"]}]});
    let map = vars.as_object().unwrap();
    let t = crate::template::Templar::new(PathBuf::new());
    assert_eq!(
        t.render(
            "{{ (d | subelements('g')) == [(d[0], 'x'), (d[0], 'y')] }}",
            map
        )
        .unwrap(),
        crate::value::json!(true)
    );
    for (path, want) in [
        (
            "['g', 'k']",
            "the key 'k' should point to a dictionary, got ['x', 'y']: list indices must be \
             integers or slices, not str",
        ),
        (
            "'n.k'",
            "the key 'k' should point to a dictionary, got 'a': string indices must be integers, \
             not 'str'",
        ),
        (
            "3",
            "subelements must be a list or a string, got <class 'int'>",
        ),
        (
            "[]",
            "Subelements in the object must be a list, got <class \
             'ansible._internal._templating._lazy_containers._AnsibleLazyTemplateDict'>. A list \
             cannot be extracted, because subelements is empty.",
        ),
    ] {
        let err = t
            .render(&format!("{{{{ d | subelements({path}) }}}}"), map)
            .unwrap_err();
        assert!(err.0.contains(want), "{}", err.0);
    }
}

/// The fixture of ansible-core's own `filter_encryption` target: a salt makes the text fixed.
#[test]
fn a_salted_vault_gives_ansible_s_text() {
    let want = "$ANSIBLE_VAULT;1.2;AES256;filter_default\n\
        33370a34333734353636633035656232613935353432656132646533346233326431346232616261\n\
        6133383034376566366261316365633931356133633337396363370a376664386236313834326561\n\
        6338373864623763613165366636633031303739\n";
    assert_eq!(text("{{ 'secret' | vault('test', salt=7) }}"), want);
}

/// Measured on ansible-core 2.19.12: what each expression gives inside a text.
#[rstest::rstest]
#[case::nice_json_without_indent("{{ {'a': 1} | to_nice_json(indent=None) }}", r#"{"a": 1}"#)]
#[case::env_default_none("[{{ lookup('env', 'VOLANT_NOPE_1730', default=none) }}]", "[]")]
#[case::list_is_one_argument("{{ '%s' % [1, 2] }}", "[1, 2]")]
#[case::tuple_is_the_arguments("{{ '%s %s' % (1, 2) }}", "1 2")]
#[case::format_real("[{{ '{0.real}'.format(1) }}]", "[1]")]
#[case::format_imag("[{{ '{0.imag}'.format(1) }}]", "[0]")]
#[case::format_class("{{ '{0.__class__}'.format('s') }}", "<class 'str'>")]
#[case::selectattr_defined(
    "[{{ users | selectattr('k', 'defined') | list }}]",
    "[[{'a': 1, 'k': 2}]]"
)]
#[case::attr_reads_no_key("[{{ {'a': 1} | attr('a') is defined }}]", "[False]")]
#[case::attr_reads_a_method(
    "{{ {'a': 1} | attr('items') is callable }} {{ 'x' | attr('upper') is callable }}",
    "True True"
)]
#[case::attr_method_runs(
    "{{ ('x' | attr('upper'))() }} {{ ([3, 1] | attr('index'))(1) }}",
    "X 1"
)]
#[case::dotted_method(
    "{{ {'a': 1}.items is callable }} {{ (1.5).is_integer() }}",
    "True False"
)]
#[case::method_type("{{ 'x' | attr('upper') | type_debug }}", "builtin_function_or_method")]
#[case::plain_not_callable("{{ 1 is callable }} {{ {} is callable }}", "False False")]
fn expressions_read_as_ansible_core(#[case] text: &str, #[case] want: &str) {
    let users = crate::value::json!({"users": [{"a": 1, "k": 2}, {"a": 3}]});
    let got = render(text, users).map(|v| match v {
        crate::value::Value::String(s) => s.to_string(),
        other => other.to_string(),
    });
    assert_eq!(got.as_deref(), Ok(want), "{text}");
}

/// Measured on ansible-core 2.19.12: what each expression fails with.
#[rstest::rstest]
#[case::selectattr_missing(
    "{{ users | selectattr('k') | list }}",
    "object of type 'dict' has no attribute 'k'"
)]
#[case::rejectattr_missing(
    "{{ users | rejectattr('k') | list }}",
    "object of type 'dict' has no attribute 'k'"
)]
#[case::selectattr_test(
    "{{ users | selectattr('k', 'equalto', 2) | list }}",
    "object of type 'dict' has no attribute 'k'"
)]
#[case::selectattr_dunder(
    "{{ users | selectattr('__class__') | list }}",
    "access to attribute '__class__' of '_AnsibleLazyTemplateDict' object is unsafe."
)]
#[case::attr_key(
    "{{ {'a': 1} | attr('a') }}",
    "object of type 'dict' has no attribute 'a'"
)]
#[case::vault_int(
    "{{ 1 | vault('pw') }}",
    "Can only vault strings, instead we got <class 'int'>."
)]
#[case::method_is_no_result(
    "{{ 'x' | attr('upper') }}",
    "Type 'builtin_function_or_method' is unsupported for variable storage."
)]
fn expressions_fail_as_ansible_core(#[case] text: &str, #[case] want: &str) {
    let users = crate::value::json!({"users": [{"a": 1, "k": 2}, {"a": 3}]});
    let got = render(text, users).expect_err(text);
    assert!(got.contains(want), "{text}: {got}");
}
