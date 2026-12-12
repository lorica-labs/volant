// SPDX-License-Identifier: GPL-3.0-or-later
//! A template written inside a constant string passed to a lookup: `lookup('items', '{{ [a, 42]
//! }}')`. ansible-core 2.19.12 renders such a string, with a deprecation warning, before the
//! lookup reads it. Only the text of the template itself is rendered this way, never a value
//! that reaches the lookup at run time.
//!
//! The string is rewritten into the expression it holds before the template compiles: `'{{ [a,
//! 42] }}'` becomes `([a, 42])` and `'x{{ 1 }}'` becomes `'x' ~ (1)`. A string with a `{%` or
//! `{#` block, or with an escape, is left as it is.

use std::borrow::Cow;

use minijinja::machinery::{Token, tokenize};
use minijinja::syntax::SyntaxConfig;

/// The warning the reference shows for each template that holds such a string.
pub(crate) const WARNING: &str = "Jinja constant strings should not contain embedded templates. This feature will be disabled by default in ansible-core 2.23.";

/// The help line under [`WARNING`].
pub(crate) const HELP: &str = "Use inline expressions, for example: `msg: \"{{ lookup('env', '{{ a_var }}') }}\"` becomes `msg: \"{{ lookup('env', a_var) }}\"`";

/// The expression `text` holds, or `None` when it holds no `{{ }}`, or something this rewrite
/// does not take apart.
fn expression(text: &str) -> Option<String> {
    if !text.contains("{{") || text.contains("{%") || text.contains("{#") {
        return None;
    }
    let mut parts = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find("{{") {
        if open > 0 {
            parts.push(quoted(&rest[..open]));
        }
        let close = rest[open..].find("}}")? + open;
        parts.push(format!("({})", rest[open + 2..close].trim()));
        rest = &rest[close + 2..];
    }
    if !rest.is_empty() {
        parts.push(quoted(rest));
    }
    Some(parts.join(" ~ "))
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// `source` with each constant string that is a term of a `lookup`, `query` or `q` call, or an
/// item of a list that is one, written as the expression it holds. `in_expr` says `source` is
/// one expression rather than a template. A source the tokenizer refuses is handed back as it
/// is, for the compiler to report.
pub(in crate::template) fn inline_lookup_terms(
    source: &str,
    in_expr: bool,
    syntax: SyntaxConfig,
) -> Cow<'_, str> {
    if !(source.contains("lookup") || source.contains("query") || source.contains("q("))
        || source.matches("{{").count() < usize::from(!in_expr) + 1
    {
        return Cow::Borrowed(source);
    }
    let Ok(tokens) = tokenize(source, in_expr, syntax).collect::<Result<Vec<_>, _>>() else {
        return Cow::Borrowed(source);
    };
    let mut out = String::new();
    let mut from = 0;
    // The brackets open inside the lookup call being read, its own `(` first.
    let mut open: Vec<u8> = Vec::new();
    let mut named = false;
    for (i, (token, span)) in tokens.iter().enumerate() {
        let before = i.checked_sub(1).map(|b| &tokens[b].0);
        if open.is_empty() {
            if named && matches!(token, Token::ParenOpen) {
                open.push(b'(');
            }
            named = matches!(token, Token::Ident("lookup" | "query" | "q"))
                && !matches!(before, Some(Token::Dot));
            continue;
        }
        match token {
            Token::ParenOpen => open.push(b'('),
            Token::BracketOpen => open.push(b'['),
            Token::BraceOpen => open.push(b'{'),
            Token::ParenClose | Token::BracketClose | Token::BraceClose => {
                open.pop();
            }
            Token::Str(text) => {
                // The whole term, not a part of one: `playbook_dir ~ '/{{ x }}'` stays as written.
                // In a dict, only a value: a key is followed by its `:`.
                let whole = matches!(
                    before,
                    Some(Token::ParenOpen | Token::Comma | Token::BracketOpen | Token::Colon)
                ) && matches!(
                    tokens.get(i + 1).map(|(t, _)| t),
                    Some(
                        Token::ParenClose | Token::Comma | Token::BracketClose | Token::BraceClose
                    )
                );
                // The first term names the plugin, which the reference never renders: measured
                // on ansible-core 2.19.12, `lookup('{{ "pipe" }}')` finds no plugin of that name.
                let name = open.len() == 1 && matches!(before, Some(Token::ParenOpen));
                let term = !name
                    && (open.len() == 1 || (open.len() == 2 && matches!(open[1], b'[' | b'{')));
                if let (true, true, Some(expr)) = (term, whole, expression(text)) {
                    let (start, end) = (span.start_offset as usize, span.end_offset as usize);
                    out.push_str(&source[from..start]);
                    out.push('(');
                    out.push_str(&expr);
                    out.push(')');
                    from = end;
                }
            }
            _ => {}
        }
    }
    if from == 0 {
        return Cow::Borrowed(source);
    }
    out.push_str(&source[from..]);
    Cow::Owned(out)
}

