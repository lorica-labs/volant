// SPDX-License-Identifier: GPL-3.0-or-later
//! The tree walk that lays a play out as steps.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::value::{Map, Value};
use anyhow::bail;
use volant_protocol::modules::short_name;

use crate::playbook::{Block, PlayTask, TaskOrBlock};
use crate::roles::{RoleEntry, RoleKind, RoleSearch, RoleVars};
use crate::stats::Refusal;

use super::compiled::{FLUSH_HANDLERS, beside_or_in_role, meta_action};
use super::flatten::{import_options, import_role_entry};
use super::include::{include_options, include_role_options};
use super::inherit::merge;
use super::model::{
    BlockSpan, Handler, IncludeKind, IncludeParams, Origin, Section, Step, StepKind,
};
use super::role_entry::{ChainLink, Lent};
use super::tags::TagSelection;
/// How deep roles and imported files may nest before the run is refused: the same ceiling a
/// cycle through an inventory's `:children` is given, for the same reason - a cycle here reads
/// files and recurses on what it finds until the stack is gone.
///
/// One counter for all three recursions - a `meta/main.yml` dependency, an `import_role` inside
/// a role's tasks, an `import_tasks` inside an imported file - because a cycle can run through
/// any mixture of them, and a counter that only one of them increments bounds nothing.
pub(crate) const DEPTH: usize = 32;

/// What the reference says when two roles import each other, measured on ansible-core 2.19.12,
/// exit 1.
///
/// A file importing itself with `import_tasks` is not caught there at all: the interpreter runs
/// out of stack and `ansible-playbook` exits **250** printing a Python traceback under
/// `Unexpected Exception, this is probably a bug`. This engine refuses that shape too, at exit 1
/// and in its own words - the divergence is deliberate, since 250 is the reference reporting its
/// own crash and there is no traceback here to go with it.
pub(super) const RECURSION: &str = "A recursion loop was detected with the roles specified. Make sure child roles do not have dependencies on parent roles: maximum recursion depth exceeded";

/// The role instances a play has already run.
///
/// The identity of a role instance is **not** its name: measured on ansible-core 2.19.12,
/// `- base` written twice runs once, while `- base` and `- { role: base, p: v }` run twice, and
/// so do `- base` and `- { role: base, vars: { p: v } }`. So everything the entry says about what
/// the role will do goes into the identity - its parameters, its `vars:`, its `when:` and which
/// files of the role it asked for. Comparing names alone drops the second entry, and a run that
/// skipped a role the playbook asked for reports success having done less than it says.
pub(super) type Seen = Vec<(String, Value)>;

pub(super) fn identity(entry: &RoleEntry) -> (String, Value) {
    identity_with(entry, &entry.keywords.vars)
}

/// The identity of a role instance whose `vars:` are not on the entry: an `import_role` hands
/// them down in the keywords of the statement.
pub(super) fn identity_with(entry: &RoleEntry, vars: &Map<String, Value>) -> (String, Value) {
    (
        entry.name.clone(),
        crate::value::json!({
            "params": sorted(&entry.params),
            "vars": sorted(vars),
            "when": entry.keywords.when,
            "from": [
                &entry.from.tasks,
                &entry.from.vars,
                &entry.from.defaults,
                &entry.from.handlers,
            ],
        }),
    )
}

/// What a static import says from `-vv` up, for a task list and a handlers list alike.
pub(crate) fn statically_imported(path: &str) -> String {
    format!("statically imported: {path}")
}

/// The path a static import is named by: absolute, as the reference names it.
pub(super) fn announced(path: &Path) -> String {
    let absolute = std::path::absolute(path);
    absolute.as_deref().unwrap_or(path).display().to_string()
}

/// A mapping as a value that compares by content rather than by the order the YAML happened to
/// list the keys in: two entries writing the same parameters in a different order are the same
/// entry.
pub(super) fn sorted(map: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut pairs: Vec<(&String, &Value)> = map.iter().collect();
    pairs.sort_by(|a, b| a.0.cmp(b.0));
    pairs
}

