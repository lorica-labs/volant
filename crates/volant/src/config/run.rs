// SPDX-License-Identifier: GPL-3.0-or-later
//! The settings that change how a run behaves rather than how it connects or prints:
//! `task_timeout`, `inject_facts_as_vars`, `any_errors_fatal`, `error_on_missing_handler`,
//! `host_pattern_mismatch`, `retry_files_enabled`, `retry_files_save_path` and
//! `inventory_unparsed_warning`.

use std::path::{Path, PathBuf};
use std::sync::RwLock;

use super::paths::expand_home;
use super::settings::{boolean, integer};

/// What a host pattern that matches nothing does: `host_pattern_mismatch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mismatch {
    /// A warning, and the pattern is ignored. The reference's default.
    #[default]
    Warning,
    /// A refusal: the run ends with exit code 1 before any play.
    Error,
    /// Nothing is said.
    Ignore,
}

/// The run settings, as `ansible.cfg` and the environment give them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// `[defaults] task_timeout`: the `timeout` of a task that sets none, in seconds; 0 is no limit.
    pub task_timeout: u64,
    /// `[defaults] inject_facts_as_vars`: whether gathered facts also answer as `ansible_<name>`.
    pub inject_facts: bool,
    /// `[defaults] any_errors_fatal`: the default of the play keyword.
    pub any_errors_fatal: bool,
    /// `[defaults] error_on_missing_handler`: whether a `notify` naming no handler fails the task.
    pub error_on_missing_handler: bool,
    /// `[inventory] host_pattern_mismatch`.
    pub host_pattern_mismatch: Mismatch,
    /// `[defaults] retry_files_enabled`: write `<playbook>.retry` when a host failed.
    pub retry_files: bool,
    /// `[defaults] retry_files_save_path`: where those files go, beside the playbook when unset.
    pub retry_path: Option<PathBuf>,
    /// `[inventory] inventory_unparsed_warning`: warn when no source parsed.
    pub unparsed_warning: bool,
    /// The [`RETIRED`] settings the file or the environment holds, one bit each.
    retired: u8,
}

const NO_USE: &str = "Reason: This option is no longer used in the Ansible Core code base.\nAlternatives: There is no alternative at the moment. A different mechanism would have to be implemented in the current code base.";

/// The settings ansible-core 2.19.12 deprecates that change nothing here: section, key, variable,
/// name and reason, in the order it warns about them.
const RETIRED: [(&str, &str, &str, &str, &str); 4] = [
    (
        "defaults",
        "jinja2_extensions",
        "ANSIBLE_JINJA2_EXTENSIONS",
        "DEFAULT_JINJA2_EXTENSIONS",
        "Reason: Jinja2 extensions have been deprecated\nAlternatives: Ansible-supported Jinja plugins (tests, filters, lookups).",
    ),
    (
        "defaults",
        "null_representation",
        "ANSIBLE_NULL_REPRESENTATION",
        "DEFAULT_NULL_REPRESENTATION",
        NO_USE,
    ),
    (
        "defaults",
        "error_on_undefined_vars",
        "ANSIBLE_ERROR_ON_UNDEFINED_VARS",
        "DEFAULT_UNDEFINED_VAR_BEHAVIOR",
        NO_USE,
    ),
    (
        "jinja2",
        "dont_type_filters",
        "ANSIBLE_STRING_TYPE_FILTERS",
        "STRING_TYPE_FILTERS",
        "Reason: This option has no effect.\nAlternatives: None; native types returned from filters are always preserved.",
    ),
];

impl Default for Run {
    fn default() -> Self {
        Self {
            task_timeout: 0,
            inject_facts: true,
            any_errors_fatal: false,
            error_on_missing_handler: true,
            host_pattern_mismatch: Mismatch::Warning,
            retry_files: false,
            retry_path: None,
            unparsed_warning: true,
            retired: 0,
        }
    }
}

/// The settings of the last configuration loaded. The compile step, the fact store and the
/// strategy read them where they are handed no configuration; one value per process, like
/// `task_debugger`.
static CURRENT: RwLock<Option<Run>> = RwLock::new(None);

/// The run settings: the defaults when no configuration was loaded.
pub(crate) fn run() -> Run {
    CURRENT
        .read()
        .expect("run settings lock")
        .clone()
        .unwrap_or_default()
}

impl Run {
    /// The `timeout` a play's tasks start from when the play names none, `None` for no limit.
    /// A play that wrote the keyword as a template keeps its own.
    pub(crate) fn timeout_default(&self, templated: bool) -> Option<u64> {
        (self.task_timeout > 0 && !templated).then_some(self.task_timeout)
    }

    /// The `any_errors_fatal` a play's tasks start from when the play names none.
    pub(crate) fn fatal_default(&self, templated: bool) -> Option<bool> {
        (self.any_errors_fatal && !templated).then_some(true)
    }

