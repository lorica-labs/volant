// SPDX-License-Identifier: GPL-3.0-or-later
//! Which lines show and where, and when a task's banner is written: the `default` callback's
//! `display_*` settings, `check_mode_markers` and `show_per_host_start`.

use super::Renderer;
use super::style::OK;
use crate::playbook::Flag;
use crate::stats::Outcome;

/// The callback's settings, and the banner held back until a line of its task shows.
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
    failed_stderr: bool,
    check_markers: bool,
    per_host_start: bool,
    /// `--check`, which a play or a task without its own `check_mode` runs in.
    check: bool,
    /// Whether the task of the next banner runs in check mode.
    task_checked: bool,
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
            failed_stderr: false,
            check_markers: false,
            per_host_start: false,
            check: false,
            task_checked: false,
            pending: None,
        }
    }
}

impl Renderer {
    /// Applies the callback's settings; `check` is `--check`.
    pub fn set_display(&mut self, settings: &crate::config::Display, check: bool) {
        self.shows.skipped = settings.skipped_hosts;
        self.shows.ok = settings.ok_hosts;
        self.shows.args = settings.args_to_stdout;
        self.shows.failed_stderr = settings.failed_stderr;
        self.shows.check_markers = settings.check_markers;
        self.shows.per_host_start = settings.per_host_start;
        self.shows.check = check;
    }

    /// The `check_mode` of the task whose banner comes next.
    pub fn task_check_mode(&mut self, check_mode: Option<&Flag>) {
        self.shows.task_checked = self.checked(check_mode);
    }

    fn checked(&self, check_mode: Option<&Flag>) -> bool {
        match check_mode {
            Some(Flag::Fixed(on)) => *on,
            _ => self.shows.check,
        }
    }

    /// What `check_mode_markers` puts behind the banner of a play.
    pub(super) fn play_marker(&self, check_mode: Option<&Flag>) -> &'static str {
        marker(self.shows.check_markers && self.checked(check_mode))
    }

    /// `DRY RUN`, at the start of a `--check` run and behind its recap.
    pub(super) fn dry_run(&mut self) {
        if self.shows.check_markers && self.shows.check {
            self.banner("DRY RUN");
        }
    }

    /// Whether `show_per_host_start` asks for a line per host under a banner.
    pub fn says_host_starts(&self) -> bool {
        self.shows.per_host_start && self.minimal.is_none()
    }

    /// ` [started TASK: name on host]`, which does not bring out a banner held back.
    pub fn host_started(&mut self, handler: bool, name: &str, host: &str) {
        let kind = if handler { "HANDLER" } else { "TASK" };
        let line = self.paint(OK, &format!(" [started {kind}: {name} on {host}]"));
        let _ = std::io::Write::write_all(&mut self.out, format!("{line}\n").as_bytes());
    }

    /// The line of a failed or unreachable host, on stderr under `display_failed_stderr`.
    pub(super) fn failure_line(&mut self, line: &str) {
        if self.on_failed_stderr() {
            super::log::record(line);
            anstream::eprintln!("{line}");
        } else {
            let _ = std::io::Write::write_all(&mut self.out, format!("{line}\n").as_bytes());
        }
    }

    /// [`Renderer::failure_line`] for a failed result, stdout for any other.
    pub(super) fn result_line(&mut self, outcome: Outcome, line: &str) {
        if matches!(
            outcome,
            Outcome::Failed | Outcome::Rescued | Outcome::Ignored
        ) {
            self.failure_line(line);
        } else {
            let _ = std::io::Write::write_all(&mut self.out, format!("{line}\n").as_bytes());
        }
    }

    /// The setting is the `default` callback's alone.
    pub(super) fn on_failed_stderr(&self) -> bool {
        self.shows.failed_stderr && self.minimal.is_none() && !self.oneline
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
        let checked = marker(self.shows.check_markers && self.shows.task_checked);
        let text = format!("{prefix} [{name}{args}]{checked}");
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

fn marker(checked: bool) -> &'static str {
    if checked { " [CHECK MODE]" } else { "" }
}
