// SPDX-License-Identifier: GPL-3.0-or-later
use crate::testing::{scratch, templar};

use crate::value::{Map, Value};

use super::*;

/// A managed host's value lands in the file as text and is never rendered again.
#[test]
fn a_host_value_in_a_template_is_written_as_text() {
    let marker_guard = scratch();
    let marker = marker_guard.path().join("marker");
    let payload = format!("{{{{ lookup('pipe', 'touch {}') }}}}", marker.display());
    let mut map = crate::tags::Tagged::default();
    map.insert_from_host("motd".into(), Value::from(payload.clone()));
    let vars = Vars::from(&map);
    let out = templar()
        .render_file("banner: {{ motd }}\n", vars, &FileRender::default())
        .unwrap();
    assert_eq!(out, format!("banner: {payload}\n"));
    assert!(
        !marker.exists(),
        "the host's template ran on the controller"
    );
}

/// Even an author value is not rendered twice: `{% raw %}` writes its braces, measured on
/// ansible-core 2.19.12 (`{{ literal }}` in the rendered file).
#[test]
fn a_rendered_file_is_never_rendered_again() {
    let out = templar()
        .render_file(
            "{% raw %}{{ literal }}{% endraw %}\n",
            &Map::new(),
            &FileRender::default(),
        )
        .unwrap();
    assert_eq!(out, "{{ literal }}\n");
}

const OPTS: &str = "top\n  {% if true %}\n  in\n  {% endif %}\nend\n";

/// The four shapes measured on the reference with this very template.
#[test]
fn the_template_module_s_options_are_the_reference_s() {
    let r = |o: FileRender| templar().render_file(OPTS, &Map::new(), &o).unwrap();
    assert_eq!(r(FileRender::default()), "top\n    in\n  end\n");
    assert_eq!(
        r(FileRender {
            lstrip_blocks: true,
            ..Default::default()
        }),
        "top\n  in\nend\n"
    );
    assert_eq!(
        r(FileRender {
            trim_blocks: false,
            ..Default::default()
        }),
        "top\n  \n  in\n  \nend\n"
    );
    assert_eq!(
        r(FileRender {
            newline_sequence: "\r\n".into(),
            ..Default::default()
        }),
        "top\r\n    in\r\n  end\r\n"
    );
}

/// The final newline of the file survives a render that emits text.
#[test]
fn the_final_newline_is_kept() {
    let r = |t: &str| {
        templar()
            .render_file(t, &Map::new(), &FileRender::default())
            .unwrap()
    };
    assert_eq!(r("a"), "a");
    assert_eq!(r("a\n\n"), "a\n\n");
    assert_eq!(r("\n\n"), "\n\n");
    assert_eq!(r("{% if true %}x{% endif %}\n\n"), "x\n\n");
    assert_eq!(r("{% raw %}a\n{% endraw %}\n\n"), "a\n\n");
}

/// Jinja2's lexer rewrites every `\r\n` and lone `\r` in the source to `\n` before it ever sees
/// the template; minijinja does not.
#[test]
fn the_source_s_own_crlf_is_normalised_like_the_reference() {
    assert_eq!(
        templar()
            .render_file("{{ 1 }} x\r\ny\r\n", &Map::new(), &FileRender::default())
            .unwrap(),
        "1 x\ny\n"
    );
    assert_eq!(
        templar()
            .render_file(
                "{{ 1 }} x\r\ny\r\n",
                &Map::new(),
                &FileRender {
                    newline_sequence: "\r\n".into(),
                    ..Default::default()
                }
            )
            .unwrap(),
        "1 x\r\ny\r\n"
    );
    // The reference counts trailing newlines on the raw text, not the normalised copy: a
    // trailing `\r\n\r\n` is one `\n` run broken by a `\r`, not two.
    assert_eq!(
        templar()
            .render_file("{{ 1 }}x\r\n\r\n", &Map::new(), &FileRender::default())
            .unwrap(),
        "1x\n"
    );
}

