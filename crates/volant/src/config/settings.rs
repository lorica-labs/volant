// SPDX-License-Identifier: GPL-3.0-or-later
//! One setting at a time: integers, switches and the few values with a closed set of names.

/// `[volant] host_named_paths`: what a `template`, `copy`, `script`, `unarchive` or `assemble`
/// task does with a controller `src` that a managed host named, through a gathered fact or a
/// registered result.
///
/// Measured on ansible-core 2.19.12: the reference reads whatever readable controller file such a
/// name points at and sends it, or its rendering, to the host. `Allow` does the same. The two
/// other modes tighten it. A `fetch` whose `dest` a host named follows the same word: see
/// `host_named_dest_dirs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HostNamedPaths {
    /// The reference's behaviour: the file is looked up and sent.
    #[default]
    Allow,
    /// The file is sent only when its path stays inside the directories where the author keeps
    /// the files of the task: the playbook's, the role's and the ones the reference searches.
    Contained,
    /// The name is refused before any path is looked up.
    Refuse,
}

impl HostNamedPaths {
    /// The mode a word names.
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "allow" => Some(Self::Allow),
            "contained" => Some(Self::Contained),
            "refuse" => Some(Self::Refuse),
            _ => None,
        }
    }
}

/// An integer setting, or the reference's own refusal for one that is not an integer.
///
/// Measured against ansible-core 2.19.12 on the development machine: `forks = many` in
/// `ansible.cfg` prints `ERROR: Config 'DEFAULT_FORKS' from '<path>' has an invalid value:
/// Invalid value provided for 'integer': 'many'` and exits **5**, before any play header;
/// `timeout = abc` prints the same with `DEFAULT_TIMEOUT`, and `ANSIBLE_TIMEOUT=abc` prints it
/// with `env: ANSIBLE_TIMEOUT` as the origin. Silently keeping the default instead - which is
/// what `timeout` used to do from both its sources - runs the playbook with a value the
/// operator never wrote and the reference never accepted.
///
/// The sign is kept, because the two settings that read integers do different things with it;
/// see [`forks`] and [`timeout_secs`].
pub(super) fn integer(name: &str, origin: &str, value: &str) -> anyhow::Result<i64> {
    let value = value.trim();
    value.parse::<i64>().map_err(|_| {
        crate::stats::Refusal::at(
            5,
            format!(
                "Config '{name}' from '{origin}' has an invalid value: Invalid value provided for 'integer': '{value}'"
            ),
        )
    })
}

/// The integer setting `name` as the variable `var` gives it, `None` when it is not set. A
/// variable that is set and empty gives `default`, ansible-core's own, whatever the file says.
pub(super) fn env_integer(name: &str, var: &str, default: i64) -> anyhow::Result<Option<i64>> {
    match std::env::var(var) {
        Ok(value) if value.is_empty() => Ok(Some(default)),
        Ok(value) => integer(name, &format!("env: {var}"), &value).map(Some),
        Err(_) => Ok(None),
    }
}

/// A setting with a closed list of words, refused with the reference's own words otherwise.
pub(super) fn choice<'v>(
    name: &str,
    origin: &str,
    value: &'v str,
    valid: &[&str],
) -> anyhow::Result<&'v str> {
    let value = value.trim();
    if valid.contains(&value) {
        return Ok(value);
    }
    Err(crate::stats::Refusal::at(
        5,
        format!(
            "Config '{name}' from '{origin}' has an invalid value '{value}'. Valid values are: {}.",
            valid.join(", ")
        ),
    ))
}

/// The fact cache plugin a setting names, with the two the engine has by their short names. Any
/// other is ansible-core's to load when the run starts.
pub(super) fn cache_plugin(value: &str) -> String {
    match value.trim() {
        "" => "memory".to_string(),
        name @ ("memory" | "jsonfile" | "ansible.builtin.memory" | "ansible.builtin.jsonfile") => {
            name.trim_start_matches("ansible.builtin.").to_string()
        }
        other => other.to_string(),
    }
}

/// The `gathering` policy: one of the three words the reference knows, refused otherwise.
pub(super) fn gathering(value: &str, origin: &str) -> anyhow::Result<String> {
    let valid = ["implicit", "explicit", "smart"];
    choice("DEFAULT_GATHERING", origin, value, &valid).map(str::to_string)
}

