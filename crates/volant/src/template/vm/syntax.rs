// SPDX-License-Identifier: GPL-3.0-or-later
//! A syntax error in Jinja's words. minijinja says what it expected in its own terms
//! (`unexpected end of input, expected expression (in <expression>:1)`); ansible-core prints the
//! sentence of Jinja's parser behind `Syntax error in expression:` or `Syntax error in
//! template:` (`unexpected 'end of template'`). Measured on ansible-core 2.19.12 for the errors
//! a playbook commonly makes; any other keeps minijinja's sentence.

use std::cell::Cell;

use minijinja::ErrorKind;

use crate::playbook::python_str_repr;
use crate::template::file::Syntax;

thread_local! {
    /// Set while a template that is one `{{ }}` is evaluated as the expression inside it: its
    /// errors are a template's, and its positions count from `offset` in the template.
    static TEMPLATE: Cell<Option<usize>> = const { Cell::new(None) };
}

/// Runs `evaluate` on `inner`, the expression of `template`, a one-expression template and a
/// text `inner` is a slice of.
pub(in crate::template) fn as_template<T>(
    template: &str,
    inner: &str,
    evaluate: impl FnOnce() -> T,
) -> T {
    let at = (inner.as_ptr() as usize).wrapping_sub(template.as_ptr() as usize);
    let offset = template.get(..at).map_or(0, |head| head.chars().count());
    let before = TEMPLATE.replace(Some(offset));
    let out = evaluate();
    TEMPLATE.set(before);
    out
}

/// `render()` for another source than the template under way, a variable's own template: it
/// counts its positions from its own start.
pub(in crate::template) fn apart<T>(render: impl FnOnce() -> T) -> T {
    let before = TEMPLATE.replace(None);
    let out = render();
    TEMPLATE.set(before);
    out
}

/// `err` as a bare expression says it. Measured on ansible-core 2.19.12: a filter or a test
/// nobody ships is an expression's syntax error in a condition, and a template's elsewhere.
pub(in crate::template) fn as_expression(err: super::TemplateError) -> super::TemplateError {
    match err.0.strip_prefix("Syntax error in template: No ") {
        Some(rest) => super::TemplateError(format!("Syntax error in expression: No {rest}")),
        None => err,
    }
}

/// What a block that is open waits for, as Jinja's parser lists it.
fn awaited(block: &str) -> Option<&'static str> {
    Some(match block {
        "if" => "'elif' or 'else' or 'endif'",
        "for" => "'endfor' or 'else'",
        "macro" => "'endmacro'",
        "block" => "'endblock'",
        "filter" => "'endfilter'",
        "call" => "'endcall'",
        "with" => "'endwith'",
        "set" => "'endset'",
        "autoescape" => "'endautoescape'",
        _ => return None,
    })
}

/// The blocks left open in `text`, outermost first, each with whether its `else` was read.
fn blocks(text: &str, syntax: &Syntax) -> Vec<(String, bool)> {
    let mut open: Vec<(String, bool)> = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(&syntax.block_start) {
        rest = &rest[at + syntax.block_start.len()..];
        let body = rest.trim_start_matches(['-', '+']).trim_start();
        let name: String = body
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        match name.as_str() {
            "set" => {
                // Only `{% set x %}` opens a block; `{% set x = 1 %}` does not.
                let tag = body.split(&syntax.block_end).next().unwrap_or_default();
                if !tag.contains('=') {
                    open.push((name, false));
                }
            }
            "else" => {
                if let Some(last) = open.last_mut() {
                    last.1 = true;
                }
            }
            n if n.starts_with("end") => {
                open.pop();
            }
            n if awaited(n).is_some() => open.push((name, false)),
            _ => {}
        }
    }
    open
}

/// `Jinja was looking for ...`, for the block open in `text`.
/// `unknown` is the tag it met instead, which an outer block may be waiting for.
fn looking_for(text: &str, unknown: Option<&str>, syntax: &Syntax) -> String {
    let mut open = blocks(text, syntax);
    let Some((block, after_else)) = open.pop() else {
        return String::new();
    };
    let waits = |block: &str, after_else| match block {
        "for" if after_else => "'endfor'",
        "if" if after_else => "'endif'",
        _ => awaited(block).unwrap_or_default(),
    };
    let tags = waits(&block, after_else);
    let nested = unknown.is_some_and(|tag| {
        let tag = format!("'{tag}'");
        open.iter().any(|(b, e)| waits(b, *e).contains(&tag))
    });
    let met = if nested {
        "You probably made a nesting mistake. Jinja is expecting this tag, but currently looking for"
    } else {
        "Jinja was looking for the following tags:"
    };
    format!(" {met} {tags}. The innermost block that needs to be closed is '{block}'.")
}