/// A render that emits nothing is `None` to ansible-core 2.19.12, which adds no trailing newline:
/// the file is empty. A render that emits text, even empty text, gets them back.
#[rstest::rstest]
#[case::false_if("{% if false %}x{% endif %}\n", "")]
#[case::set("{% set a = 1 %}\n", "")]
#[case::comment("{# c #}\n", "")]
#[case::comment_two_lines("{# c #}\n\n", "")]
#[case::raw("{% raw %}{% endraw %}\n", "")]
#[case::empty_loop("{% for i in [] %}x{% endfor %}\n", "")]
#[case::text_left("{% if false %}x{% endif %}\n\n\n", "\n\n\n")]
#[case::empty_expression("{{ '' }}\n", "\n")]
#[case::leading_newline("\n{% if false %}x{% endif %}\n", "\n")]
fn a_render_that_emits_nothing_adds_no_newline(#[case] text: &str, #[case] want: &str) {
    let got = templar()
        .render_file(text, &Map::new(), &FileRender::default())
        .unwrap();
    assert_eq!(got, want, "{text:?}");
}

fn syntax(parts: [&str; 6]) -> Syntax {
    let [
        variable_start,
        variable_end,
        block_start,
        block_end,
        comment_start,
        comment_end,
    ] = parts.map(String::from);
    Syntax {
        variable_start,
        variable_end,
        block_start,
        block_end,
        comment_start,
        comment_end,
        ..Syntax::default()
    }
}

/// Every row was written by `template` of ansible-core 2.19.12 with `x: val`, `items: [1, 2]` and
/// the delimiters of the row; the other four stay `{{ }}`, `{% %}`, `{# #}`.
#[test]
#[expect(clippy::too_many_lines)]
fn custom_delimiters_read_a_template_as_the_reference_does() {
    const D: [&str; 6] = ["{{", "}}", "{%", "%}", "{#", "#}"];
    let vars = crate::value::json!({"x": "val", "items": [1, 2]});
    let Value::Object(vars) = vars else {
        unreachable!()
    };
    let all = syntax(["[[", "]]", "[%", "%]", "[#", "#]"]);
    let vs = syntax(["[[", "]]", "{%", "%}", "{#", "#}"]);
    for (text, syn, want) in [
        (
            "<! x }} and {{ x }}\n",
            syntax(["<!", D[1], D[2], D[3], D[4], D[5]]),
            "val and {{ x }}\n",
        ),
        (
            "{% if true %>yes{% endif %>\n",
            syntax([D[0], D[1], D[2], "%>", D[4], D[5]]),
            "yes\n",
        ),
        (
            "a<# c #>b{# d #}c\n",
            syntax([D[0], D[1], D[2], D[3], "<#", D[5]]),
            "ac\n",
        ),
        (
            "a{# c #>b\n",
            syntax([D[0], D[1], D[2], D[3], D[4], "#>"]),
            "ab\n",
        ),
        (
            "[[ x ]] [% if true %]y[% endif %] [# c #] {{ x }} {% if 1 %}z{% endif %}\n",
            all.clone(),
            "val y  {{ x }} {% if 1 %}z{% endif %}\n",
        ),
        (
            "<!! x !!> @@ if true @@ y @@ endif @@\n",
            syntax(["<!!", "!!>", "@@", "@@", D[4], D[5]]),
            "val  y \n",
        ),
        ("[[ x ]] [[ [1,2][0] ]]\n", vs.clone(), "val 1\n"),
        (
            "[[ items[0]]] [[ {'a': [1]}['a'][0]]]\n",
            vs.clone(),
            "1 1\n",
        ),
        (
            "$( (1+2)*3 ) $( x|upper ) {{ x }}\n",
            syntax(["$(", ")", D[2], D[3], D[4], D[5]]),
            "9 VAL {{ x }}\n",
        ),
        (
            "<% if true %>y<% endif %> {{ x }}\n",
            syntax([D[0], D[1], "<%", "%>", D[4], D[5]]),
            "y val\n",
        ),
        (
            "a{* c *}b {# not comment #}\n",
            syntax([D[0], D[1], D[2], D[3], "{*", "*}"]),
            "ab {# not comment #}\n",
        ),
        (
            "{# if true #}y{# endif #} {* c *}\n",
            syntax([D[0], D[1], "{#", "#}", "{*", "*}"]),
            "y \n",
        ),
        (
            "v=${ {'a': {'b': 2}}['a']['b'] } ${ x }\n",
            syntax(["${", "}", D[2], D[3], D[4], D[5]]),
            "v=2 val\n",
        ),
        (
            "[[ \"]]\" ]] [[ 'a]]b' ]] [[ '[[' ]] [[ \"{{\" ]]\n",
            vs.clone(),
            "]] a]]b [[ {{\n",
        ),
        ("[% set s = '%]' %][[ s ]]\n", all.clone(), "%]\n"),
        (
            "[% raw %][[ x ]] [% if %] [% endraw %] [[ x ]]\n",
            all.clone(),
            "[[ x ]] [% if %]  val\n",
        ),
        ("{% raw %}[[ x ]]{% endraw %}\n", vs.clone(), "[[ x ]]\n"),
        (
            "{{ x }} [[ x ]] {% if 1 %}q{% endif %} {# c #}\n",
            vs.clone(),
            "{{ x }} val q \n",
        ),
        (
            "a\n  [%- if true -%]\n  b\n  [%- endif -%]\n  c [[- x -]]  d\n",
            all.clone(),
            "abcvald\n",
        ),
        (
            "a\n[% if true %]\nb\n[% endif %]\nc\n",
            all.clone(),
            "a\nb\nc\n",
        ),
        (
            "[% for i in items %][[ i ]],[% endfor %]\n",
            all.clone(),
            "1,2,\n",
        ),
        (
            "[[ nope | default('d') ]] [[ x | upper ]]\n",
            vs.clone(),
            "d VAL\n",
        ),
        ("[[x]][[ x]][[x ]]\n", vs.clone(), "valvalval\n"),
        (
            "<!! x !!> ,\n",
            syntax(["<!!", "!!>", D[2], D[3], D[4], D[5]]),
            "val ,\n",
        ),
        (
            "\\BLOCK{for i in items}\\VAR{i},\\BLOCK{endfor}\\#{c}\n",
            syntax(["\\VAR{", "}", "\\BLOCK{", "}", "\\#{", "}"]),
            "1,2,\n",
        ),
    ] {
        let options = FileRender {
            syntax: syn,
            ..Default::default()
        };
        assert_eq!(
            templar().render_file(text, &*vars, &options).unwrap(),
            want,
            "{text:?}"
        );
    }
}

