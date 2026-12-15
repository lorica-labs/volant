// SPDX-License-Identifier: GPL-3.0-or-later
//! The settings that change what a run prints: which result lines show, the banner's arguments,
//! the verbosity and the diffs a run starts with, and the `[colors]`.

use super::settings::{callback_flag, integer};

/// `display_skipped_hosts`, `display_ok_hosts`, `display_included_hosts`, `display_args_to_stdout`,
/// `display_failed_stderr`, `check_mode_markers`, `show_per_host_start`, `verbosity`,
/// `[diff] always` and `[colors]`, each from the file and from its `ANSIBLE_*` variable.
///
/// Measured on ansible-core 2.19.12: the first three read every word they do not know as false
/// and raise no error, as `show_task_path_on_failure` does; `verbosity` refuses a word that is not
/// an integer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    /// Show the `skipping:` lines, and the banner of a task that every host skipped.
    pub skipped_hosts: bool,
    /// Show the `ok:` lines, and the banner of a task whose hosts all said `ok`.
    pub ok_hosts: bool,
    /// Show the `included:` lines.
    pub included_hosts: bool,
    /// Show the task's arguments in its banner: `TASK [debug msg=ok1]`.
    pub args_to_stdout: bool,
    /// Write the lines of a failed or unreachable host, and its `[ERROR]` block, to stderr.
    pub failed_stderr: bool,
    /// Mark check mode: `DRY RUN`, and ` [CHECK MODE]` on the play and task banners.
    pub check_markers: bool,
    /// Say each host a task starts on.
    pub per_host_start: bool,
    /// The verbosity every `-v` is added to.
    pub verbosity: u8,
    /// Show diffs without `--diff`.
    pub diff_always: bool,
    /// `[colors]`: the key (`ok`, `error`...) and the SGR code of the colour it names.
    pub colors: Vec<(String, String)>,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            skipped_hosts: true,
            ok_hosts: true,
            included_hosts: true,
            args_to_stdout: false,
            failed_stderr: false,
            check_markers: false,
            per_host_start: false,
            verbosity: 0,
            diff_always: false,
            colors: Vec::new(),
        }
    }
}

/// The SGR code of a colour as ansible-core's `parsecolor` reads it: a name of `COLOR_CODES`, or
/// `colorN`, `rgbRGB` (each digit 0 to 5) and `grayN`. It matches the start of the word, so
/// `color12x` is `color12`. `None` for any other word.
pub(super) fn color_code(name: &str) -> Option<String> {
    let name = name.trim();
    let digits = |rest: &str| -> Option<u32> {
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        rest[..end].parse().ok()
    };
    if let Some(rest) = name.strip_prefix("color") {
        return digits(rest).map(|n| format!("38;5;{n}"));
    }
    if let Some(rest) = name.strip_prefix("rgb") {
        let cube: Vec<u32> = rest.chars().take(3).filter_map(|c| c.to_digit(6)).collect();
        return (cube.len() == 3)
            .then(|| format!("38;5;{}", 16 + 36 * cube[0] + 6 * cube[1] + cube[2]));
    }
    if let Some(rest) = name.strip_prefix("gray") {
        return digits(rest).map(|n| format!("38;5;{}", 232 + n));
    }
    let code = match name {
        "black" => "0;30",
        "bright gray" => "0;37",
        "blue" => "0;34",
        "white" => "1;37",
        "green" => "0;32",
        "bright blue" => "1;34",
        "cyan" => "0;36",
        "bright green" => "1;32",
        "red" => "0;31",
        "bright cyan" => "1;36",
        "purple" | "magenta" => "0;35",
        "bright red" => "1;31",
        "yellow" => "0;33",
        "bright purple" | "bright magenta" => "1;35",
        "dark gray" => "1;30",
        "bright yellow" => "1;33",
        "normal" => "0",
        _ => return None,
    };
    Some(code.to_string())
}