/// `hash_behaviour`: whether a variable set at two levels merges its dictionaries.
pub(super) fn hash_merge(value: &str, origin: &str) -> anyhow::Result<bool> {
    let valid = ["replace", "merge"];
    Ok(choice("DEFAULT_HASH_BEHAVIOUR", origin, value, &valid)? == "merge")
}

/// `duplicate_dict_key`: what a key written twice in a YAML mapping does.
pub(super) fn duplicate_key(value: &str, origin: &str) -> anyhow::Result<Option<String>> {
    let valid = ["error", "warn", "ignore"];
    let word = choice("DUPLICATE_YAML_DICT_KEY", origin, value, &valid)?;
    Ok(Some(word.to_string()))
}

/// `[volant] shadow_runs`: a whole number of at least 1, refused otherwise.
pub(super) fn shadow_runs(value: &str, origin: &str) -> anyhow::Result<u32> {
    value.trim().parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(|| {
        crate::stats::Refusal::at(
            5,
            format!(
                "Config 'VOLANT_SHADOW_RUNS' from '{origin}' has an invalid value: '{}'; expected a whole number of at least 1",
                value.trim()
            ),
        )
    })
}

/// `[volant] shadow_coverage`: a share from 0 to 1, kept in thousandths, refused otherwise.
pub(super) fn shadow_coverage(value: &str, origin: &str) -> anyhow::Result<u32> {
    let share = value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|x| (0.0..=1.0).contains(x));
    share.map(|x| (x * 1000.0).round() as u32).ok_or_else(|| {
        crate::stats::Refusal::at(
            5,
            format!(
                "Config 'VOLANT_SHADOW_COVERAGE' from '{origin}' has an invalid value: '{}'; expected a number from 0 to 1",
                value.trim()
            ),
        )
    })
}

/// `[volant] runtime`: one of its three words, refused otherwise.
pub(super) fn runtime_mode(value: &str, origin: &str) -> anyhow::Result<crate::runtime::Mode> {
    crate::runtime::Mode::parse(value.trim()).ok_or_else(|| {
        crate::stats::Refusal::at(
            5,
            format!(
                "Config 'VOLANT_RUNTIME' from '{origin}' has an invalid value: '{}'; expected one of auto, managed, system",
                value.trim()
            ),
        )
    })
}

/// `[volant] host_named_paths`: one of its three words, refused otherwise.
pub(super) fn host_named_paths(value: &str, origin: &str) -> anyhow::Result<HostNamedPaths> {
    HostNamedPaths::parse(value.trim()).ok_or_else(|| {
        crate::stats::Refusal::at(
            5,
            format!(
                "Config 'VOLANT_HOST_NAMED_PATHS' from '{origin}' has an invalid value: '{}'; expected one of allow, contained, refuse",
                value.trim()
            ),
        )
    })
}

/// `[volant] host_named_dest_dirs`: a list of absolute directories, split on
/// [`crate::dirs::LIST_SEPARATOR`], refused when an entry is empty, relative, written with `~` or
/// `..`, or the root directory (which would hold every path). An empty value is an empty list, which is not the same as no key. Nothing
/// is looked up here: a directory that does not exist yet is checked when a `fetch` uses it.
pub(super) fn host_named_dest_dirs(
    value: &str,
    origin: &str,
) -> anyhow::Result<Option<Vec<std::path::PathBuf>>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(Some(Vec::new()));
    }
    value
        .split(crate::dirs::LIST_SEPARATOR)
        .map(|entry| {
            let entry = entry.trim();
            let path = std::path::Path::new(entry);
            let why = if entry.is_empty() {
                "is empty"
            } else if !path.is_absolute() {
                "is not an absolute path"
            } else if path
                .components()
                .any(|part| part == std::path::Component::ParentDir)
            {
                "has a '..' component"
            } else if path.parent().is_none() {
                "is the root directory"
            } else {
                return Ok(path.to_path_buf());
            };
            Err(crate::stats::Refusal::at(
                5,
                format!(
                    "Config 'VOLANT_HOST_NAMED_DEST_DIRS' from '{origin}' has an invalid value: '{value}'; expected a {} list of absolute directories (entry '{entry}' {why})",
                    crate::dirs::LIST_KIND
                ),
            ))
        })
        .collect::<anyhow::Result<Vec<_>>>()
        .map(Some)
}

