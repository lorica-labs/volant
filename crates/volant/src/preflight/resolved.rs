// SPDX-License-Identifier: GPL-3.0-or-later
//! Refusing what the Python helper answered for a module name, and the collections' own actions.

use anyhow::bail;

use super::CODE;
use crate::action_plugins;
use crate::playbook::PlayTask;
use crate::stats::Refusal;

/// The reference's sentence for a name nothing answers to.
pub(super) fn unresolved(task: &str, module: &str) -> String {
    format!("task '{task}': {}", unresolved_tail(module))
}

pub(super) fn unresolved_tail(module: &str) -> String {
    format!(
        "couldn't resolve module/action '{module}'. This often indicates a misspelling, missing collection, or incorrect module path."
    )
}

/// A module the `plugin_filters_cfg` file rejects, refused at its task as a name nothing
/// answers to.
pub(super) fn rejected(task: &PlayTask) -> anyhow::Error {
    Refusal::unresolved(
        CODE,
        unresolved(&task.name, &task.module),
        Unresolved {
            task: task.name.clone(),
            module: task.module.clone(),
            collection: None,
            said: None,
            origin: task.origin.clone(),
        },
    )
}

/// The warning the reference gives a name whose collection nobody installed, under the full name
/// the loader looked for.
pub(crate) fn load_warning(module: &str, collection: &str) -> String {
    let full = if module.contains('.') {
        module.to_string()
    } else {
        format!("{collection}.{module}")
    };
    crate::transport::plugin_load_warning(&full, collection)
}

/// Whether the task names its module in an `action:` or `local_action:` statement, which the
/// reference resolves only when the task runs: measured on ansible-core 2.19.12, such a task a
/// `when` skips needs nothing, and one that runs fails with `Cannot resolve`.
pub(crate) fn resolved_at_run(task: &PlayTask) -> bool {
    task.value_origins.contains_key("action.value")
}

/// What [`crate::python::missing`] says of the module of a task [`resolved_at_run`]: `Some` when
/// nothing answers to it, with the collection to install, if one would.
pub(crate) fn missing_at_run(task: &PlayTask) -> Option<Option<String>> {
    resolved_at_run(task)
        .then(|| crate::python::missing(&task.module))
        .flatten()
}

/// Every `(task, module)` of a compiled play whose module only the controller's ansible-core can
/// answer, set aside by [`super::check_task`] for it to resolve before the run.
pub(crate) fn collection_modules(compiled: &crate::compile::Compiled) -> Vec<(String, String)> {
    set_aside(compiled)
        .filter(|task| !resolved_at_run(task))
        .map(|task| (task.name.clone(), task.module.clone()))
        .collect()
}

pub(super) fn set_aside(compiled: &crate::compile::Compiled) -> impl Iterator<Item = &PlayTask> {
    resolvable(
        compiled
            .steps
            .iter()
            .filter(|step| !matches!(step.kind, crate::compile::StepKind::Flush { .. }))
            .map(|step| &step.task)
            .chain(compiled.handlers.iter().map(|handler| &handler.task)),
    )
}

/// The tasks among `tasks` whose module only the controller's ansible-core can answer to.
fn resolvable<'a>(tasks: impl Iterator<Item = &'a PlayTask>) -> impl Iterator<Item = &'a PlayTask> {
    tasks
        // A module named by a template is known only once it renders, when the task runs.
        .filter(|task| task.deferred.module.is_none())
        .filter(|task| crate::python::is_resolved_name(&task.module))
}

/// [`collection_modules`] of the tasks the tag selection dropped, which the reference resolves
/// all the same.
pub(crate) fn unselected_modules(compiled: &crate::compile::Compiled) -> Vec<(String, String)> {
    resolvable(compiled.unselected.iter())
        .filter(|task| !resolved_at_run(task))
        .map(|task| (task.name.clone(), task.module.clone()))
        .collect()
}

/// [`check_resolved`] for names no union is built for: the tasks of a listing or a syntax check,
/// and those the tag selection dropped. Asked of `helper` when the run has one, else of one
/// started here. A controller with no ansible-core has nothing to ask, and the names pass.
pub(crate) fn check_names(
    named: &[(String, String)],
    plugin_dirs: &[std::path::PathBuf],
    helper: Option<&mut crate::python::PythonBuilder>,
) -> anyhow::Result<()> {
    if named.is_empty() {
        return Ok(());
    }
    let mut started = None;
    let helper = match helper {
        Some(helper) => helper,
        None => match crate::python::PythonBuilder::start_installing(false) {
            Ok(mut helper) => {
                helper.add_plugin_dirs(plugin_dirs)?;
                started.insert(helper)
            }
            Err(_) => return Ok(()),
        },
    };
    let mut asked: Vec<String> = named.iter().map(|(_, module)| module.clone()).collect();
    asked.sort();
    asked.dedup();
    let answers = helper.resolve(&asked)?;
    for (task, module) in named {
        if let Some(answer) = answers.get(module) {
            check_resolved(task, module, answer)?;
        }
    }
    Ok(())
}

