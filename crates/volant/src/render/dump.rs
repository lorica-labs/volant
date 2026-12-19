// SPDX-License-Identifier: GPL-3.0-or-later
//! How `default` and `minimal` write a result after its `=>`.

use super::Renderer;
use super::recap_json::{ansible_json, dumps_indented};

/// Where a dumped YAML line breaks, `result_yaml_line_width`.
#[derive(Clone, Copy, Default)]
pub enum YamlWidth {
    /// PyYAML's 80 columns.
    #[default]
    Default,
    NoBreak,
    /// The width the banners are filled to.
    Terminal,
}

/// The options of ansible-core's `result_format_callback`.
#[derive(Clone, Copy)]
pub struct ResultFormat {
    /// `result_format = yaml`: a result is dumped as YAML rather than JSON.
    pub yaml: bool,
    /// `pretty_results`, `None` when it is not set.
    pub pretty: Option<bool>,
    /// `result_indentation`: the spaces of a level in an indented result.
    pub indentation: usize,
    pub width: YamlWidth,
}

impl Default for ResultFormat {
    fn default() -> Self {
        Self {
            yaml: false,
            pretty: None,
            indentation: 4,
            width: YamlWidth::Default,
        }
    }
}

impl Renderer {
    pub fn set_result_format(&mut self, format: ResultFormat) {
        self.format = format;
    }

    /// `_dump_results` of ansible-core 2.22.1, for a body already cleaned: JSON with sorted keys,
    /// or with `result_format = yaml` a line break and the YAML dump indented by the same number
    /// of spaces (`textwrap.indent`). The indent is `result_indentation` for a result carrying `VERBOSE_ALWAYS`
    /// (`verbose_always`), from `-vvv` on, for YAML unless `pretty_results` says otherwise, and
    /// when `pretty_results` is on; `pretty_results` off takes it away whatever asked for it. With
    /// YAML and `pretty_results` not off, `stdout_lines` and `stderr_lines` are written
    /// `<omitted>` beside their text and a block of text is cleaned to keep its block form. The
    /// trailing line break is the line's own.
    pub(super) fn dump_result(
        &self,
        mut body: crate::value::Map<String, crate::value::Value>,
        verbose_always: bool,
        indent: Option<usize>,
    ) -> String {
        let indent = match self.format.pretty {
            Some(false) => None,
            pretty => indent.or_else(|| {
                (verbose_always
                    || (pretty.is_none() && self.format.yaml)
                    || pretty == Some(true)
                    || self.verbosity > 2)
                    .then_some(self.format.indentation)
            }),
        };
        if !self.format.yaml {
            let body = crate::value::Value::from(body);
            return match indent {
                Some(step) => dumps_indented(&body, 0, step),
                None => ansible_json(&body),
            };
        }
        let lossy = self.format.pretty != Some(false);
        if lossy {
            for (text, lines) in [("stdout", "stdout_lines"), ("stderr", "stderr_lines")] {
                if body.contains_key(text) && body.contains_key(lines) {
                    body.insert(lines.into(), "<omitted>".into());
                }
            }
        }
        let width = match self.format.width {
            YamlWidth::Default => None,
            YamlWidth::NoBreak => Some(usize::MAX),
            YamlWidth::Terminal => Some(self.width),
        };
        let dumped =
            crate::template::callback_yaml(&crate::value::Value::from(body), indent, width, lossy);
        let margin = " ".repeat(indent.filter(|step| *step > 0).unwrap_or(4));
        let mut out = String::from("\n");
        // `str.splitlines(keepends=True)`'s boundaries; a line of whitespace only gets no prefix.
        let breaks = |c: char| {
            matches!(
                c,
                '\n' | '\r'
                    | '\x0b'
                    | '\x0c'
                    | '\x1c'
                    | '\x1d'
                    | '\x1e'
                    | '\u{85}'
                    | '\u{2028}'
                    | '\u{2029}'
            )
        };
        for line in dumped.split_inclusive(breaks) {
            if !line.trim().is_empty() {
                out.push_str(&margin);
            }
            out.push_str(line);
        }
        out.strip_suffix('\n').map(str::to_string).unwrap_or(out)
    }
}
