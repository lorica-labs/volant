// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::BTreeMap;

use anyhow::Context as _;

use crate::value::{Map, Value};
use volant_protocol::modules::short_name;

/// The helper itself, shipped in the binary and handed to the interpreter on its command line.
/// Nothing is written to disk for it, so no temporary file can be left behind by a run that
/// dies.
pub(crate) const HELPER: &str = include_str!("../python_helper.py");

/// The per-module facts a task needs alongside the shared blob, as the wrapper ansible-core
/// built for that module reports them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleFacts {
    /// `ansible.modules.ping`, the name the module is imported under.
    pub module_fqn: String,
    /// `legacy` on ansible-core 2.19.12; the serialisation profile the module was built for.
    pub profile: String,
    /// `rlimit_nofile` from the wrapper; 0 means leave the limit alone.
    pub rlimit_nofile: u64,
    /// The wrapper's `extensions`; empty on ansible-core 2.19.12.
    pub extensions: Map<String, Value>,
    /// Whether the file built is ansible-core's own module. Measured on ansible-core 2.19.12, a
    /// `library/stat.py` is built as `ansible.legacy.stat` and a collection's module under
    /// `ansible_collections.`, neither of which the agent's `ansible.modules.<name>` lookup
    /// matches; this is the second barrier, for whatever a wrapper names a module next. A helper
    /// that says nothing is read as `false`, which sends the payload.
    pub core: bool,
    /// The deprecations ansible-core raises as it finds and builds the module, a deprecated
    /// module's routing among them, which a run that finds the module in the cache prints.
    pub deprecations: Vec<String>,
    /// The same deprecations as a registered result holds them: ansible-core finds the module
    /// again for each task that runs it, and registers them in that task's result.
    pub registered: Vec<Value>,
}

/// The module's facts as the helper reports them.
pub(crate) fn module_facts(name: &str, value: &Value) -> anyhow::Result<ModuleFacts> {
    let field = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
            .with_context(|| format!("the python helper reported no {key} for '{name}'"))
    };
    Ok(ModuleFacts {
        module_fqn: field("module_fqn")?,
        profile: field("profile")?,
        rlimit_nofile: value
            .get("rlimit_nofile")
            .and_then(Value::as_u64)
            .with_context(|| format!("the python helper reported no rlimit_nofile for '{name}'"))?,
        extensions: value
            .get("extensions")
            .and_then(Value::as_object)
            .cloned()
            .with_context(|| format!("the python helper reported no extensions for '{name}'"))?,
        core: value.get("core").and_then(Value::as_bool).unwrap_or(false),
        deprecations: value
            .get("deprecations")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        registered: value
            .get("registered")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
    })
}

/// The deprecations each module of the run's union registers, by its payload key.
static REGISTERED: std::sync::Mutex<BTreeMap<String, Vec<Value>>> =
    std::sync::Mutex::new(BTreeMap::new());

/// Keeps the deprecations the modules of `union` register, for [`add_registered`].
pub(crate) fn note_registered(union: &Union) {
    // The helper that built them printed them, after the line that says how to silence
    // deprecations, which the run says once.
    if union
        .modules
        .values()
        .any(|facts| !facts.deprecations.is_empty())
    {
        crate::playbook::note_header_said();
    }
    let mut kept = REGISTERED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for (name, facts) in &union.modules {
        if !facts.registered.is_empty() {
            kept.insert(name.clone(), facts.registered.clone());
        }
    }
}

/// `result` with the deprecations finding `module` raised, which the run printed already.
pub(crate) fn add_registered(result: &mut crate::value::TaskResult, module: &str) {
    let kept = REGISTERED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(said) = kept.get(payload_key(module)) else {
        return;
    };
    let list = result
        .0
        .entry("deprecations".into())
        .or_insert_with(|| Value::Array(std::sync::Arc::default()));
    if let Value::Array(list) = list {
        std::sync::Arc::make_mut(list).splice(0..0, said.iter().cloned());
    }
}

/// Where `setup` gets its facts: `--facts`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum Facts {
    /// The native collector when the plays provably read only the keys it produces
    /// (`facts_read`), the Python module otherwise. Resolved to one of the two others before
    /// the union is armed; read as `Python` wherever it is not.
    #[default]
    Auto,
    Python,
    Native,
}

/// Which tasks of a run may be answered by an agent's native module instead of their payload.
///
/// The default is natives off: a union whose policy nobody set sends every task to Python, so a
/// lost assignment shows as no native ever answering rather than as natives answering a run
/// that switched them off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Natives {
    /// `[volant] native_modules`, or `VOLANT_NATIVE_MODULES`.
    pub enabled: bool,
    pub facts: Facts,
}

impl Natives {
    /// Whether a task whose module was built as `facts` has to run its payload whatever native
    /// the agent has enabled.
    ///
    /// `setup` is recognised by the name it was built under, which is the name the agent looks a
    /// native up by: a collection's module redirected to `ansible.builtin.setup` is ansible-core's
    /// `setup` whatever the task called it.
    pub fn force_python(self, facts: &ModuleFacts) -> bool {
        if !self.enabled || !facts.core {
            return true;
        }
        facts.module_fqn == "ansible.modules.setup" && self.facts != Facts::Native
    }
}