/// What the controller's ansible-core made of a collection's module a task names, refused
/// before the first connection unless it is a module the union can hold.
///
/// Volant never installs a collection. A collection's action plugin is not refused: it runs in the
/// Python helper (see `python::types::note_action_plugins`). A missing collection is named, with the command that
/// installs it; a module missing from a collection that is installed is the reference's typo
/// sentence alone.
pub(crate) fn check_resolved(
    task: &str,
    module: &str,
    answer: &crate::python::Resolved,
) -> anyhow::Result<()> {
    let Some(why) = refusal_of(module, answer) else {
        return Ok(());
    };
    let unresolved = |collection, said| Unresolved {
        task: task.to_string(),
        module: module.to_string(),
        collection,
        said,
        origin: None,
    };
    // `collections_on_ansible_version_mismatch=error` ends the run with exit 1.
    if mismatched(answer).is_some() {
        let unresolved = unresolved(None, Some(why.clone()));
        return Err(Refusal::unresolved(1, why, unresolved));
    }
    let message = format!("task '{task}': {why}");
    match answer {
        crate::python::Resolved::Missing { collection } => Err(Refusal::unresolved(
            CODE,
            message,
            unresolved(collection.clone(), None),
        )),
        _ => Err(Refusal::at(CODE, message)),
    }
}

/// A module no collection on the controller holds, as ansible-core 2.19.12 prints it: a warning
/// naming the import that failed, then an error block with the task's place.
#[derive(Debug, Clone)]
pub struct Unresolved {
    task: String,
    module: String,
    collection: Option<String>,
    /// The sentence said of a module that is there and kept from running, in place of the one
    /// for a name nothing holds.
    said: Option<String>,
    origin: Option<crate::playbook::Origin>,
}

impl Unresolved {
    /// Whether this is `module`, a name that points at no collection.
    pub fn is_plain(&self, module: &str) -> bool {
        self.module == module && self.collection.is_none() && self.said.is_none()
    }

    /// The warning, when the name points at a collection, and the error block. The install hint
    /// goes last, on its own line, so the first line stays the reference's.
    pub fn report(&self) -> (Option<String>, String) {
        if let Some(said) = &self.said {
            let place = self.origin.as_ref().map(crate::render::source_context);
            let error = place.map_or_else(|| said.clone(), |p| format!("{said}\n{p}\n"));
            return (None, error);
        }
        let warning = match &self.collection {
            Some(collection) => Some(load_warning(&self.module, collection)),
            // `ns.name` is not a collection reference, which the reference says before it fails.
            None if self.module.matches('.').count() == 1 => Some(format!(
                "Error loading plugin '{0}': {0} is not a valid collection reference",
                self.module
            )),
            None => None,
        };
        let mut error = unresolved_tail(&self.module);
        if let Some(origin) = &self.origin {
            error.push('\n');
            error.push_str(&crate::render::source_context(origin));
            // The reference ends the excerpt with a blank line.
            if self.collection.is_none() {
                error.push('\n');
            }
        }
        if let Some(collection) = &self.collection {
            error = format!(
                "{error}\nThe collection '{collection}' is not installed on the controller: install it with volant runtime install --collections {collection}"
            );
        }
        (warning, error)
    }
}

/// Puts the place of the task an [`Unresolved`] refusal names into it, from the plays it was
/// found in; any other error comes back as it was.
pub(crate) fn locate_unresolved<'a>(
    err: anyhow::Error,
    plays: impl Iterator<Item = &'a crate::compile::Compiled>,
) -> anyhow::Error {
    let mut refusal = match err.downcast::<Refusal>() {
        Ok(refusal) => refusal,
        Err(err) => return err,
    };
    if let Some(u) = refusal.unresolved.as_mut().filter(|u| u.origin.is_none()) {
        u.origin = plays
            .flat_map(|play| set_aside(play).chain(resolvable(play.unselected.iter())))
            .find(|t| t.module == u.module && t.name == u.task)
            .and_then(|t| t.origin.clone());
    }
    anyhow::Error::new(refusal)
}

/// The reference's sentence for a module whose collection does not support its version, when
/// `collections_on_ansible_version_mismatch` is `error`.
fn mismatched(answer: &crate::python::Resolved) -> Option<&str> {
    match answer {
        crate::python::Resolved::Unusable { reason } => {
            reason.strip_prefix("AnsibleCollectionUnsupportedVersionError: ")
        }
        _ => None,
    }
}