/// A start string the text does not hold makes it plain text: measured, it is written as it is,
/// line ends and a missing final newline included, and `newline_sequence` does not touch it.
#[test]
fn a_text_without_a_start_string_is_written_as_it_is() {
    let vs = FileRender {
        syntax: syntax(["[[", "]]", "[%", "%]", "[#", "#]"]),
        newline_sequence: "\r".into(),
        ..Default::default()
    };
    let r = |t: &str, o: &FileRender| templar().render_file(t, &Map::new(), o).unwrap();
    assert_eq!(r("a\r\nb\r\n", &FileRender::default()), "a\r\nb\r\n");
    assert_eq!(r("a\rb\r", &FileRender::default()), "a\rb\r");
    assert_eq!(r("{{ x }}\r\n{# c #}", &vs), "{{ x }}\r\n{# c #}");
    assert_eq!(r("plain\n\n\n", &FileRender::default()), "plain\n\n\n");
}

/// The newline sequence of a `#jinja2:` line turns the template's own line ends; the ones the
/// reference appends to keep the final newline are the task's.
#[test]
fn a_header_s_newline_sequence_and_the_task_s_are_two_things() {
    let r = |t: &str, seq: &str| {
        let o = FileRender {
            newline_sequence: seq.into(),
            ..Default::default()
        };
        templar().render_file(t, &Map::new(), &o).unwrap()
    };
    assert_eq!(
        r("#jinja2: newline_sequence:'\\r\\n'\n{{ 1 }}\ny\n", "\n"),
        "1\r\ny\n"
    );
    assert_eq!(
        r("#jinja2: newline_sequence:'\\n'\n{{ 1 }}\ny\n", "\r\n"),
        "1\ny\r\n"
    );
    // The reference counts only `\n` at the end, so a `\r` sequence appends one per newline.
    assert_eq!(
        r("a\n{% if 1 %}\nb\n{% endif %}\nc\n\n", "\r"),
        "a\rb\rc\r\r\r"
    );
}

