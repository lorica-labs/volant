// SPDX-License-Identifier: GPL-3.0-or-later
//! Which result lines show, and when a task's banner is written: `display_skipped_hosts`,
//! `display_ok_hosts` and `display_args_to_stdout`.

use super::Renderer;
use crate::stats::Outcome;

/// The three settings, and the banner held back until a line of its task shows.
///
/// Measured on ansible-core 2.19.12: the `default` callback writes a task's banner when the task
/// starts only while both `ok` and `skipped` lines show. Otherwise it writes it in front of the
/// first line of the task that does show, and never for a task whose hosts all hid theirs.
pub(super) struct Shows {
    skipped: bool,
    ok: bool,
    args: bool,
    /// The arguments of the task about to start, `None` for a `no_log` task.
    task_args: Option<String>,
    /// The banner not written yet, and the lines that go with it.
    pending: Option<(String, Vec<String>)>,
}

impl Default for Shows {
    fn default() -> Self {
        Self {
            skipped: true,
            ok: true,
            args: false,
            task_args: None,
            pending: None,
        }
    }
}

impl Renderer {
    /// Applies `display_skipped_hosts`, `display_ok_hosts` and `display_args_to_stdout`.
    pub fn set_display(&mut self, skipped: bool, ok: bool, args: bool) {
        self.shows.skipped = skipped;
        self.shows.ok = ok;
        self.shows.args = args;
    }

    /// The arguments of the task whose banner comes next, as `k=v` joined by `, `; `None` when
    /// the task is `no_log`.
    pub fn task_args(&mut self, args: Option<&str>) {
        self.shows.task_args = args.map(str::to_string);
    }

    /// `TASK [name]` or `RUNNING HANDLER [name]`, at once or held back.
    pub(super) fn task_banner(&mut self, prefix: &str, name: &str) {
        // `u' %s' % args`: an empty argument list still leaves its space.
        let args = match (&self.shows.task_args, self.shows.args) {
            (Some(args), true) => format!(" {args}"),
            _ => String::new(),
        };
        let text = format!("{prefix} [{name}{args}]");
        if self.shows.skipped && self.shows.ok {
            self.banner(&text);
        } else {
            self.shows.pending = Some((text, Vec::new()));
        }
    }

    /// The line that goes under the banner: written now, or with the banner when it is held.
    pub(super) fn under_banner(&mut self, line: String) {
        match &mut self.shows.pending {
            Some((_, lines)) => lines.push(line),
            None => {
                let _ = std::io::Write::write_all(&mut self.out, format!("{line}\n").as_bytes());
            }
        }
    }

    /// Writes the banner a task held back, before the first line of the task that shows.
    pub(super) fn flush_banner(&mut self) {
        if let Some((text, lines)) = self.shows.pending.take() {
            self.banner(&text);
            for line in lines {
                let _ = std::io::Write::write_all(&mut self.out, format!("{line}\n").as_bytes());
            }
        }
    }

    /// Whether a result of `outcome` is left out of the `default` callback's output.
    pub(super) fn hidden(&self, outcome: Outcome) -> bool {
        self.minimal.is_none()
            && !self.oneline
            && match outcome {
                Outcome::Skipped => !self.shows.skipped,
                Outcome::Ok => !self.shows.ok,
                _ => false,
            }
    }

    /// What `-vv` says of the files an include's static imports read, under the statement's
    /// banner and in front of its `included:` line, measured on ansible-core 2.19.12.
    pub fn statically_imported(&mut self, files: &[String]) {
        if files.is_empty() || self.verbosity < 2 {
            return;
        }
        self.flush_banner();
        for file in files {
            self.verbose(2, &crate::compile::statically_imported(file));
        }
    }
}