/// The closing bracket of the innermost bracket left open in `expr`.
fn closing(expr: &str) -> char {
    left_open(expr).unwrap_or(')')
}

/// The closing bracket of the innermost bracket left open in `expr`, if one is.
fn left_open(expr: &str) -> Option<char> {
    let mut open = Vec::new();
    for c in expr.chars() {
        match c {
            '(' | '[' | '{' => open.push(c),
            ')' | ']' | '}' => {
                open.pop();
            }
            _ => {}
        }
    }
    open.pop().map(|c| match c {
        '[' => ']',
        '{' => '}',
        _ => ')',
    })
}

/// What Jinja's lexer says of the closing bracket `got` after `before`, an expression with a
/// bracket left open: `}}` closes a mapping and leaves its second `}` unexpected.
fn bracket_said(before: &str, got: char) -> Option<String> {
    match left_open(before)? {
        '}' if got == '}' => Some("unexpected '}'".to_string()),
        close if close != got => Some(format!("unexpected '{got}', expected '{close}'")),
        _ => None,
    }
}

/// The text of the tag of `source` that byte `at` stands in, up to `at`.
fn block_before<'a>(source: &'a str, at: usize, syntax: &Syntax) -> &'a str {
    let before = source.get(..at).unwrap_or(source);
    [&syntax.variable_start, &syntax.block_start]
        .into_iter()
        .filter_map(|start| before.rfind(start).map(|open| open + start.len()))
        .max()
        .map_or(before, |open| &before[open..])
}

/// Whether the tag whose text up to its end is `tag` ends where Jinja reads a whole tuple, which
/// it words apart from an expression cut short: `{% if %}`, `{% for x in %}`, `{% set x = %}`.
fn wants_tuple(tag: &str) -> bool {
    let tag = tag.trim_matches(['-', '+', ' ', '\t', '\n']);
    matches!(tag, "if" | "elif" | "for" | "print")
        || (tag.starts_with("for ") && tag.ends_with(" in"))
        || (tag.starts_with("set ") && tag.ends_with('=') && tag.matches('=').count() == 1)
}

/// What Jinja calls the token minijinja names `got`, which starts at byte `at` of `source`.
fn token_named(got: &str, source: &str, at: usize) -> Option<String> {
    Some(match got {
        "identifier" => token_at(source, at),
        "integer" | "float" | "string" => got.to_string(),
        "end of block" => "end of statement block".to_string(),
        "end of variable block" => "end of print statement".to_string(),
        "assignment operator" => "=".to_string(),
        _ => got.strip_prefix('`')?.strip_suffix('`')?.to_string(),
    })
}

/// `expected token ..., got ...` for `detail`, a sentence of minijinja's that names both.
fn expected_token(detail: &str, source: &str, at: usize, tag: &str) -> Option<String> {
    let unexpected = detail.strip_prefix("unexpected ")?;
    let Some((got, want)) = unexpected.split_once(", expected ") else {
        return Some(format!(
            "unexpected '{}'",
            token_named(unexpected, source, at)?
        ));
    };
    let got = token_named(got, source, at)?;
    let want = match want {
        "identifier" => "name".to_string(),
        "assignment operator" if tag.trim_start().starts_with("with") => "=".to_string(),
        // Jinja reads `{% set x %}` as a block that this tag opens.
        "assignment operator" => "end of statement block".to_string(),
        "in" | "as" | "import" => want.to_string(),
        want => token_named(want, source, at)?,
    };
    Some(format!("expected token '{want}', got '{got}'"))
}

/// The token of `source` that starts at byte `at`, as Jinja names it in `got '...'`: a number or a
/// string by its type, any other by its text.
fn token_at(source: &str, at: usize) -> String {
    let rest = source.get(at..).unwrap_or_default().trim_start();
    if rest.starts_with(['"', '\'']) {
        return "string".into();
    }
    if rest.starts_with(|c: char| c.is_ascii_digit()) {
        let float = rest
            .trim_start_matches(|c: char| c.is_ascii_digit() || c == '_')
            .strip_prefix('.')
            .is_some_and(|after| after.starts_with(|c: char| c.is_ascii_digit()));
        return if float { "float" } else { "integer" }.into();
    }
    if let Some(operator) = ["==", "!=", ">=", "<=", "**", "//"]
        .into_iter()
        .find(|operator| rest.starts_with(operator))
    {
        return operator.into();
    }
    let word: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if word.is_empty() {
        rest.chars().next().map(String::from).unwrap_or_default()
    } else {
        word
    }
}

