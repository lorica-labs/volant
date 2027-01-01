// SPDX-License-Identifier: GPL-3.0-or-later
//! The lines the reference prints whichever callback is in use, and a failure's `task path:`.

use std::io::Write;

use super::Renderer;
use super::log;
use super::style::{DEBUG, VERBOSE};

impl Renderer {
    /// A line no callback owns: it reaches stdout though a Python plugin prints the results.
    fn shown(&mut self, line: &str) {
        if self.python_stdout {
            let _ = writeln!(anstream::stdout(), "{}", crate::secrets::mask(line));
        } else {
            let _ = writeln!(self.out, "{line}");
        }
    }

    /// The `task path:` line under a banner at `-vv`: the file made absolute, and the line the
    /// task starts on.
    pub fn task_path(&mut self, origin: &crate::playbook::Origin) {
        if self.verbosity >= 2 && self.minimal.is_none() {
            let line = self.path_text(origin);
            self.under_banner(line);
        }
    }

    /// The `task path:` line in front of a failed task's `fatal:` line, below `-vv` and when
    /// `show_task_path_on_failure` is on. Measured on ansible-core 2.22.1: it follows the
    /// `[ERROR]` block, and a loop item's `failed:` line, an unreachable host and a task that no
    /// file holds get none. A loop has it above its `One or more items failed` line.
    pub fn failure_path(&mut self, origin: Option<&crate::playbook::Origin>) {
        if self.path_on_failure
            && self.minimal.is_none()
            && self.verbosity < 2
            && let Some(origin) = origin
        {
            let line = self.path_text(origin);
            let _ = writeln!(self.out, "{line}");
        }
    }

    fn path_text(&self, origin: &crate::playbook::Origin) -> String {
        let path = std::path::absolute(&*origin.path)
            .unwrap_or_else(|_| std::path::PathBuf::from(&*origin.path));
        let line = format!("task path: {}:{}", path.display(), origin.line);
        self.paint(DEBUG, &line)
    }

    /// Whether `-v` was given `level` times or more.
    pub fn verbose_at(&self, level: u8) -> bool {
        self.verbosity >= level
    }

    /// A line that shows from `level` `-v`s up, in the colour the reference gives them.
    pub fn verbose(&mut self, level: u8, line: &str) {
        if self.verbosity >= level {
            if verbose_to_stderr() {
                let line = crate::secrets::mask(line);
                log::record(&line);
                anstream::eprintln!("{}", self.paint(VERBOSE, &line));
            } else {
                let painted = self.paint(VERBOSE, line);
                self.shown(&painted);
            }
        } else if log::logs_level(level) {
            log::record(&crate::secrets::mask(line));
        }
    }

    /// A line shown as it is: the version block, whose colour the reference leaves alone.
    pub fn plain(&mut self, level: u8, line: &str) {
        if self.verbosity >= level {
            if verbose_to_stderr() {
                log::say(&format!("{line}\n"));
            } else {
                self.shown(line);
            }
        } else if log::logs_level(level) {
            log::record(&crate::secrets::mask(line));
        }
    }
}

/// `verbose_to_stderr`: whether the lines `-v` adds go to standard error.
pub(crate) fn verbose_to_stderr() -> bool {
    static SET: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var("ANSIBLE_VERBOSE_TO_STDERR")
            .ok()
            .or_else(|| crate::config::defaults_value("verbose_to_stderr"))
            .is_some_and(|v| crate::config::callback_flag(&v))
    });
    *SET
}

/// A line `-v` adds, printed without a renderer.
pub(crate) fn print_verbose(line: &str) {
    let line = crate::secrets::mask(line);
    if verbose_to_stderr() {
        anstream::eprintln!("{line}");
    } else {
        anstream::println!("{line}");
    }
}
