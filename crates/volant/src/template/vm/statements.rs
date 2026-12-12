// SPDX-License-Identifier: GPL-3.0-or-later
//! Two statements minijinja reads its own way, rewritten before the template compiles.
//!
//! - `{% autoescape %}` escapes nothing under ansible-core 2.19.12: measured, `{% autoescape true
//!   %}{{ '<' }}{% endautoescape %}` renders `<`. Its tags become `{% if true %}` and `{% endif %}`.
//! - `{% include x without context %}` gives the file none of the render's variables, where
//!   minijinja reads `without context` and ignores it. The tag becomes a call of
//!   [`BARE_INCLUDE`] between `{% with %}` and `{% endwith %}`, which keep its whitespace control.

use std::borrow::Cow;

use minijinja::machinery::{Span, Token, tokenize};
use minijinja::syntax::SyntaxConfig;

/// The global that renders an included file without the render's variables.
pub(in crate::template) const BARE_INCLUDE: &str = "__volant_bare_include";

/// `source` with its `autoescape` tags and `include ... without context` tags rewritten. A
/// source the tokenizer refuses is handed back as it is, for the compiler to report.
pub(in crate::template) fn rewritten(source: &str, syntax: SyntaxConfig) -> Cow<'_, str> {
    if !source.contains("autoescape") && !source.contains("without") {
        return Cow::Borrowed(source);
    }
    let (block_start, block_end) = syntax.block_delimiters();
    let (var_start, var_end) = syntax.variable_delimiters();
    let (block_start, block_end) = (block_start.to_string(), block_end.to_string());
    let (var_start, var_end) = (var_start.to_string(), var_end.to_string());
    let Ok(tokens) = tokenize(source, false, syntax).collect::<Result<Vec<_>, _>>() else {
        return Cow::Borrowed(source);
    };
    let text = |span: &Span| &source[span.start_offset as usize..span.end_offset as usize];
    let mut out = String::new();
    let mut from = 0;
    let mut at = 0;
    while at < tokens.len() {
        if !matches!(tokens[at].0, Token::BlockStart) {
            at += 1;
            continue;
        }
        let Some(end) = tokens[at..]
            .iter()
            .position(|(t, _)| matches!(t, Token::BlockEnd))
            .map(|n| at + n)
        else {
            break;
        };
        let inner = &tokens[at + 1..end];
        let (open, close) = (&tokens[at].1, &tokens[end].1);
        let replacement = match inner.first().map(|(t, _)| t) {
            Some(Token::Ident("autoescape")) => {
                Some(format!("{} if true {}", text(open), text(close)))
            }
            Some(Token::Ident("endautoescape")) => {
                Some(format!("{} endif {}", text(open), text(close)))
            }
            Some(Token::Ident("include")) => bare_include(inner, source).map(|call| {
                format!(
                    "{} with {block_end}{var_start} {call} {var_end}{block_start} endwith {}",
                    text(open),
                    text(close)
                )
            }),
            _ => None,
        };
        if let Some(replacement) = replacement {
            out.push_str(&source[from..open.start_offset as usize]);
            out.push_str(&replacement);
            from = close.end_offset as usize;
        }
        at = end + 1;
    }
    if from == 0 {
        return Cow::Borrowed(source);
    }
    out.push_str(&source[from..]);
    Cow::Owned(out)
}

/// The call that stands for an `include` tag ending in `without context`: its name expression
/// and whether it said `ignore missing`. `None` for any other `include`.
fn bare_include(inner: &[(Token<'_>, Span)], source: &str) -> Option<String> {
    let n = inner.len();
    if n < 4
        || !matches!(inner[n - 2].0, Token::Ident("without"))
        || !matches!(inner[n - 1].0, Token::Ident("context"))
    {
        return None;
    }
    let mut last = n - 2;
    let ignore = last >= 3
        && matches!(inner[last - 2].0, Token::Ident("ignore"))
        && matches!(inner[last - 1].0, Token::Ident("missing"));
    if ignore {
        last -= 2;
    }
    let expr = &inner[1..last];
    let (first, end) = (expr.first()?, expr.last()?);
    let name = &source[first.1.start_offset as usize..end.1.end_offset as usize];
    Some(format!("{BARE_INCLUDE}(({name}), {ignore})"))
}

#[cfg(test)]
mod tests {
    use minijinja::syntax::SyntaxConfig;
    use rstest::rstest;

    #[rstest]
    #[case(
        "{% autoescape true %}x{% endautoescape %}",
        "{% if true %}x{% endif %}"
    )]
    #[case("{%- autoescape false -%}x", "{%- if true -%}x")]
    #[case(
        "{% include 'a.j2' without context %}",
        "{% with %}{{ __volant_bare_include(('a.j2'), false) }}{% endwith %}"
    )]
    #[case(
        "{%- include ['a', 'b'] ignore missing without context -%}",
        "{%- with %}{{ __volant_bare_include((['a', 'b']), true) }}{% endwith -%}"
    )]
    #[case(
        "{% include 'a.j2' with context %}",
        "{% include 'a.j2' with context %}"
    )]
    #[case("{{ 'without' }}", "{{ 'without' }}")]
    fn rewritten(#[case] source: &str, #[case] want: &str) {
        assert_eq!(super::rewritten(source, SyntaxConfig::default()), want);
    }
}
