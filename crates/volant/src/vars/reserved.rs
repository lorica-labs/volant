// SPDX-License-Identifier: GPL-3.0-or-later
//! The names a variable should not take: `ansible/vars/reserved.py` (2.19.12), the templating
//! globals and every keyword of a play, a role, a block and a task.

use crate::playbook::Origin;

/// `_RESERVED_NAMES`, measured on ansible-core 2.19.12. `vars` is left out: the reference adds
/// it itself and never warns about it.
const RESERVED: &[&str] = &[
    "action",
    "always",
    "any_errors_fatal",
    "args",
    "async",
    "async_val",
    "become",
    "become_exe",
    "become_flags",
    "become_method",
    "become_user",
    "block",
    "changed_when",
    "check_mode",
    "collections",
    "connection",
    "cycler",
    "debugger",
    "delay",
    "delegate_facts",
    "delegate_to",
    "dict",
    "diff",
    "environment",
    "fact_path",
    "failed_when",
    "force_handlers",
    "gather_facts",
    "gather_timeout",
    "handlers",
    "hosts",
    "ignore_errors",
    "ignore_unreachable",
    "joiner",
    "lipsum",
    "local_action",
    "lookup",
    "loop",
    "loop_control",
    "loop_with",
    "max_fail_percentage",
    "module_defaults",
    "name",
    "namespace",
    "no_log",
    "notify",
    "now",
    "omit",
    "order",
    "poll",
    "port",
    "post_tasks",
    "pre_tasks",
    "q",
    "query",
    "range",
    "register",
    "remote_user",
    "rescue",
    "retries",
    "roles",
    "run_once",
    "serial",
    "strategy",
    "tags",
    "tasks",
    "throttle",
    "timeout",
    "undef",
    "until",
    "vars_files",
    "vars_prompt",
    "when",
    "with_",
];

/// Warns once per place when `name` is reserved, as `warn_if_reserved` does: measured,
/// `[WARNING]: Found variable using reserved name 'query'.` and the place the name was written.
pub(crate) fn warn_if_reserved(name: &str, origin: Option<&Origin>) {
    if is_reserved(name) {
        crate::render::warn_once(&message(name, origin));
    }
}

/// The warning for a `register:` that names a reserved variable, as the line a task's result
/// carries, or `None`. Measured on ansible-core 2.19.12: it comes as the result is registered,
/// after the task's own warnings and before its line, at the name, once per place for the run.
pub(crate) fn register_warning(name: &str, origin: Option<&Origin>) -> Option<String> {
    warning(name, origin).map(|text| format!("{}{text}", crate::render::RAW_WARNING))
}

/// The warning for a variable called `name`, written at `origin`, when that is a reserved name.
pub(crate) fn warning(name: &str, origin: Option<&Origin>) -> Option<String> {
    is_reserved(name).then(|| message(name, origin))
}

fn message(name: &str, origin: Option<&Origin>) -> String {
    let place = origin
        .map(|o| format!("{}\n\n", crate::render::source_context(o)))
        .unwrap_or_default();
    format!("[WARNING]: Found variable using reserved name '{name}'.\n{place}")
}

/// The `-e` warnings, held until a play gathers its hosts' variables: measured on ansible-core
/// 2.19.12, a play warns about them first, and `ansible-inventory` never does.
static EXTRA: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Holds the warning for the `-e` name `name`, written at `origin` in a file.
pub(crate) fn hold_extra(name: &str, origin: Option<&Origin>) {
    if is_reserved(name) {
        let mut held = EXTRA
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        held.push(message(name, origin));
    }
}

/// Whether a variable named `name` draws the warning.
pub(crate) fn is_reserved(name: &str) -> bool {
    RESERVED.contains(&name)
}

/// Where a top-level `name:` of a YAML vars file is written: the first line that starts with it.
pub(crate) fn top_level_key(path: &str, text: &str, name: &str) -> Option<Origin> {
    let line = text.lines().position(|l| {
        l.strip_prefix(name)
            .is_some_and(|rest| rest.trim_start().starts_with(':'))
    })?;
    Some(Origin {
        path: path.into(),
        line: line + 1,
        col: 1,
    })
}