/// Where in `source` the string, the comment or the `raw` block starts that `detail` says never
/// ends: Jinja stops there, and minijinja at the end of the text.
fn never_closed(detail: &str, source: &str, syntax: &Syntax) -> Option<usize> {
    match detail {
        "unexpected end of comment" => source.rfind(&syntax.comment_start),
        "unexpected end of raw block" => source
            .rmatch_indices(&syntax.block_start)
            .find(|(at, start)| {
                source[at + start.len()..]
                    .trim_start_matches(['-', '+', ' '])
                    .starts_with("raw")
            })
            .map(|(at, _)| at),
        "unexpected end of string" => {
            let text = block_before(source, source.len(), syntax);
            let from = source.len() - text.len();
            let mut open: Option<(usize, char)> = None;
            let mut escaped = false;
            for (at, c) in text.char_indices() {
                match open {
                    Some(_) if escaped => escaped = false,
                    Some(_) if c == '\\' => escaped = true,
                    Some((_, quote)) if c == quote => open = None,
                    None if matches!(c, '"' | '\'') => open = Some((from + at, c)),
                    _ => {}
                }
            }
            open.map(|(at, _)| at)
        }
        _ => None,
    }
}

/// Jinja's sentence for `err`, raised compiling `source`, with its prefix; `None` when it is no
/// syntax error, or one this module does not word.
pub(in crate::template) fn jinja(err: &minijinja::Error, source: &str) -> Option<String> {
    let offset = TEMPLATE.get();
    let template = offset.is_some() || ["{{", "{%", "{#"].iter().any(|s| source.contains(s));
    let said = sentence(err, source, offset, &Syntax::default())?;
    // The text itself failed, and nothing inside it.
    crate::template::written::set_inner(None);
    let kind = if template { "template" } else { "expression" };
    Some(format!("Syntax error in {kind}: {said}"))
}

/// [`jinja`] for the text of a template file, whose delimiters are `syntax`, and the line Jinja
/// names. A syntax error this module does not word keeps minijinja's sentence.
pub(in crate::template) fn in_file(
    err: &minijinja::Error,
    source: &str,
    syntax: &Syntax,
) -> Option<(String, usize)> {
    if err.kind() != ErrorKind::SyntaxError {
        return None;
    }
    let line = err
        .detail()
        .and_then(|detail| never_closed(detail, source, syntax))
        .map(|at| source[..at].matches('\n').count() + 1)
        .or(err.line())
        .unwrap_or(0);
    let said = sentence(err, source, None, syntax)
        .or_else(|| err.detail().map(str::to_string))
        .unwrap_or_default();
    Some((format!("Syntax error in template: {said}"), line))
}

