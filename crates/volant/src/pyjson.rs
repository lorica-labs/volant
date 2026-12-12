// SPDX-License-Identifier: GPL-3.0-or-later
//! Python's `json` module's words for a document `serde_json` refused: an inventory script's
//! answer and `from_json` fail with them, as they do in ansible-core.

/// `json.JSONDecodeError`'s text for what `serde_json` refused: its wording for the kinds of
/// mistake a script makes, with the position Python counts.
// Serde's and Python's parsers stop at the same character for the common mistakes
// only; an exotic one keeps serde's own wording until a measured case shows another.
pub(crate) fn python_json_error(text: &[u8], err: &serde_json::Error) -> String {
    let full = err.to_string();
    let reason = full
        .rsplit_once(" at line ")
        .map_or(full.as_str(), |(r, _)| r);
    if err.is_eof() && !reason.starts_with("EOF while parsing a string") {
        return python_eof_error(text);
    }
    let said = if reason.starts_with("key must be a string") {
        "Expecting property name enclosed in double quotes"
    } else if reason.starts_with("expected value") || reason.starts_with("EOF while parsing") {
        "Expecting value"
    } else if reason.starts_with("expected `,`") {
        "Expecting ',' delimiter"
    } else if reason.starts_with("expected `:`") {
        "Expecting ':' delimiter"
    } else if reason.starts_with("trailing characters") {
        "Extra data"
    } else {
        reason
    };
    let line = err.line().max(1);
    let column = err.column().max(1);
    let before: usize = text
        .split(|b| *b == b'\n')
        .take(line - 1)
        .map(|l| String::from_utf8_lossy(l).chars().count() + 1)
        .sum();
    format!(
        "{said}: line {line} column {column} (char {})",
        before + column - 1
    )
}

/// `json.JSONDecodeError`'s text for a document that ends too soon: Python stops at its end and
/// names what the innermost open bracket waits for there, which serde does not say.
fn python_eof_error(text: &[u8]) -> String {
    let text = String::from_utf8_lossy(text);
    let body = text.trim_end();
    let last = body.chars().last();
    let said = match (innermost_open(body), last) {
        (Some('{'), Some('{' | ',')) => "Expecting property name enclosed in double quotes",
        (Some('{'), Some(':')) | (Some('['), Some('[' | ',')) | (None, _) => "Expecting value",
        // A key waits for its `:`, a value for the `,` after it.
        (Some('{'), Some('"')) if key_ends(body) => "Expecting ':' delimiter",
        _ => "Expecting ',' delimiter",
    };
    let at = text.chars().count();
    let line = text.matches('\n').count() + 1;
    let column = text
        .rfind('\n')
        .map_or(at + 1, |nl| text[nl..].chars().count());
    format!("{said}: line {line} column {column} (char {at})")
}

/// The bracket of `body` that is open at its end, strings skipped.
fn innermost_open(body: &str) -> Option<char> {
    let mut open = Vec::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => {
                            chars.next();
                        }
                        '"' => break,
                        _ => {}
                    }
                }
            }
            '{' | '[' => open.push(c),
            '}' | ']' => {
                open.pop();
            }
            _ => {}
        }
    }
    open.pop()
}

/// Whether the string `body` ends with is a key: what stands before its opening quote is `{` or
/// `,`.
fn key_ends(body: &str) -> bool {
    let inner = &body[..body.len() - 1];
    // A quote with an odd run of backslashes before it is part of the string.
    let open = inner.char_indices().rev().find(|&(i, c)| {
        c == '"' && inner[..i].chars().rev().take_while(|c| *c == '\\').count() % 2 == 0
    });
    open.is_some_and(|(i, _)| matches!(inner[..i].trim_end().chars().last(), Some('{' | ',')))
}