/// A line comment takes the blanks before it and the rest of its line, and leaves the line end,
/// as in Jinja2: measured on ansible-core 2.19.12. A prefix inside a tag or a `raw` block is text.
#[test]
fn line_comments_render_as_jinja2_does() {
    let rendered = templar()
        .render_file(
            "#jinja2: line_comment_prefix: '##'\na ## x\n  ## y\nb{{ '##' }}\n{% raw %}c ##{% endraw %}\n",
            &Map::new(),
            &FileRender::default(),
        )
        .unwrap();
    assert_eq!(rendered, "a\n\nb##\nc ##\n");
}

/// A line statement takes its line end and the blank lines after it, as in Jinja2: measured on
/// ansible-core 2.19.12, the `template` target's `override_colon_value.j2` renders `foo\n`.
#[test]
fn line_statements_render_as_jinja2_does() {
    let rendered = templar()
        .render_file(
            "#jinja2: line_statement_prefix:\":\"\n: if true\n\n  foo\n  : endif\nbar\n",
            &Map::new(),
            &FileRender::default(),
        )
        .unwrap();
    assert_eq!(rendered, "  foo\nbar\n");
}

/// What the lexer cannot read is refused by name, never rendered wrong: an empty string, and an
/// end string that begins with whitespace (minijinja skips whitespace before it looks for it).
#[test]
fn delimiters_the_lexer_cannot_use_are_refused_by_name() {
    for (syn, err) in [
        (
            syntax(["{{", " }}", "{%", "%}", "{#", "#}"]),
            "variable_end_string must not begin with whitespace",
        ),
        (
            syntax(["{{", "}}", "{%", " %]", "{#", "#}"]),
            "block_end_string must not begin with whitespace",
        ),
        (
            syntax(["{{", "}}", "{%", "%}", "", "#}"]),
            "comment_start_string must not be an empty string",
        ),
    ] {
        let options = FileRender {
            syntax: syn,
            ..Default::default()
        };
        let got = templar().render_file("{{ 1 }}", &Map::new(), &options);
        assert_eq!(
            got.unwrap_err().0,
            format!("Syntax error in template: {err}")
        );
    }
}

/// Each of the six delimiters has the same bound, 64 characters: the lexer builds a table from
/// them whose cost grows with the square of their length. The error names the option.
#[test]
fn a_delimiter_has_a_bound() {
    const D: [&str; 6] = ["{{", "}}", "{%", "%}", "{#", "#}"];
    const NAMES: [&str; 6] = [
        "variable_start_string",
        "variable_end_string",
        "block_start_string",
        "block_end_string",
        "comment_start_string",
        "comment_end_string",
    ];
    let started = std::time::Instant::now();
    for (i, name) in NAMES.iter().enumerate() {
        let make = |len: usize| {
            let mut parts = D.map(String::from);
            parts[i] = "@".repeat(len - 1) + &i.to_string();
            parts
        };
        let render = |len: usize| {
            let parts = make(len);
            let options = FileRender {
                syntax: syntax(parts.each_ref().map(String::as_str)),
                ..Default::default()
            };
            templar().render_file("{{ 1 }} x {% if 1 %}y{% endif %}\n", &Map::new(), &options)
        };
        let at_bound = render(64).err().map(|e| e.0).unwrap_or_default();
        assert!(
            !at_bound.contains("longer"),
            "{name} at the bound: {at_bound}"
        );
        for len in [65, 3_000, 200_000] {
            assert_eq!(
                render(len).unwrap_err().0,
                format!("Syntax error in template: {name} must not be longer than 64 characters"),
                "{name} at {len}"
            );
        }
    }
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}