/// The help line under [`WARNING`] for a condition.
const CONDITION_HELP: &str = "Use inline expressions, for example: `when: \"{{ a_var }}\" == 42` becomes `when: a_var == 42`";

/// `expr`, a condition, with each constant string that holds a template written as the
/// expression it holds, with the warning for each. Measured on ansible-core 2.19.12, a condition
/// renders such a string wherever it stands: `"'{{ d }}/a' in m"` reads `d`.
pub(in crate::template) fn inline_conditional(expr: &str) -> Cow<'_, str> {
    if !expr.contains("{{") {
        return Cow::Borrowed(expr);
    }
    let Ok(tokens) = tokenize(expr, true, SyntaxConfig::default()).collect::<Result<Vec<_>, _>>()
    else {
        return Cow::Borrowed(expr);
    };
    let mut out = String::new();
    let mut from = 0;
    for (token, span) in &tokens {
        if let Token::Str(text) = token
            && let Some(inner) = expression(text)
        {
            let (start, end) = (span.start_offset as usize, span.end_offset as usize);
            out.push_str(&expr[from..start]);
            out.push('(');
            out.push_str(&inner);
            out.push(')');
            from = end;
            crate::render::warn_once(&format!("[WARNING]: {WARNING}\n{CONDITION_HELP}\n\n"));
        }
    }
    if from == 0 {
        return Cow::Borrowed(expr);
    }
    out.push_str(&expr[from..]);
    Cow::Owned(out)
}

/// Whether the template `source` passes a lookup a constant string that holds a template.
pub(crate) fn embeds(source: &str) -> bool {
    matches!(
        inline_lookup_terms(source, false, SyntaxConfig::default()),
        Cow::Owned(_)
    )
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    /// A term written as a constant string holding a template is inlined; a string anywhere else,
    /// or one this rewrite cannot take apart, stays as written.
    #[rstest]
    #[case("lookup('items', '{{ [a, 42] }}')", "lookup('items', (([a, 42])))")]
    #[case("query('items', 'x{{ 1 }}')", "query('items', ('x' ~ (1)))")]
    #[case("lookup('items', ['{{ v }}'])", "lookup('items', [((v))])")]
    #[case(
        "lookup('dict', {'{{ k }}': '{{ v }}'})",
        "lookup('dict', {'{{ k }}': ((v))})"
    )]
    #[case(
        "lookup('env', 'X', default='{{ v }}')",
        "lookup('env', 'X', default='{{ v }}')"
    )]
    #[case("lookup('items', f('{{ v }}'))", "lookup('items', f('{{ v }}'))")]
    #[case("'{{ v }}' | upper", "'{{ v }}' | upper")]
    #[case(
        "lookup('items', '{% if 1 %}x{% endif %}')",
        "lookup('items', '{% if 1 %}x{% endif %}')"
    )]
    #[case("x.lookup('{{ v }}')", "x.lookup('{{ v }}')")]
    #[case("lookup('{{ \"pipe\" }}')", "lookup('{{ \"pipe\" }}')")]
    #[case(
        "lookup('file', d ~ '/{{ x }}.txt')",
        "lookup('file', d ~ '/{{ x }}.txt')"
    )]
    fn only_a_constant_term_of_a_lookup_is_inlined(#[case] expr: &str, #[case] want: &str) {
        assert_eq!(
            inline_lookup_terms(expr, true, SyntaxConfig::default()),
            want
        );
    }

    /// In a condition, every constant string holding a template is inlined, wherever it stands.
    #[rstest]
    #[case("'{{ d }}/a' in m", "((d) ~ '/a') in m")]
    #[case("x in m['{{ d }}']", "x in m[((d))]")]
    #[case("x == 'plain'", "x == 'plain'")]
    fn a_condition_inlines_its_constant_templates(#[case] expr: &str, #[case] want: &str) {
        assert_eq!(inline_conditional(expr), want);
    }
}
