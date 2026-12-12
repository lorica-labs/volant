// SPDX-License-Identifier: GPL-3.0-or-later
//! Keeping a comparison of literals from being worked out while the template compiles.
//!
//! minijinja's compiler replaces a comparison whose operands are all literals by its answer, in
//! its own ordering, before the comparison rewrite can route it to Python's rules: `'a' < 1`
//! answers `false` where ansible-core fails with `'<' not supported between instances of 'str'
//! and 'int'`. A literal on the left of a comparison is written as `(x,)[0]` instead, the same
//! value read out of a one-item tuple, which the compiler does not fold.

use std::borrow::Cow;

use minijinja::machinery::{Token, tokenize};
use minijinja::syntax::SyntaxConfig;

/// Whether `token` is a literal the compiler folds.
fn is_literal(token: &Token<'_>) -> bool {
    match token {
        Token::Str(_) | Token::String(_) | Token::Int(_) | Token::Int128(_) | Token::Float(_) => {
            true
        }
        Token::Ident(name) => {
            matches!(*name, "true" | "false" | "none" | "True" | "False" | "None")
        }
        _ => false,
    }
}

fn is_comparison(token: &Token<'_>) -> bool {
    matches!(
        token,
        Token::Eq | Token::Ne | Token::Lt | Token::Lte | Token::Gt | Token::Gte
    )
}

/// Whether a literal after `token` belongs to something that binds tighter than a comparison:
/// an operator, an attribute or filter, or a string literal it is joined to.
fn binds_tighter(token: &Token<'_>) -> bool {
    matches!(
        token,
        Token::Dot
            | Token::Pipe
            | Token::Plus
            | Token::Minus
            | Token::Mul
            | Token::Div
            | Token::FloorDiv
            | Token::Pow
            | Token::Mod
            | Token::Tilde
            | Token::Str(_)
            | Token::String(_)
    )
}

/// `source` with each literal that is the left operand of a comparison written as `(x,)[0]`.
/// `in_expr` says `source` is one expression rather than a template. A source the tokenizer
/// refuses is handed back as it is, for the compiler to report.
pub(in crate::template) fn unfold_comparisons(
    source: &str,
    in_expr: bool,
    syntax: SyntaxConfig,
) -> Cow<'_, str> {
    if !source.contains(['<', '>', '=']) {
        return Cow::Borrowed(source);
    }
    let Ok(tokens) = tokenize(source, in_expr, syntax).collect::<Result<Vec<_>, _>>() else {
        return Cow::Borrowed(source);
    };
    let mut out = String::new();
    let mut from = 0;
    for (i, (token, span)) in tokens.iter().enumerate() {
        let left = is_literal(token)
            && tokens
                .get(i + 1)
                .is_some_and(|(next, _)| is_comparison(next))
            && !(i > 0 && binds_tighter(&tokens[i - 1].0));
        if !left {
            continue;
        }
        let (start, end) = (span.start_offset as usize, span.end_offset as usize);
        out.push_str(&source[from..start]);
        out.push('(');
        out.push_str(&source[start..end]);
        out.push_str(",)[0]");
        from = end;
    }
    if from == 0 {
        return Cow::Borrowed(source);
    }
    out.push_str(&source[from..]);
    Cow::Owned(out)
}

/// Fails for a float literal too large for a float, such as `1e400`. Python reads it as
/// infinity, which Jinja2 writes into the code it generates as the bare name `inf`, so the
/// reference fails on that name. A product that overflows at run time is infinity there too.
pub(in crate::template) fn no_infinite_literal(
    source: &str,
    in_expr: bool,
    syntax: SyntaxConfig,
) -> Result<(), minijinja::Error> {
    let bytes = source.as_bytes();
    let exponent = bytes
        .windows(2)
        .any(|w| w[0].is_ascii_digit() && matches!(w[1], b'e' | b'E'));
    let long_digits = bytes
        .split(|b| !b.is_ascii_digit())
        .any(|run| run.len() > 300);
    if !exponent && !long_digits {
        return Ok(());
    }
    let infinite = tokenize(source, in_expr, syntax)
        .filter_map(Result::ok)
        .any(|(token, _)| matches!(token, Token::Float(f) if f.is_infinite()));
    if infinite {
        return Err(crate::template::bridged::raise(
            "Error rendering template: name 'inf' is not defined".to_string(),
        ));
    }
    Ok(())
}

/// A keyword given twice in one call, `f(a=1, a=2)`, which Python refuses when Jinja's generated
/// code compiles and minijinja's parser lets through, the last value winning.
pub(in crate::template) fn no_repeated_keyword(
    source: &str,
    in_expr: bool,
    syntax: SyntaxConfig,
) -> Result<(), minijinja::Error> {
    if source.matches('=').nth(1).is_none() {
        return Ok(());
    }
    let tokens: Vec<Token<'_>> = tokenize(source, in_expr, syntax)
        .filter_map(Result::ok)
        .map(|(token, _)| token)
        .collect();
    let mut calls: Vec<Vec<&str>> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        match token {
            Token::ParenOpen | Token::BracketOpen | Token::BraceOpen => calls.push(Vec::new()),
            Token::ParenClose | Token::BracketClose | Token::BraceClose => _ = calls.pop(),
            Token::Ident(name) if matches!(tokens.get(i + 1), Some(Token::Assign)) => {
                let Some(names) = calls.last_mut() else {
                    continue;
                };
                if names.contains(name) {
                    return Err(crate::template::bridged::raise(format!(
                        "Error rendering template: keyword argument repeated: {name}"
                    )));
                }
                names.push(name);
            }
            _ => {}
        }
    }
    Ok(())
}
