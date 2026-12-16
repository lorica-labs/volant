// SPDX-License-Identifier: GPL-3.0-or-later
//! The scratch directory of a golden run, masked as `<golden-tmp>` the way the recording has it.

use std::path::Path;

pub const TMP: &str = "<golden-tmp>";

/// `text` with every spelling of each of `dirs` as `<golden-tmp>`: as shown, escaped as a JSON or
/// debug string shows it, escaped once more when that string holds a Python `repr`, and for a
/// canonical Windows path (`\\?\C:\...`) without its prefix too. On Windows the path that follows
/// `<golden-tmp>` is then written with `/`, as the recording made on Linux writes it.
pub fn mask(text: &str, dirs: &[&Path]) -> String {
    let mut text = text.to_string();
    for dir in dirs {
        let shown = dir.display().to_string();
        let plain = shown.strip_prefix(r"\\?\").map(str::to_string);
        for form in std::iter::once(shown).chain(plain) {
            text = text.replace(&form.replace('\\', r"\\\\"), TMP);
            text = text.replace(&form.replace('\\', r"\\"), TMP);
            text = text.replace(&form, TMP);
        }
    }
    if cfg!(windows) { slashes(&text) } else { text }
}

/// Each path after `<golden-tmp>` with `/` for `\`. In an escaped string the separator is `\\`,
/// in one escaped twice four of them, and any other escape, such as `\n`, ends the path.
fn slashes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(TMP) {
        let (head, tail) = rest.split_at(at + TMP.len());
        out.push_str(head);
        let separator = [r"\\\\", r"\\", r"\"]
            .into_iter()
            .find(|separator| tail.starts_with(separator))
            .unwrap_or(r"\");
        let mut end = 0;
        while let Some(c) = tail[end..].chars().next() {
            if c.is_whitespace() || c == '\'' || c == '"' {
                break;
            }
            if c == '\\' {
                if !tail[end..].starts_with(separator) {
                    break;
                }
                out.push('/');
                end += separator.len();
                continue;
            }
            out.push(c);
            end += c.len_utf8();
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

#[cfg(windows)]
#[test]
fn a_masked_windows_path_reads_as_the_recording() {
    let verbatim = Path::new(r"\\?\C:\t\run");
    let text = "Origin: C:\\t\\run\\a\\b.yml:5:7\n\"msg\": \"'\\\\\\\\?\\\\C:\\\\t\\\\run\\\\x.yml'\\nnext\"";
    assert_eq!(
        mask(text, &[verbatim]),
        "Origin: <golden-tmp>/a/b.yml:5:7\n\"msg\": \"'<golden-tmp>/x.yml'\\nnext\""
    );
    assert_eq!(
        mask("C:\\t\\run\\\\x\\nmore", &[verbatim]),
        "<golden-tmp>/x\\nmore"
    );
    assert_eq!(
        mask(
            r#""message": "'C:\\\\t\\\\run\\\\files/x.yml' must""#,
            &[verbatim]
        ),
        r#""message": "'<golden-tmp>/files/x.yml' must""#
    );
}