/// Why a collection's module the controller resolved cannot run, as the refusal says it after
/// the task's name, or `None` for a module the union can hold. Kept in [`crate::python::Union`]
/// for the names a play does not name itself, so an include reaching one says the same.
pub(crate) fn refusal_of(module: &str, answer: &crate::python::Resolved) -> Option<String> {
    use crate::python::Resolved;
    if let Some(said) = mismatched(answer) {
        return Some(said.to_string());
    }
    match answer {
        // A collection's action plugin runs in the Python helper, as ansible-core's own.
        Resolved::Module { .. } | Resolved::ActionPlugin { .. } => None,
        Resolved::Unusable { reason } => Some(format!("module '{module}' cannot run: {reason}")),
        Resolved::Missing { collection: None } => Some(unresolved_tail(module)),
        Resolved::Missing {
            collection: Some(collection),
        } => Some(format!(
            "{} The collection '{collection}' is not installed on the controller: install it with volant runtime install --collections {collection}",
            unresolved_tail(module)
        )),
    }
}

/// A name no builtin has that a task gives, on a controller where no ansible-core could be asked
/// what it is: the reference's sentence, then why nothing could look.
pub(crate) fn unresolvable_here(task: &str, module: &str, why: &anyhow::Error) -> anyhow::Error {
    Refusal::at(
        CODE,
        format!(
            "{} Only the controller's ansible-core can resolve a module this engine does not ship, and {why:#}",
            unresolved(task, module)
        ),
    )
}

/// A module set aside for the controller, refused unless the union holds it. Run on the plays
/// before the first connection, and on what an include brings in. A word the loader kept in
/// `_raw_params` fails the task when it runs (`raw_params_refusal`).
///
/// The union was built before the first connection, from what the plays and their role files
/// name, and a set-aside module is in it only if the controller's ansible-core resolved it to a
/// module it could build, or an action plugin the helper runs. One that is not was missing, or sits
/// in a file nothing read before the run; the include fails for the host that reached it, before
/// any of the file's tasks run, like any other refusal of an included file.
pub(crate) fn check_built(
    expanded: &crate::compile::Compiled,
    union: Option<&crate::python::Union>,
) -> anyhow::Result<()> {
    for task in set_aside(expanded).filter(|task| action_plugins::kind(&task.module).is_none()) {
        let (name, module) = (&task.name, &task.module);
        if !union.is_some_and(|u| u.modules.contains_key(crate::python::payload_key(module))) {
            match crate::python::missing(module) {
                // Failed by the task when it runs (`argspec::refusal`).
                Some(_) if resolved_at_run(task) => continue,
                // Measured on ansible-core 2.19.12: an included file naming a module nothing
                // answers to ends the run at exit 4, at the include, as a playbook's is refused.
                Some(collection) => {
                    let (_, error) = Unresolved {
                        task: name.clone(),
                        module: module.clone(),
                        collection,
                        said: None,
                        origin: task.origin.clone(),
                    }
                    .report();
                    return Err(anyhow::Error::new(crate::playbook::TaskFileRefused(
                        error, true,
                    )));
                }
                None => {}
            }
            // What the controller made of a name it set aside, as the pre-flight says it for one
            // a play names.
            if let Some(why) = union.and_then(|u| u.refused.get(module)) {
                // A version mismatch is the reference's whole sentence.
                if why.starts_with("Collection ") {
                    return Err(anyhow::Error::new(Unsupported {
                        why: why.clone(),
                        origin: task.origin.clone(),
                    }));
                }
                bail!("task '{name}': {why}");
            }
            bail!(
                "task '{name}': module '{module}' was not resolved to a module before the run, so no payload holds it: its collection is not installed on the controller, no module path holds it, or it is named only in a file nothing read before the first connection"
            );
        }
    }
    Ok(())
}

/// A module of a collection whose `requires_ansible` excludes this release, named in an included
/// file under `collections_on_ansible_version_mismatch=error`. Measured on ansible-core 2.19.12,
/// the include fails with the sentence, which its error block chains to the module's place.
#[derive(Debug)]
pub(crate) struct Unsupported {
    pub why: String,
    pub origin: Option<crate::playbook::Origin>,
}

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

impl std::error::Error for Unsupported {}

/// Kept for the caller that runs it after resolution: `async` on an action plugin is no longer
/// refused before the run, since the reference fails it per host when the task runs.
pub(crate) fn check_collection_actions(_compiled: &crate::compile::Compiled) -> anyhow::Result<()> {
    Ok(())
}