/// One union zip and the facts of every module merged into it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Union {
    /// Lowercase hex blake3 of the **decoded** zip, which is what names the blob on the wire
    /// and on the host. The agent hashes the bytes it decoded and refuses a blob whose name
    /// they do not match, so hashing anything else here - the base64 text is the easy mistake,
    /// being the same length of hex - leaves the two sides unable to agree on what a blob is
    /// called, and every run re-uploads a payload the host already holds.
    pub hash: String,
    /// The zip, base64 exactly as ansible-core produced its parts: the wrapper carries
    /// `zip_data` already encoded, so re-encoding raw bytes for the frame would decode and
    /// encode the same 631 KB for nothing.
    pub zip_b64: String,
    /// Keyed by [`payload_key`]: `ping` and `ansible.legacy.ping` are one entry, and
    /// `ansible.posix.sysctl` is its own, whatever else in the run is called `sysctl`.
    pub modules: BTreeMap<String, ModuleFacts>,
    /// A collection's module a role file named and the controller's ansible-core did not resolve
    /// to a module it can build, with the refusal the pre-flight gives a play naming it
    /// (`preflight::refusal_of`): kept out of the union, and said by the include that
    /// reaches it. A union may hold only these, with no zip and no module: nothing is sent then,
    /// since no task has a payload.
    pub refused: BTreeMap<String, String>,
    /// What the run's configuration lets a native module answer for, read into every payload.
    pub natives: Natives,
}

impl Union {
    /// This union under the run's native policy: `[volant] native_modules` or
    /// `VOLANT_NATIVE_MODULES`, and where `setup` gets its facts.
    pub(crate) fn armed(self, enabled: bool, facts: Facts) -> Union {
        Union {
            natives: Natives { enabled, facts },
            ..self
        }
    }

    /// Whether an agent that answers for `natives` is likely to need a Python server: some module
    /// of the run has no native of its own there. A union that names none is taken to need one.
    pub fn needs_server(&self, natives: &[String]) -> bool {
        let native = |facts: &ModuleFacts| {
            // In the union of every `copy` and `template` for their diff, which few runs ask.
            facts.module_fqn == "ansible.modules.slurp"
                || !self.natives.force_python(facts)
                    && facts
                        .module_fqn
                        .strip_prefix("ansible.modules.")
                        .is_some_and(|name| natives.iter().any(|native| native == name))
        };
        self.modules.is_empty() || !self.modules.values().all(native)
    }

    /// The collection name `module` resolves to, when the run built it from a collection: a
    /// `runtime.yml` redirect leads from the name a task wrote to this one.
    pub fn resolved_fqcn(&self, module: &str) -> Option<String> {
        let imported = &self.modules.get(payload_key(module))?.module_fqn;
        let (collection, name) = imported
            .strip_prefix("ansible_collections.")?
            .split_once(".plugins.modules.")?;
        Some(format!("{collection}.{name}"))
    }

    /// The module's half of the payload a task naming `module` runs with, when the run built one.
    pub fn payload(&self, module: &str) -> Option<ModulePayload> {
        let facts = self.modules.get(payload_key(module))?;
        Some(ModulePayload {
            blob: self.hash.clone(),
            facts: facts.clone(),
            force_python: self.natives.force_python(facts),
        })
    }
}

/// The key a module's facts are filed under in [`Union::modules`], and looked up by.
///
/// A builtin written bare or as `ansible.legacy.` keeps its short name, so those two spellings of
/// `ping` are one entry: both search a playbook's or a role's `library/` first. `ansible.builtin.`
/// is kept whole, because ansible-core looks that name up among its own modules alone
/// (`_find_fq_plugin`): measured on 2.19.12 with a `library/ping.py`, `ping` and
/// `ansible.legacy.ping` run it and `ansible.builtin.ping` runs ansible-core's. Every other name
/// is kept whole too: two collections may each ship a `sysctl`, and a collection may ship a module
/// named like a builtin, so a key shortened to the last segment would hand a task the module of
/// whichever of them was built last.
pub fn payload_key(module: &str) -> &str {
    if volant_protocol::modules::is_builtin(module) && !module.starts_with("ansible.builtin.") {
        short_name(module)
    } else {
        module
    }
}

/// Whether only the controller's ansible-core can say what this name is: a collection's module,
/// or a name no builtin has (`my_module`, `ansible.legacy.my_module`), which a `library/` beside
/// the playbook, in a role, or on the configured path may hold. An `ansible.builtin.` name that is
/// no builtin is one too: ansible-core's `ansible_builtin_runtime.yml` may route it to a
/// collection (`ansible.builtin.formerly_core_ping`), or retire it with its own message.
pub fn is_resolved_name(module: &str) -> bool {
    !module.is_empty()
        // A name written as a template is known only once the task renders it for its host.
        && !crate::template::Templar::is_template(module)
        && !crate::playbook::names_no_action(module)
        && !volant_protocol::modules::is_builtin(module)
}