/// [`hold_extra`] for a name no file holds: measured, `-e tags=x` is `Origin: <CLI option
/// '-e'>` and inline JSON `Origin: <unknown>`, each followed by the name.
pub(crate) fn hold_extra_described(name: &str, description: &str) {
    if is_reserved(name) {
        let mut held = EXTRA
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        held.push(format!(
            "[WARNING]: Found variable using reserved name '{name}'.\nOrigin: {description}\n\n{name}\n\n"
        ));
    }
}

/// Prints the held `-e` warnings, once.
pub(crate) fn warn_extra() {
    let held = std::mem::take(
        &mut *EXTRA
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    held.iter().for_each(|m| crate::render::warn_once(m));
}

/// Where the key `name` is written, from where its value is: on the value's line, before it, or
/// on a line above for a block value. An INI place, a whole line, is already the key's.
pub(crate) fn key_origin(name: &str, tree: Option<&crate::tags::TagTree>) -> Option<Origin> {
    let id = crate::tags::get(tree?.own()).origin?;
    let (path, line, col) = crate::tags::origin_place(id)?;
    let (line, col) = (line as usize, col as usize);
    if line == 0 || col == 0 {
        return Some(Origin {
            path: path.to_string().into(),
            line,
            col: 0,
        });
    }
    let text = std::fs::read_to_string(&*path).ok()?;
    let lines: Vec<&str> = text.lines().collect();
    let at = |l: &str, before: usize| {
        l.char_indices()
            .take_while(|(i, _)| *i < before)
            .map(|(i, _)| i)
            .find(|&i| {
                l[i..].strip_prefix(name).is_some_and(|rest| {
                    rest.trim_start().starts_with(':')
                        && !l[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_')
                })
            })
    };
    let found = (1..=line).rev().take(50).find_map(|l| {
        let text = lines.get(l - 1)?;
        let before = if l == line { col - 1 } else { text.len() };
        at(text, before).map(|i| (l, text[..i].chars().count() + 1))
    })?;
    Some(Origin {
        path: path.to_string().into(),
        line: found.0,
        col: found.1,
    })
}

impl super::VarStore {
    /// Warns about the reserved names of the `-e` options, then about each one a host of
    /// `hosts` reads from the inventory or from a `group_vars` or `host_vars` file, as
    /// ansible-core 2.19.12 does when a play first gathers its hosts' variables.
    pub fn warn_reserved_names(&self, hosts: &[String]) {
        warn_extra();
        hosts.iter().for_each(|host| self.warn_reserved_of(host));
    }

    /// The reserved names `host` reads, in the order the reference merges them: the groups'
    /// inventory variables, `all` first, then the `group_vars` files, then the host's own
    /// inventory variables and `host_vars` files. A name the host gets from more than one place
    /// is warned at the first. `ansible-inventory` warns this way, without the `-e` names.
    pub fn warn_reserved_of(&self, host: &str) {
        let groups: Vec<&str> = std::iter::once("all")
            .chain(
                self.group_names
                    .get(host)
                    .into_iter()
                    .flatten()
                    .map(String::as_str),
            )
            .collect();
        let mut layers: Vec<crate::tags::Tagged> = groups
            .iter()
            .map(|g| self.dynamic.tagged_group_vars(g))
            .collect();
        for files in &self.group_files {
            layers.extend(groups.iter().filter_map(|g| files.get(*g)).cloned());
        }
        layers.extend(self.host_line_vars.get(host).cloned());
        layers.extend(self.host_files.iter().filter_map(|f| f.get(host)).cloned());
        let mut seen = std::collections::BTreeSet::new();
        for layer in &layers {
            for name in layer.keys() {
                if seen.insert(name.clone()) && is_reserved(name) {
                    warn_if_reserved(name, key_origin(name, layer.tree(name)).as_ref());
                }
            }
        }
    }
}