/// What [`jinja`] says behind its prefix. `offset` is set for a template that is one expression.
#[expect(clippy::too_many_lines)]
fn sentence(
    err: &minijinja::Error,
    source: &str,
    offset: Option<usize>,
    syntax: &Syntax,
) -> Option<String> {
    if err.kind() != ErrorKind::SyntaxError {
        return None;
    }
    let detail = err.detail()?;
    let tag = |at| block_before(source, at, syntax);
    let start = err.range().map_or(source.len(), |r| r.start);
    let expected = detail.strip_prefix("unexpected end of input, expected ");
    let said = match (detail, expected, offset) {
        // A template that is one expression, evaluated as that expression: its end of input is
        // the `}}` that closes it.
        (_, Some("expression"), Some(_)) if source.trim().is_empty() => {
            "Expected an expression, got 'end of print statement'".to_string()
        }
        (_, Some("expression"), Some(_)) => bracket_said(source, '}')
            .unwrap_or_else(|| "unexpected 'end of print statement'".to_string()),
        (_, Some("identifier"), Some(_)) => {
            "expected token 'name', got 'end of print statement'".to_string()
        }
        (_, Some(close), Some(_)) if close.starts_with('`') => bracket_said(source, '}')
            .unwrap_or_else(|| format!("unexpected '}}', expected '{}'", closing(source))),
        ("unexpected input after expression", _, Some(_)) => format!(
            "expected token 'end of print statement', got '{}'",
            token_at(source, start)
        ),
        // A whole template. Jinja's lexer reads the `}}` of a block with a bracket left open as
        // two `}`, the first of them unexpected.
        ("unexpected end of variable block", _, None)
            if tag(start).trim().is_empty() && source.contains(&syntax.variable_start) =>
        {
            "Expected an expression, got 'end of print statement'".to_string()
        }
        ("unexpected end of variable block", _, None) => bracket_said(tag(start), '}')
            .unwrap_or_else(|| "unexpected 'end of print statement'".to_string()),
        // A token where another one was due: `{{ {{ 1 }} }}` reads a dict whose key is a
        // dict that wants its `:`.
        _ if let Some((got, want)) = detail
            .strip_prefix("unexpected `")
            .and_then(|rest| rest.split_once("`, expected `"))
            .and_then(|(got, want)| Some((got, want.strip_suffix('`')?)))
            // A closing bracket is worded below, by the bracket it does not close; a dict key
            // missing its `:` is not.
            .filter(|(got, want)| !matches!(*got, ")" | "]" | "}") || *want == ":") =>
        {
            format!("expected token '{want}', got '{got}'")
        }
        // A closing bracket that is not the one the innermost open bracket wants.
        _ if let Some(said) = detail
            .strip_prefix("unexpected `")
            .and_then(|rest| rest.chars().next())
            .filter(|c| matches!(c, ')' | ']' | '}'))
            .and_then(|got| {
                let before = if offset.is_some() {
                    source.get(..start).unwrap_or(source)
                } else {
                    tag(start)
                };
                bracket_said(before, got).or_else(|| {
                    // Nothing is open: Jinja's lexer stops at the bracket.
                    (offset.is_none() && left_open(before).is_none())
                        .then(|| format!("unexpected '{got}'"))
                })
            }) =>
        {
            said
        }
        // A token where the `}}` was due.
        _ if offset.is_none()
            && expected.is_none()
            && detail.ends_with(", expected end of variable block") =>
        {
            format!(
                "expected token 'end of print statement', got '{}'",
                token_at(source, start)
            )
        }
        (_, Some("end of variable block"), None) => {
            "unexpected end of template, expected 'end of print statement'.".to_string()
        }
        _ if detail.ends_with(", expected identifier or integer") => {
            "expected name or number".to_string()
        }
        ("non-keyword arg after keyword arg", _, _) => {
            "invalid syntax for function call expression".to_string()
        }
        _ if detail.starts_with("expected call expression in call block")
            && tag(start).trim_start().starts_with("do") =>
        {
            format!(
                "Encountered unknown tag 'do'.{}",
                looking_for(source.get(..start).unwrap_or(source), None, syntax)
            )
        }
        _ if detail.ends_with(", expected statement") => "tag name expected".to_string(),
        // A tag that ends where an expression was due: `{% if %}`.
        _ if offset.is_none()
            && detail.starts_with("unexpected end of block")
            && wants_tuple(tag(start)) =>
        {
            "Expected an expression, got 'end of statement block'".to_string()
        }
        ("unexpected end of block", _, None) => "unexpected 'end of statement block'".to_string(),
        ("expected a filter", _, None) => {
            "expected token 'name', got 'end of statement block'".to_string()
        }
        ("unexpected end of comment", _, None) => "Missing end of comment tag".to_string(),
        ("unexpected end of raw block", _, None) => "Missing end of raw directive".to_string(),
        // The tag itself is left open.
        (_, Some("end of block"), None)
            if [&syntax.block_end, &syntax.variable_end]
                .iter()
                .all(|end| !tag(source.len()).contains(*end)) =>
        {
            "unexpected end of template, expected 'end of statement block'.".to_string()
        }
        (_, Some("end of block"), None) => {
            format!(
                "Unexpected end of template.{}",
                looking_for(source, None, syntax)
            )
        }
        _ if let Some(unknown) = detail.strip_prefix("unknown statement ") => format!(
            "Encountered unknown tag '{unknown}'.{}",
            looking_for(source.get(..start).unwrap_or(source), Some(unknown), syntax)
        ),
        // An expression.
        (_, Some("expression"), None) => "unexpected 'end of template'".to_string(),
        (_, Some("identifier"), None) => "unexpected end of template, expected 'name'.".to_string(),
        (_, Some(close), None) if close.starts_with('`') => format!(
            "unexpected end of template, expected '{}'.",
            close.trim_matches('`')
        ),
        ("unexpected input after expression", _, None) => "chunk after expression".to_string(),
        ("unexpected character", _, _) => {
            let at = source.get(..start).map_or(0, |s| s.chars().count()) + offset.unwrap_or(0);
            let c = source.get(start..).and_then(|s| s.chars().next())?;
            format!(
                "unexpected char {} at {at}",
                python_str_repr(&c.to_string())
            )
        }
        // Jinja's lexer reads no string there, and stops at its quote.
        ("unexpected end of string", _, _) => {
            let quote = never_closed(detail, source, syntax)?;
            let c = source[quote..].chars().next()?;
            let at = source[..quote].chars().count() + offset.unwrap_or(0);
            format!(
                "unexpected char {} at {at}",
                python_str_repr(&c.to_string())
            )
        }
        _ => expected_token(detail, source, start, tag(start))?,
    };
    Some(said)
}