/// The names nothing on the controller answers to, with the collection that would have to be
/// installed: kept for a task that names one only when it runs ([`missing`]).
static MISSING: std::sync::Mutex<BTreeMap<String, Option<String>>> =
    std::sync::Mutex::new(BTreeMap::new());

/// What [`note_action_plugins`] learned of `module` when nothing answers to it: `Some` with the
/// collection to install, if one would.
pub(crate) fn missing(module: &str) -> Option<Option<String>> {
    MISSING.lock().expect("missing lock").get(module).cloned()
}

/// The modules ansible-core could not build for this run, by [`payload_key`], with its sentence:
/// the task that runs one fails with it ([`unbuilt`]).
static UNBUILT: std::sync::Mutex<BTreeMap<String, String>> = std::sync::Mutex::new(BTreeMap::new());

pub(crate) fn note_unbuilt(module: &str, why: &str) {
    UNBUILT
        .lock()
        .expect("unbuilt lock")
        .insert(payload_key(module).to_string(), why.to_string());
}

/// Why `module` has no payload, when ansible-core could not build it.
pub(crate) fn unbuilt(module: &str) -> Option<String> {
    UNBUILT
        .lock()
        .expect("unbuilt lock")
        .get(payload_key(module))
        .cloned()
}

/// Tells the action plugin dispatch which of the names ansible-core resolved are collection
/// action plugins, which run in the helper rather than as a module, and [`missing`] which
/// resolved to nothing.
pub(crate) fn note_action_plugins(resolved: &BTreeMap<String, Resolved>) {
    for (name, answer) in resolved {
        if let Resolved::Missing { collection } = answer {
            MISSING
                .lock()
                .expect("missing lock")
                .insert(name.clone(), collection.clone());
        }
        if let Resolved::ActionPlugin {
            fqcn,
            with_module,
            raw_params,
        } = answer
        {
            crate::action_plugins::note_collection_action(name, fqcn, *with_module);
            if *raw_params {
                crate::action_plugins::note_raw_params(name);
            }
        }
    }
}

/// What the controller's ansible-core makes of one module name it was asked about.
///
/// Only the helper can answer: the collections are the controller's, installed where its
/// ansible-core looks for them, and nothing is fetched to find out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// A module it can build; `collection` is `None` for a builtin, else `(name, version)`, the
    /// version being `*` for a collection that carries no `MANIFEST.json`, as ansible-galaxy
    /// lists it.
    Module {
        fqcn: String,
        collection: Option<(String, String)>,
    },
    /// A name a collection serves through an action plugin, its own or one its `runtime.yml`
    /// routes it to: run in the helper as ansible-core's action plugin. `fqcn` is the plugin
    /// that runs (`runtime.yml`'s `action_plugin`, else the one of the module's name), and
    /// `with_module` says the module of the asked name builds, for a plugin that runs it.
    /// `raw_params` is the plugin's `supports_raw_params`: a string argument that is not
    /// `key=value` stays its `_raw_params`.
    ActionPlugin {
        fqcn: String,
        with_module: bool,
        raw_params: bool,
    },
    /// A name ansible-core knows and this release cannot run: a module its collection removed
    /// (a `runtime.yml` tombstone), one with no Python source (a `.ps1` module whose `.py` holds
    /// only its documentation), or one the helper failed to build. `reason` is ansible-core's
    /// own sentence.
    Unusable { reason: String },
    /// Nothing answers to it; `collection` names what would have to be installed, and is `None`
    /// when that collection is installed and has no such module, or the name names no
    /// collection at all.
    Missing { collection: Option<String> },
}

/// What a task needs of a payload before it knows which host it is going to.
///
/// A payload has two halves with two different lifetimes. This is the module's: the blob that
/// carries it and the facts ansible-core reported building it, all of them identical on every
/// host. The other half is the interpreter, which is the host's own and is not known until its
/// agent has said what it has.
///
/// They are kept apart rather than kept together and filled in later, so that a payload with no
/// interpreter in it cannot exist: the wire `PythonPayload` is only ever built where the chosen
/// interpreter is in hand, and a module run under an interpreter nobody chose is the failure
/// this whole path is built to avoid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModulePayload {
    /// The union blob that holds this module, by its hash.
    pub blob: String,
    pub facts: ModuleFacts,
    /// Sent as [`volant_protocol::Task::force_python`].
    pub force_python: bool,
}

impl ModulePayload {
    /// The payload as the agent receives it, under the interpreter chosen for its host.
    pub fn under(&self, interpreter: &str) -> volant_protocol::PythonPayload {
        volant_protocol::PythonPayload {
            blob: self.blob.clone(),
            module_fqn: self.facts.module_fqn.clone(),
            profile: self.facts.profile.clone(),
            rlimit_nofile: self.facts.rlimit_nofile,
            extensions: crate::value::to_wire(&self.facts.extensions.clone()),
            secrets: Vec::new(),
            interpreter: interpreter.to_string(),
        }
    }
}