/// What ansible-core 2.22.1 says of a broken template file, behind `Syntax error in template: `,
/// and the line it names.
#[rstest::rstest]
#[case("a\n{{ 1 + }}\n", "unexpected 'end of print statement'", 2)]
#[case(
    "ok\n{% if x %}\nno end\n",
    "Unexpected end of template. Jinja was looking for the following tags: 'elif' or 'else' or 'endif'. The innermost block that needs to be closed is 'if'.",
    3
)]
#[case(
    "{% for i in x %}\n{% if i %}\n{% endfor %}\n",
    "Encountered unknown tag 'endfor'. You probably made a nesting mistake. Jinja is expecting this tag, but currently looking for 'elif' or 'else' or 'endif'. The innermost block that needs to be closed is 'if'.",
    3
)]
#[case(
    "{% if 1 %}x{% else %}y{% else %}z{% endif %}",
    "Encountered unknown tag 'else'. Jinja was looking for the following tags: 'endif'. The innermost block that needs to be closed is 'if'.",
    1
)]
#[case("x\n\n{% nosuchtag %}\n", "Encountered unknown tag 'nosuchtag'.", 3)]
#[case(
    "{{ foo bar }}",
    "expected token 'end of print statement', got 'bar'",
    1
)]
#[case(
    "{{ 1 2 }}",
    "expected token 'end of print statement', got 'integer'",
    1
)]
#[case("{{ }}", "Expected an expression, got 'end of print statement'", 1)]
#[case(
    "{% for x in %}{% endfor %}",
    "Expected an expression, got 'end of statement block'",
    1
)]
#[case("{% if 1 + %}{% endif %}", "unexpected 'end of statement block'", 1)]
#[case("{% for x on y %}{% endfor %}", "expected token 'in', got 'on'", 1)]
#[case(
    "{% set x 1 %}",
    "expected token 'end of statement block', got 'integer'",
    1
)]
#[case(
    "{% with x %}{% endwith %}",
    "expected token '=', got 'end of statement block'",
    1
)]
#[case(
    "{% import \"x\" %}",
    "expected token 'as', got 'end of statement block'",
    1
)]
#[case("{% 1 %}", "tag name expected", 1)]
#[case("{% if 1) %}x{% endif %}", "unexpected ')'", 1)]
#[case("a\n{{ [1, 2 }}\n", "unexpected '}', expected ']'", 2)]
#[case("{{ ~ }}", "unexpected '~'", 1)]
#[case("{{ a. }}", "expected name or number", 1)]
#[case("{{ 1 $ 2 }}", "unexpected char '$' at 5", 1)]
#[case("a\n{{ \"x\ny\n", "unexpected char '\"' at 5", 2)]
#[case("{{ 'x }}", "unexpected char \"'\" at 3", 1)]
#[case("a\n{# x\ny\nz\n", "Missing end of comment tag", 2)]
#[case("a\n{% raw %}\nx\ny\n", "Missing end of raw directive", 2)]
#[case(
    "a\n{{ x\n",
    "unexpected end of template, expected 'end of print statement'.",
    2
)]
#[case(
    "a\n{% if x\n",
    "unexpected end of template, expected 'end of statement block'.",
    2
)]
fn a_broken_file_is_worded_as_jinja_words_it(
    #[case] text: &str,
    #[case] said: &str,
    #[case] line: usize,
) {
    let got = templar().render_file(text, &Map::new(), &FileRender::default());
    assert_eq!(
        (got.unwrap_err().0, failed_line()),
        (format!("Syntax error in template: {said}"), line)
    );
}

/// The delimiters of the task are the ones the sentence is read with.
#[test]
fn a_broken_file_is_worded_by_its_own_delimiters() {
    let options = FileRender {
        syntax: syntax(["[%", "%]", "<%", "%>", "<#", "#>"]),
        ..Default::default()
    };
    let got = templar().render_file("<% if x %>\n", &Map::new(), &options);
    assert!(
        got.unwrap_err()
            .0
            .ends_with("The innermost block that needs to be closed is 'if'.")
    );
}
