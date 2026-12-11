// SPDX-License-Identifier: GPL-3.0-or-later
//! The newline after `{% raw %}`, which Jinja2 keeps under `trim_blocks` and minijinja's lexer
//! drops. Measured on ansible-core 2.19.12: `a{% raw %}\n{% endraw %}z` renders `a\nz`, and only the
//! newline after `{% endraw %}` goes. The opening tag of each raw block that sets no whitespace
//! control of its own is marked `+` before the template compiles, which keeps that newline.

use std::borrow::Cow;

use minijinja::machinery::{Token, tokenize};
use minijinja::syntax::SyntaxConfig;

/// `source` with `+` before the end of each bare `{% raw %}`. A source the tokenizer refuses is
/// handed back as it is, for the compiler to report.
pub(in crate::template) fn raw_newline_kept(source: &str, syntax: SyntaxConfig) -> Cow<'_, str> {
    if !syntax.trim_blocks() || !source.contains("raw") {
        return Cow::Borrowed(source);
    }
    let (start, end) = syntax.block_delimiters();
    let (start, end) = (start.to_string(), end.to_string());
    let Ok(tokens) = tokenize(source, false, syntax).collect::<Result<Vec<_>, _>>() else {
        return Cow::Borrowed(source);
    };
    let mut out = String::new();
    let mut from = 0;
    let mut previous_end = 0;
    for (token, span) in &tokens {
        let at = span.start_offset as usize;
        let gap = &source[previous_end..at];
        previous_end = span.end_offset as usize;
        // A raw block is one data token whose text follows its opening tag directly: no tag
        // tokens stand between them.
        if !matches!(token, Token::TemplateData(_)) {
            continue;
        }
        let Some(inner) = gap
            .trim_start()
            .strip_prefix(start.as_str())
            .and_then(|tag| tag.strip_suffix(end.as_str()))
        else {
            continue;
        };
        if inner.strip_prefix(['-', '+']).unwrap_or(inner).trim() != "raw" {
            continue;
        }
        let mark = at - end.len();
        out.push_str(&source[from..mark]);
        out.push('+');
        from = mark;
    }
    if from == 0 {
        return Cow::Borrowed(source);
    }
    out.push_str(&source[from..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use minijinja::syntax::SyntaxConfig;
    use rstest::rstest;

    use super::raw_newline_kept;

    #[rstest]
    #[case("a{% raw %}\n{% endraw %}z", "a{% raw +%}\n{% endraw %}z")]
    #[case("{%- raw %}x{% endraw %}", "{%- raw +%}x{% endraw %}")]
    #[case("{% raw -%}\nx{% endraw %}", "{% raw -%}\nx{% endraw %}")]
    #[case("{% if x %}\n{% endif %}", "{% if x %}\n{% endif %}")]
    #[case("{{ '{% raw %}' }}", "{{ '{% raw %}' }}")]
    #[case("{% raw %}{% raw %}{% endraw %}", "{% raw +%}{% raw %}{% endraw %}")]
    fn only_a_bare_raw_tag_is_marked(#[case] source: &str, #[case] want: &str) {
        let mut syntax = SyntaxConfig::builder();
        syntax.trim_blocks(true);
        let syntax = syntax.build().unwrap();
        assert_eq!(raw_newline_kept(source, syntax), want);
    }
}