pub(super) struct Builder<'a> {
    pub(super) steps: Vec<Step>,
    /// The steps `--tags` and `--skip-tags` dropped, whose modules are still resolved.
    pub(super) unselected: Vec<Step>,
    pub(super) blocks: Vec<BlockSpan>,
    pub(super) roles: Vec<RoleVars>,
    /// The handlers of the roles the `import_role` statements read so far brought in, one written
    /// in an imported role in front of that role's.
    pub(super) handlers: Vec<Handler>,
    /// The handlers of the statement or list being read: the `roles:` list and then the play's
    /// own, or the role of an `import_role` behind its dependencies.
    pub(super) own_handlers: Vec<Handler>,
    pub(super) search: &'a RoleSearch,
    /// The directory relative paths are read against: the playbook's, then a role's `tasks/`
    /// while its tasks are being compiled, then the directory of an imported file while its own
    /// imports are being read. Measured: `import_tasks: sub/extra.yml` inside a role's
    /// `tasks/main.yml` reads `<role>/tasks/sub/extra.yml`, and an `import_tasks` inside **that**
    /// file reads it beside itself.
    pub(super) file_dir: PathBuf,
    /// The root of the role being compiled, if any. Its `tasks/` is the first place an
    /// `import_tasks` written inside a role looks, and its `vars/` the first place an
    /// `include_vars` does.
    pub(super) role_dir: Option<PathBuf>,
    /// The roles whose `meta/main.yml` pulled in the role being compiled, nearest first.
    pub(super) parent_roles: Vec<PathBuf>,
    /// The same roles' own values, outermost first, for what a dependency inherits: see
    /// [`RoleVars::inherited_vars`].
    pub(super) role_chain: Vec<ChainLink>,
    /// What each role read so far lends the roles that depend on it, by identity: its
    /// dependencies' `defaults` and `vars` under its own. Kept for a dependency the dedup skips,
    /// which still lends them, as `Role.get_all_dependencies` lists it.
    pub(super) exports: Vec<((String, Value), Lent)>,
    /// How many roles and imported files are open above whatever is being compiled now.
    pub(super) depth: usize,
    /// How many includes deep the statement that started this compilation was. Zero for a play;
    /// one more than its parent for everything an include splices in.
    pub(super) include_depth: u32,
    /// Which tasks `--tags` and `--skip-tags` leave in. A task the selection drops is never
    /// pushed, rather than pushed and filtered out afterwards: a `retain` over the finished
    /// list would leave every `BlockSpan` pointing at the indices the list used to have, and a
    /// span one step wide of the wrong step is how a host walks into a section it never entered.
    pub(super) selection: &'a TagSelection,
    /// Whether the roles pushed now lend their variables to the play: false while the role of a
    /// `public: false` statement and its dependencies are being read.
    pub(super) exporting: bool,
    /// The `import_role` statements already read, which an `import_role` that says
    /// `allow_duplicates: false` is compared with. Measured on ansible-core 2.19.12: an import
    /// is skipped for a host when an identical one ran before, whether that one allowed
    /// duplicates or not, and the `roles:` list is not in the comparison.
    pub(super) imported: Seen,
    /// What an import's path renders against while the play compiles, before any host: the
    /// play's `vars:`, the extra variables and `playbook_dir`. The roles' `defaults` and `vars`
    /// and `role_path` are added when a path is rendered.
    pub(super) static_vars: crate::tags::Tagged,
    /// Every role instance read so far in the play, whatever brought it in. The dependencies of an
    /// `import_role` are compared with it: measured on ansible-core 2.19.12, a role the play's
    /// `roles:` ran is not run again as a dependency of a role imported in `tasks:`.
    pub(super) played: Seen,
    /// The files static imports read, in the order they were compiled, for `-vv` to name.
    pub(super) announced: Vec<String>,
    /// The role a file an include brought in was written in, which an `import_role` in it names
    /// as its parent: the steps of that file carry no role of this compilation's own.
    pub(super) outer_role: Option<String>,
}