/// A negative `forks` is clamped to zero, where the single startup check refuses it with the
/// reference's own words and the same exit 2 a literal zero gets: measured, `forks = -1` exits
/// 2 with `The number of processes (--forks) must be >= 1`.
pub(super) fn forks(n: i64) -> usize {
    n.max(0) as usize
}

/// The words ansible-core's `boolean()` knows, in any case. `None` for any other word.
pub(crate) fn switch(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" | "on" | "1" | "true" | "t" | "1.0" => Some(true),
        "n" | "no" | "off" | "0" | "false" | "f" | "0.0" => Some(false),
        _ => None,
    }
}

/// A switch as the reference reads a boolean setting, `boolean(strict=False)`: every word
/// [`switch`] does not read as true is false, an empty one included, with no error.
pub(crate) fn callback_flag(value: &str) -> bool {
    switch(value) == Some(true)
}

/// A switch that has to be one, or the refusal the integer settings get, worded for a boolean.
///
/// The reference reads every word it does not know as `false`; `native_modules = maybe` read that
/// way would turn natives off without a word, and a comparison run between the two paths would
/// compare nothing. For a setting of ansible-core's, an empty word is `false` there and here: CI systems
/// export variables with no value.
pub(super) fn boolean(name: &str, origin: &str, value: &str) -> anyhow::Result<bool> {
    if value.trim().is_empty() && !name.starts_with("VOLANT_") {
        return Ok(false);
    }
    switch(value).ok_or_else(|| {
        crate::stats::Refusal::at(
            5,
            format!(
                "Config '{name}' from '{origin}' has an invalid value: Invalid value provided for 'boolean': '{}'",
                value.trim()
            ),
        )
    })
}

/// The switches the environment sets, each refused the way [`boolean`] refuses a word.
pub(super) fn read_switches(config: &mut super::Config) -> anyhow::Result<()> {
    for (name, setting, env) in [
        (
            "VOLANT_NATIVE_MODULES",
            &mut config.native_modules,
            "VOLANT_NATIVE_MODULES",
        ),
        (
            "DEFAULT_KEEP_REMOTE_FILES",
            &mut config.keep_remote_files,
            "ANSIBLE_KEEP_REMOTE_FILES",
        ),
    ] {
        if let Ok(value) = std::env::var(env) {
            *setting = boolean(name, &format!("env: {env}"), &value)?;
        }
    }
    Ok(())
}

/// A negative connection timeout is refused where it is read, rather than clamped.
///
/// Measured on ansible-core 2.19.12: `timeout = -1` is passed straight to `ssh`, which answers
/// `command-line line 0: invalid time value`, and every host of the run comes back UNREACHABLE
/// at exit 4. So the reference does not run with it either. Clamping it to zero here would
/// instead mean `ConnectTimeout=0`, which is no limit at all - a connection that hangs for as
/// long as the kernel allows, from a line the operator wrote to make it hang less. It is
/// refused before the first connection instead, with the exit 2 the other unusable startup
/// number gets.
pub(super) fn timeout_secs(n: i64, origin: &str) -> anyhow::Result<u64> {
    u64::try_from(n).map_err(|_| {
        crate::stats::Refusal::at(
            2,
            format!("The connection timeout from '{origin}' must be >= 0, got {n}"),
        )
    })
}

/// `enable_task_debugger` as the last [`super::Config::load`] read it. The executor is handed the
/// options of a run, not its configuration, and this is the one setting the debugger reads.
/// One value per process: each load overwrites it, so two configurations loaded side by side
/// share whichever came last, which holds while a process runs one playbook command.
static TASK_DEBUGGER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(super) fn set_task_debugger(on: bool) {
    TASK_DEBUGGER.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether `enable_task_debugger` is on; off when no configuration was loaded.
pub(crate) fn task_debugger() -> bool {
    TASK_DEBUGGER.load(std::sync::atomic::Ordering::Relaxed)
}
