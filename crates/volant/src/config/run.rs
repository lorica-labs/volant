// SPDX-License-Identifier: GPL-3.0-or-later
//! The settings that change how a run behaves rather than how it connects or prints:
//! `task_timeout`, `inject_facts_as_vars`, `any_errors_fatal`, `error_on_missing_handler`,
//! `host_pattern_mismatch`, `retry_files_enabled`, `retry_files_save_path`,
//! `inventory_unparsed_warning`, `worker_session_isolation` and the `jsonfile` cache's
//! `persist_metadata`.

use std::collections::BTreeSet;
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
    /// Whether `inject_facts` is the default, which no file or variable set.
    pub inject_facts_default: bool,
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
    /// `[jsonfile_cache] persist_metadata`: whether the `jsonfile` fact cache keeps each value's
    /// tags, under a file name that carries the schema; without them it holds the plain facts.
    pub cache_metadata: bool,
    /// `[defaults] worker_session_isolation`: whether a command runs in a session of its own,
    /// with no access to the controller's terminal. `ansible_worker_session_isolation` overrides it.
    pub session_isolation: bool,
    /// Where `stdout_callback` was set, as a deprecation's `Origin:` names it, and the text it
    /// quotes below: `<Config env: ANSIBLE_STDOUT_CALLBACK>` and the value, or the file and key.
    pub stdout_origin: Option<(String, Option<String>)>,
    /// `[defaults] collections_on_ansible_version_mismatch` is `error`: a collection whose
    /// `requires_ansible` excludes this release hides its roles. The Python helper reads the
    /// setting itself for modules.
    pub collections_mismatch_error: bool,
    /// The same setting is `ignore`: ansible-galaxy installs a collection whatever its
    /// `requires_ansible` says.
    pub collections_mismatch_ignore: bool,
    /// The `ansible.cfg` keys the file sets, by section.
    ini_keys: BTreeSet<(String, String)>,
    /// The deprecations of the settings the file or the environment sets.
    deprecated: Vec<String>,
}

impl Default for Run {
    fn default() -> Self {
        Self {
            task_timeout: 0,
            inject_facts: true,
            inject_facts_default: true,
            any_errors_fatal: false,
            error_on_missing_handler: true,
            host_pattern_mismatch: Mismatch::Warning,
            retry_files: false,
            retry_path: None,
            unparsed_warning: true,
            cache_metadata: true,
            session_isolation: true,
            stdout_origin: None,
            collections_mismatch_error: false,
            collections_mismatch_ignore: false,
            ini_keys: BTreeSet::new(),
            deprecated: Vec::new(),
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
                self.inject_facts_default = false;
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
            ("defaults", "stdout_callback") => {
                let origin = format!("{origin} (section 'defaults' option 'stdout_callback')");
                self.stdout_origin = Some((origin, None));
            }
            ("defaults", "collections_on_ansible_version_mismatch") => {
                self.collections_mismatch_error = value.trim() == "error";
                self.collections_mismatch_ignore = value.trim() == "ignore";
            }
            ("inventory", "inventory_unparsed_warning") => {
                self.unparsed_warning = boolean("INVENTORY_UNPARSED_WARNING", origin, value)?;
            }
            ("jsonfile_cache", "persist_metadata") => {
                self.cache_metadata = boolean("persist_metadata", origin, value)?;
            }
            ("defaults", "worker_session_isolation") => {
                self.session_isolation = boolean("WORKER_SESSION_ISOLATION", origin, value)?;
            }
            _ => {}
        }
        self.ini_keys.insert((section.to_string(), key.to_string()));
        Ok(())
    }

    /// The deprecation of each deprecated setting that is set, in the reference's words.
    pub(crate) fn retired_notices(&self) -> impl Iterator<Item = &String> + '_ {
        self.deprecated.iter()
    }

    /// The environment variables of the same settings, which win over the file. Ends by
    /// publishing the result for [`run`].
    pub(super) fn env(&mut self) -> anyhow::Result<()> {
        self.deprecated = super::deprecated::notices(
            |var| std::env::var_os(var).is_some(),
            |section, key| {
                self.ini_keys
                    .contains(&(section.to_string(), key.to_string()))
            },
        );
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
            (
                "ANSIBLE_CACHE_JSONFILE_PERSIST_METADATA",
                "persist_metadata",
                &mut self.cache_metadata,
            ),
            (
                "ANSIBLE_WORKER_SESSION_ISOLATION",
                "WORKER_SESSION_ISOLATION",
                &mut self.session_isolation,
            ),
        ] {
            if let Some((value, origin)) = var(name) {
                *flag = boolean(setting, &origin, &value)?;
            }
        }
        if var("ANSIBLE_INJECT_FACT_VARS").is_some() {
            self.inject_facts_default = false;
        }
        if let Some((value, _)) = var("ANSIBLE_COLLECTIONS_ON_ANSIBLE_VERSION_MISMATCH") {
            self.collections_mismatch_error = value.trim() == "error";
            self.collections_mismatch_ignore = value.trim() == "ignore";
        }
        if let Ok(value) = std::env::var("ANSIBLE_STDOUT_CALLBACK") {
            let origin = "<Config env: ANSIBLE_STDOUT_CALLBACK>".to_string();
            self.stdout_origin = Some((origin, Some(value)));
        }
        if let Some((value, origin)) = var("ANSIBLE_HOST_PATTERN_MISMATCH") {
            self.host_pattern_mismatch = mismatch(&value, &origin)?;
        }
        if let Ok(value) = std::env::var("ANSIBLE_RETRY_FILES_SAVE_PATH") {
            self.set_path(&value, &std::env::current_dir().unwrap_or_default());
        }
        crate::template::set_facts_deprecated(self.inject_facts && self.inject_facts_default);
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