impl Builder<'_> {
    /// The one place a step is added, so the tag selection cannot be honoured on one path and
    /// forgotten on another.
    pub(super) fn push(&mut self, mut step: Step) {
        step.task.tags = self.rendered_tags(&step.task.tags);
        if self.selection.selects(&step.task.tags) {
            self.steps.push(step);
        } else {
            self.unselected.push(step);
        }
    }

    /// Where the steps being laid out now were written, shared by all of them.
    pub(super) fn origin(&self) -> Arc<Origin> {
        Arc::new(Origin {
            file_dir: self.file_dir.clone(),
            role_dir: self.role_dir.clone(),
            parent_roles: self.parent_roles.clone(),
            depth: self.include_depth,
            inherited: None,
        })
    }

    /// One of the three flush points the compiler puts in itself, at the end of a section that
    /// has something in it: `mark` is where the section started, so a section that laid out no
    /// step gets no flush point. Nothing there could have notified anything, and a step every
    /// host has to report through is a barrier.
    ///
    /// Pushed past [`Builder::push`] on purpose: it is the engine's own structure and not
    /// something the playbook wrote, so no `--tags` may drop it. A flush point the selection
    /// removed would leave the handlers a selected task notified with nowhere to run.
    pub(super) fn flush_point(&mut self, mark: usize) {
        if self.steps.len() == mark {
            // What the handlers of the flush point before this one leave still has to run here.
            if let Some(StepKind::Flush { then, .. }) = self.steps.last_mut().map(|s| &mut s.kind) {
                *then += 1;
            }
            return;
        }
        self.steps.push(Step {
            kind: StepKind::Flush {
                explicit: false,
                then: 0,
            },
            task: PlayTask::empty(),
            block: None,
            section: Section::Body,
            role: None,
            origin: self.origin(),
            include_params: None,
            hosts: None,
        });
    }

    pub(super) fn items(
        &mut self,
        items: &[TaskOrBlock],
        inherited: &PlayTask,
        block: Option<usize>,
        section: Section,
        role: Option<usize>,
    ) -> anyhow::Result<()> {
        for item in items {
            match item {
                TaskOrBlock::Task(task) => self.task(task, inherited, block, section, role)?,
                TaskOrBlock::Block(inner) => {
                    self.block(inner, inherited, block, section, role)?;
                }
            }
        }
        Ok(())
    }

    /// One task, unless it is one of the three import statements - those name work rather than
    /// being it, and what they name is spliced here, where the task would have gone.
    fn task(
        &mut self,
        task: &PlayTask,
        inherited: &PlayTask,
        block: Option<usize>,
        section: Section,
        role: Option<usize>,
    ) -> anyhow::Result<()> {
        match short_name(&task.module) {
            "import_tasks" => return self.import_tasks(task, inherited, block, section, role),
            "import_role" => {
                let mut entry = import_role_entry(&self.rendered_flags(task))?;
                // A role nobody has is refused at its `name`, as a `roles:` entry is at its own.
                entry.keywords.origin = task.value_origins.get("args.name").cloned();
                // A templated name renders while the play compiles, as an import's path does:
                // measured, `import_playbook`'s `vars:` name the role a play of it imports.
                entry.name = self.import_path(&entry.name, &task.vars)?;
                let from = &mut entry.from;
                for file in [
                    &mut from.tasks,
                    &mut from.vars,
                    &mut from.defaults,
                    &mut from.handlers,
                ] {
                    *file = self.import_path(file, &task.vars)?;
                }
                let key = identity_with(&entry, &task.vars);
                if entry.unique && self.imported.contains(&key) {
                    return Ok(());
                }
                self.imported.push(key);
                let parent = role
                    .and_then(|r| self.roles.get(r))
                    .map(RoleVars::full_name)
                    .or_else(|| self.outer_role.clone())
                    .zip(self.role_dir.clone())
                    .map(|(name, dir)| IncludeParams::parent_role(&name, &dir));
                let (start, brought) = (self.steps.len(), self.handlers.len());
                let outer_handlers = std::mem::take(&mut self.own_handlers);
                // A fresh `seen` list: measured, `import_role` runs its role even when the
                // play's `roles:` list has already run it with the same parameters. Its
                // dependencies still deduplicate against each other.
                self.role(
                    &entry,
                    &self.merged(inherited, task),
                    &mut self.played.clone(),
                    block,
                    section,
                    RoleKind::Import,
                )?;
                let own = std::mem::replace(&mut self.own_handlers, outer_handlers);
                let nested = role.is_some();
                self.handlers
                    .extend(own.into_iter().map(|h| Handler { nested, ..h }));
                if let Some(parent) = parent {
                    let steps = self.steps[start..].iter_mut();
                    let handlers = self.handlers[brought..].iter_mut();
                    for params in steps
                        .map(|step| &mut step.include_params)
                        .chain(handlers.map(|handler| &mut handler.include_params))
                    {
                        *params = Some(Arc::new(match &params {
                            Some(own) => own.under(&parent),
                            None => parent.clone(),
                        }));
                    }
                }
                return Ok(());
            }
            // Measured: written as a task rather than in the list of plays, the reference fails
            // the task with `Action 'ansible.builtin.import_playbook' does not support raw
            // params.`, exit 2. This refuses before the play instead of during it, so nothing
            // has run when the operator reads it, but the code is the one their scripts read.
            "import_playbook" => {
                return Err(Refusal::at(
                    2,
                    "Task failed: Action 'ansible.builtin.import_playbook' does not support raw params.",
                ));
            }
            _ => {}
        }
        let task = self.merged(inherited, task);
        let kind = match crate::playbook::is_meta(&task) {
            true if meta_action(&task) == FLUSH_HANDLERS => StepKind::Flush {
                explicit: true,
                then: 0,
            },
            true => StepKind::Meta,
            // The two dynamic statements become a step of their own rather than a task: nothing
            // runs them on a host, and the arguments they carry are refused here, before the
            // first connection, so an option this release cannot honour cannot be read and
            // dropped while the play is already half applied.
            false => match short_name(&task.module) {
                "include_tasks" => {
                    include_options("include_tasks", &task.args)?;
                    no_file_named(&task)?;
                    StepKind::Include(IncludeKind::Tasks)
                }
                "include_role" => {
                    include_role_options(&task.args)?;
                    StepKind::Include(IncludeKind::Role)
                }
                _ => StepKind::Task,
            },
        };
        let mut origin = self.origin();
        if matches!(kind, StepKind::Include(_)) {
            Arc::make_mut(&mut origin).inherited = Some(Arc::new(inherited.clone()));
        }
        self.push(Step {
            kind,
            task,
            block,
            section,
            role,
            origin,
            include_params: None,
            hosts: None,
        });
        Ok(())
    }

    /// `import_tasks`: the file's own task list, compiled where the statement stands, with the
    /// statement's keywords folded into every task of it.
    fn import_tasks(
        &mut self,
        task: &PlayTask,
        inherited: &PlayTask,
        block: Option<usize>,
        section: Section,
        role: Option<usize>,
    ) -> anyhow::Result<()> {
        // Measured, exit 4: the reference refuses this before anything runs rather than looping
        // over a statement that was resolved once at compile time.
        if task.loop_items.is_some() {
            bail!(
                "You cannot use loops on 'import_tasks' statements. You should use 'include_tasks' instead."
            );
        }
        import_options(task, "import_tasks", &task.args, &["file", "_raw_params"])?;
        let name = task
            .args
            .get("file")
            .or_else(|| task.args.get("_raw_params"))
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("'import_tasks' takes a file name"))?;
        let name = &self.import_path(name, &task.vars)?;
        // Inside a role a bare name has two homes and the reference takes the first that exists:
        // the directory of the file that wrote the statement, then the role's own `tasks/`.
        // Measured on ansible-core 2.19.12 with a role whose `tasks/sub/deep.yml` imports
        // `shared.yml`, in all three states - only `tasks/shared.yml`, only `tasks/sub/
        // shared.yml`, both - and the one beside the importer wins whenever it is there. The
        // fallback is what a role like UBUNTU22-CIS needs: `tasks/section_1/cis_1.1.1.x.yml`
        // writes `import_tasks: file: warning_facts.yml` and means `tasks/warning_facts.yml`,
        // so trying the importer's directory alone refuses a role the reference compiles.
        let path = beside_or_in_role(&self.file_dir, self.role_dir.as_deref(), name);
        self.announced.push(announced(&path));
        if !path.is_file() {
            // Exit 1, measured, with the reference's one line.
            return Err(Refusal::plain(1, crate::playbook::unreadable_line(&path)));
        }
        // A file that imports itself, directly or around a ring of files, otherwise reads and
        // recurses until the stack is gone: no recap, no exit code, nothing to read. Refused
        // here instead, at the depth every other recursion in this compilation shares.
        self.depth += 1;
        if self.depth > DEPTH {
            return Err(Refusal::at(
                1,
                format!(
                    "imports nest deeper than {DEPTH} levels at '{}': a file that imports itself",
                    path.display()
                ),
            ));
        }
        let imported =
            crate::playbook::parse_tasks_file(&path).map_err(crate::playbook::imported_refusal)?;
        let merged = self.merged(inherited, task);
        // The imported file's own directory, for the imports it carries itself, put back
        // afterwards so the rest of the importing file still reads against its own.
        let previous = std::mem::replace(
            &mut self.file_dir,
            path.parent().unwrap_or(Path::new(".")).to_path_buf(),
        );
        let result = self.items(&imported, &merged, block, section, role);
        self.file_dir = previous;
        self.depth -= 1;
        result
    }

    /// [`merge`], with the playbook's collection in front of a list `inner` writes.
    pub(super) fn merged(&self, outer: &PlayTask, inner: &PlayTask) -> PlayTask {
        let mut task = merge(outer, inner);
        if inner.collections.is_some() {
            self.search
                .prefer_default(task.collections.get_or_insert_default());
        }
        task
    }

    fn block(
        &mut self,
        b: &Block,
        inherited: &PlayTask,
        parent: Option<usize>,
        section: Section,
        role: Option<usize>,
    ) -> anyhow::Result<()> {
        let merged = self.merged(inherited, &b.keywords);
        // Reserved before the sections are walked, so a block nested inside this one gets an
        // identifier of its own and can name this one as its parent.
        let id = self.blocks.len();
        self.blocks.push(BlockSpan {
            body: 0..0,
            rescue: 0..0,
            always: 0..0,
            parent,
            section,
            file: b.origin.as_ref().map(|origin| Arc::clone(&origin.path)),
        });
        let start = self.steps.len();
        self.items(&b.body, &merged, Some(id), Section::Body, role)?;
        let rescue = self.steps.len();
        self.items(&b.rescue, &merged, Some(id), Section::Rescue, role)?;
        let always = self.steps.len();
        self.items(&b.always, &merged, Some(id), Section::Always, role)?;
        let end = self.steps.len();
        self.blocks[id].body = start..rescue;
        self.blocks[id].rescue = rescue..always;
        self.blocks[id].always = always..end;
        Ok(())
    }
}

/// Refuses an `include_tasks` that names no file, as the reference's loader does: measured on
/// ansible-core 2.19.12, `No file specified for ansible.builtin.include_tasks` at the task, and
/// in a file a dynamic include brings in, the run ends at exit 4.
fn no_file_named(task: &PlayTask) -> anyhow::Result<()> {
    let named = ["file", "_raw_params"]
        .iter()
        .any(|key| task.args.get(*key).is_some_and(Value::is_string));
    match (&task.origin, named) {
        (_, true) => Ok(()),
        (Some(origin), false) => {
            let located = crate::playbook::Located {
                help: None,
                message: format!("No file specified for {}", task.module),
                origin: origin.clone(),
            };
            Err(anyhow::Error::new(crate::playbook::TaskFileRefused(
                located.text(),
                true,
            )))
        }
        (None, false) => bail!("No file specified for {}", task.module),
    }
}