    /// Reads one key of `ansible.cfg`; a key that is not one of these is left alone.
    pub(super) fn ini(
        &mut self,
        section: &str,
        key: &str,
        value: &str,
        origin: &str,
        base: &Path,
    ) -> anyhow::Result<()> {
        match (section, key) {
            ("defaults", "task_timeout") => self.set_timeout(value, origin)?,
            ("defaults", "inject_facts_as_vars") => {
                self.inject_facts = boolean("INJECT_FACTS_AS_VARS", origin, value)?;
            }
            ("defaults", "any_errors_fatal") => {
                self.any_errors_fatal = boolean("ANY_ERRORS_FATAL", origin, value)?;
            }
            ("defaults", "error_on_missing_handler") => {
                self.error_on_missing_handler = boolean("ERROR_ON_MISSING_HANDLER", origin, value)?;
            }
            ("inventory", "host_pattern_mismatch") => {
                self.host_pattern_mismatch = mismatch(value, origin)?;
            }
            ("defaults", "retry_files_enabled") => {
                self.retry_files = boolean("RETRY_FILES_ENABLED", origin, value)?;
            }
            ("defaults", "retry_files_save_path") => self.set_path(value, base),
            ("inventory", "inventory_unparsed_warning") => {
                self.unparsed_warning = boolean("INVENTORY_UNPARSED_WARNING", origin, value)?;
            }
            _ => {}
        }
        if let Some(at) = RETIRED.iter().position(|r| (r.0, r.1) == (section, key)) {
            self.retired |= 1 << at;
        }
        Ok(())
    }

    /// The deprecation of each retired setting that is set.
    pub(crate) fn retired_notices(&self) -> impl Iterator<Item = String> + '_ {
        RETIRED
            .iter()
            .enumerate()
            .filter(|(at, _)| self.retired & (1 << at) != 0)
            .map(|(_, (_, _, _, name, reason))| {
                format!(
                    "{name} option. {reason} This feature will be removed from ansible-core version 2.23."
                )
            })
    }

    /// The environment variables of the same settings, which win over the file. Ends by
    /// publishing the result for [`run`].
    pub(super) fn env(&mut self) -> anyhow::Result<()> {
        for (at, retired) in RETIRED.iter().enumerate() {
            if std::env::var_os(retired.2).is_some() {
                self.retired |= 1 << at;
            }
        }
        let var = |name: &str| {
            std::env::var(name)
                .ok()
                .map(|v| (v, format!("env: {name}")))
        };
        if let Some((value, origin)) = var("ANSIBLE_TASK_TIMEOUT") {
            self.set_timeout(&value, &origin)?;
        }
        for (name, setting, flag) in [
            (
                "ANSIBLE_INJECT_FACT_VARS",
                "INJECT_FACTS_AS_VARS",
                &mut self.inject_facts,
            ),
            (
                "ANSIBLE_ANY_ERRORS_FATAL",
                "ANY_ERRORS_FATAL",
                &mut self.any_errors_fatal,
            ),
            (
                "ANSIBLE_ERROR_ON_MISSING_HANDLER",
                "ERROR_ON_MISSING_HANDLER",
                &mut self.error_on_missing_handler,
            ),
            (
                "ANSIBLE_RETRY_FILES_ENABLED",
                "RETRY_FILES_ENABLED",
                &mut self.retry_files,
            ),
            (
                "ANSIBLE_INVENTORY_UNPARSED_WARNING",
                "INVENTORY_UNPARSED_WARNING",
                &mut self.unparsed_warning,
            ),
        ] {
            if let Some((value, origin)) = var(name) {
                *flag = boolean(setting, &origin, &value)?;
            }
        }
        if let Some((value, origin)) = var("ANSIBLE_HOST_PATTERN_MISMATCH") {
            self.host_pattern_mismatch = mismatch(&value, &origin)?;
        }
        if let Ok(value) = std::env::var("ANSIBLE_RETRY_FILES_SAVE_PATH") {
            self.set_path(&value, &std::env::current_dir().unwrap_or_default());
        }
        *CURRENT.write().expect("run settings lock") = Some(self.clone());
        Ok(())
    }

    fn set_timeout(&mut self, value: &str, origin: &str) -> anyhow::Result<()> {
        let seconds = integer("TASK_TIMEOUT", origin, value)?;
        self.task_timeout = u64::try_from(seconds).unwrap_or(0);
        Ok(())
    }

    /// A blank path is no path: the file then goes beside the playbook.
    fn set_path(&mut self, value: &str, base: &Path) {
        let value = value.trim();
        self.retry_path = (!value.is_empty()).then(|| expand_home(value, base));
    }
}

/// `host_pattern_mismatch`: one of its three words, refused otherwise.
fn mismatch(value: &str, origin: &str) -> anyhow::Result<Mismatch> {
    match value.trim() {
        "warning" => Ok(Mismatch::Warning),
        "error" => Ok(Mismatch::Error),
        "ignore" => Ok(Mismatch::Ignore),
        other => Err(crate::stats::Refusal::at(
            5,
            format!(
                "Config 'HOST_PATTERN_MISMATCH' from '{origin}' has an invalid value: '{other}'; expected one of warning, error, ignore"
            ),
        )),
    }
}