impl Display {
    /// One line of the configuration file. `origin` names the file in a refusal.
    pub(super) fn ini(
        &mut self,
        section: &str,
        key: &str,
        value: &str,
        origin: &str,
    ) -> anyhow::Result<()> {
        match (section, key) {
            ("defaults", "display_skipped_hosts") => self.skipped_hosts = callback_flag(value),
            ("defaults", "display_ok_hosts") => self.ok_hosts = callback_flag(value),
            ("defaults", "display_included_hosts") => self.included_hosts = callback_flag(value),
            ("defaults", "display_args_to_stdout") => self.args_to_stdout = callback_flag(value),
            ("defaults", "display_failed_stderr") => self.failed_stderr = callback_flag(value),
            ("defaults", "check_mode_markers") => self.check_markers = callback_flag(value),
            ("defaults", "show_per_host_start") => self.per_host_start = callback_flag(value),
            ("defaults", "verbosity") => self.verbosity = verbosity(origin, value)?,
            ("diff", "always") => self.diff_always = callback_flag(value),
            // A name the reference does not know raises at the first line that wants it; here
            // the setting is left out and the default colour stays.
            ("colors", name) => self.color(name, value),
            _ => {}
        }
        Ok(())
    }

    fn color(&mut self, name: &str, value: &str) {
        if let Some(code) = color_code(value) {
            self.colors.push((name.to_string(), code));
        }
    }

    /// The environment, which wins over the file.
    pub(super) fn env(&mut self) -> anyhow::Result<()> {
        let flag = |name: &str| std::env::var(name).ok().map(|word| callback_flag(&word));
        self.skipped_hosts = flag("ANSIBLE_DISPLAY_SKIPPED_HOSTS").unwrap_or(self.skipped_hosts);
        self.ok_hosts = flag("ANSIBLE_DISPLAY_OK_HOSTS").unwrap_or(self.ok_hosts);
        self.included_hosts = flag("ANSIBLE_DISPLAY_INCLUDED_HOSTS").unwrap_or(self.included_hosts);
        self.args_to_stdout = flag("ANSIBLE_DISPLAY_ARGS_TO_STDOUT").unwrap_or(self.args_to_stdout);
        self.failed_stderr = flag("ANSIBLE_DISPLAY_FAILED_STDERR").unwrap_or(self.failed_stderr);
        self.check_markers = flag("ANSIBLE_CHECK_MODE_MARKERS").unwrap_or(self.check_markers);
        self.per_host_start = flag("ANSIBLE_SHOW_PER_HOST_START").unwrap_or(self.per_host_start);
        self.diff_always = flag("ANSIBLE_DIFF_ALWAYS").unwrap_or(self.diff_always);
        if let Ok(value) = std::env::var("ANSIBLE_VERBOSITY") {
            self.verbosity = verbosity("env: ANSIBLE_VERBOSITY", &value)?;
        }
        for (name, value) in std::env::vars() {
            if let Some(key) = name.strip_prefix("ANSIBLE_COLOR_") {
                self.color(&key.to_ascii_lowercase(), &value);
            }
        }
        Ok(())
    }
}

fn verbosity(origin: &str, value: &str) -> anyhow::Result<u8> {
    let level = integer("DEFAULT_VERBOSITY", origin, value)?;
    Ok(u8::try_from(level.max(0)).unwrap_or(u8::MAX))
}

/// The verbosity a run starts with and whether it shows diffs, read before the command line is
/// acted on: ansible-core makes them the defaults of `-v` and `--diff`, so each `-v` adds to the
/// verbosity and `--diff` is only needed when the setting is off. A value that cannot be read
/// counts for nothing here; [`super::Config::load`] refuses it with the reference's own words.
pub(crate) fn cli_defaults() -> (u8, bool) {
    let word = |env: &str, section: &str, key: &str| {
        std::env::var(env)
            .ok()
            .or_else(|| super::locate::file_value(section, key))
    };
    let level = word("ANSIBLE_VERBOSITY", "defaults", "verbosity")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .map_or(0, |n| u8::try_from(n.max(0)).unwrap_or(u8::MAX));
    let diff = word("ANSIBLE_DIFF_ALWAYS", "diff", "always").is_some_and(|v| callback_flag(&v));
    (level, diff)
}

#[cfg(test)]
mod tests {
    use super::color_code;
    use rstest::rstest;

    #[rstest]
    #[case::named("bright cyan", Some("1;36"))]
    #[case::dark_gray("dark gray", Some("1;30"))]
    #[case::numbered("color200", Some("38;5;200"))]
    #[case::cube("rgb123", Some("38;5;67"))]
    #[case::gray("gray3", Some("38;5;235"))]
    #[case::prefix("color12x", Some("38;5;12"))]
    #[case::unknown("nope", None)]
    #[case::cube_out_of_range("rgb678", None)]
    fn reads_a_colour(#[case] name: &str, #[case] want: Option<&str>) {
        assert_eq!(color_code(name).as_deref(), want);
    }
}
