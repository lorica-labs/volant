// SPDX-License-Identifier: GPL-3.0-or-later
//! The reference's reading of the line a syntax error points at: the common mistakes it names
//! instead of repeating the parser (`ansible/_internal/_yaml/_errors.py`).

use std::sync::LazyLock;

use regex::Regex;

/// What the reference says of the line instead of the parser's sentence.
pub(super) struct Hint {
    /// The column the block points at, counted from 1.
    pub col: usize,
    pub message: &'static str,
    pub help: Option<&'static str>,
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("the pattern is a constant")
}

static TEMPLATE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^\s*(?:-\s+)*(?:[\w\s]+:\s+)?(?P<value>\{\{.*\}\})"));
static VALUE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^\s*(?:-\s+)*(?:[\w\s\[\]{}]+:\s+)?(?P<value>.*)$"));
static QUOTED: LazyLock<Regex> = LazyLock::new(|| regex(r#"^\s*('[^']*'|"[^"]*")\s*$"#));
static COLON: LazyLock<Regex> = LazyLock::new(|| regex(":($| )"));
static OPENS_QUOTED: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"^\s*(?:-\s+)*(?:[\w\s]+:\s+)?(?P<value>["'].*?\s*)$"#));

/// The hint for `line`, the line the parser's error is on, or `None` to keep its sentence.
pub(super) fn hint(line: &str) -> Option<Hint> {
    let col = |byte: usize| line[..byte].chars().count() + 1;
    if let Some(tab) = line.find('\t') {
        return Some(Hint {
            col: col(tab),
            message: "Tabs are usually invalid in YAML.",
            help: None,
        });
    }
    if let Some(value) = TEMPLATE.captures(line).and_then(|c| c.name("value")) {
        return Some(Hint {
            col: col(value.start()),
            message: "This may be an issue with missing quotes around a template block.",
            help: Some(
                "\nFor example:\n\n    raw: {{ some_var }}\n\nShould be:\n\n    raw: \"{{ some_var }}\"",
            ),
        });
    }
    if !line.trim_start().starts_with(':')
        && let Some(value) = VALUE.captures(line).and_then(|c| c.name("value"))
        && !QUOTED.is_match(value.as_str())
        && let Some(colon) = COLON.find(value.as_str())
    {
        return Some(Hint {
            col: col(value.start() + colon.start()),
            message: "Colons in unquoted values must be followed by a non-space character.",
            help: Some(
                "\nFor example:\n\n    raw: echo 'name: ansible'\n\nShould be:\n\n    raw: \"echo 'name: ansible'\"",
            ),
        });
    }
    let value = OPENS_QUOTED.captures(line)?.name("value")?;
    let mut chars = value.as_str().chars();
    let first = chars.next()?;
    let (message, help) = if chars.next_back().unwrap_or(first) != first {
        (
            "Values starting with a quote must end with the same quote.",
            "\nFor example:\n\n    raw: \"foo\" in bar\n\nShould be:\n\n    raw: '\"foo\" in bar'",
        )
    } else if line.matches(first).count() > 2 {
        (
            "Values starting with a quote must end with the same quote, and not contain that quote.",
            "\nFor example:\n\n    raw: \"foo\" in \"bar\"\n\nShould be:\n\n    raw: '\"foo\" in \"bar\"'",
        )
    } else {
        return None;
    };
    Some(Hint {
        col: col(value.start()),
        message,
        help: Some(help),
    })
}
