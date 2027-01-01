// SPDX-License-Identifier: GPL-3.0-or-later
//! Shapes more than one module's tests build.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::value::{Map, Value};

use crate::action_plugins::{Context, LinkFacts};
use crate::compile::{Compiled, Origin, TagSelection, compile};
use crate::config::HostNamedPaths;
use crate::playbook::{PlayTask, Playbook, parse};
use crate::roles::RoleSearch;
use crate::template::Templar;
use crate::transport::ConnectionDefaults;
use crate::vars::HostVars;

/// The entries of a JSON object as a playbook writes them: every string is trusted as a template.
pub(crate) fn written(value: &Value) -> crate::tags::Tagged {
    let origin = crate::tags::origin_described("test");
    let mut out = crate::tags::Tagged::default();
    for (name, value) in value.as_object().expect("an object") {
        let tree = crate::tags::uniform(value, origin, true);
        out.insert(name.clone(), value.clone(), tree);
    }
    out
}

/// A `hostvars` map whose hosts' variables are as a playbook writes them.
pub(crate) fn written_hostvars(hosts: crate::tags::Tagged) -> crate::vars::HostvarsMap {
    hosts
        .iter()
        .map(|(host, view)| {
            let entry = crate::vars::HostEntry::from(written(view));
            (host.clone(), Arc::new(entry))
        })
        .collect()
}

/// The tags of `value` as a playbook writes it.
pub(crate) fn written_tree(value: &Value) -> Option<crate::tags::TagTree> {
    crate::tags::uniform(value, crate::tags::origin_described("test"), true)
}

/// Writes `value` under `name` as a playbook writes it.
pub(crate) fn put_written(map: &mut crate::tags::Tagged, name: &str, value: Value) {
    let tree = written_tree(&value);
    map.insert(name.to_string(), value, tree);
}

/// The names whose read by `host` finds what a managed host sent.
pub(crate) fn from_host_names(
    store: &mut crate::vars::VarStore,
    host: &str,
    scope: &crate::vars::Scope,
) -> BTreeSet<String> {
    let layers = store.layered_for_host(host, scope);
    let held = layers.map.iter().map(|(name, _)| name);
    let below = layers.below.keys().filter(|name| {
        !layers.map.contains_key(name.as_str())
            && layers
                .below
                .tree(name)
                .is_some_and(|tree| crate::tags::is_from_host(tree.own()))
    });
    let facts = layers
        .facts
        .iter()
        .filter(|(_, v)| **v != Value::from(Map::new()));
    held.filter(|name| layers.map.is_from_host(name))
        .chain(below)
        .chain(facts.map(|(name, _)| name))
        .chain(layers.data_lists.iter())
        .cloned()
        .collect()
}

/// The hosts `hostvars` holds a value of a managed host for, as `reader` sees them.
pub(crate) fn hosts_with_host_values(
    store: &mut crate::vars::VarStore,
    reader: &str,
) -> BTreeSet<String> {
    let holds = |entry: &crate::vars::HostEntry| {
        let mut trees = entry.tags().values();
        trees.any(|tree| crate::tags::is_from_host(tree.own()))
    };
    let view = store.hostvars_shared(reader);
    let held = view.iter().filter(|(_, entry)| holds(entry));
    held.map(|(host, _)| host.clone()).collect()
}

/// Whether the name of `host` came from a managed host.
pub(crate) fn host_name_is_data(store: &mut crate::vars::VarStore, host: &str) -> bool {
    let scope = crate::vars::Scope::default();
    from_host_names(store, host, &scope).contains("inventory_hostname")
}

/// `path`, an absolute Unix path a test writes, as the controller makes it absolute: the same
/// on Unix, on the current drive with `\` on Windows.
pub(crate) fn native(path: &str) -> PathBuf {
    std::path::absolute(path).expect("a path that can be made absolute")
}

/// `entries` joined the way a list of directories is written on this platform.
pub(crate) fn path_list(entries: &[&str]) -> String {
    entries.join(crate::dirs::LIST_SEPARATOR_TEXT)
}

/// [`native`] as text.
pub(crate) fn native_text(path: &str) -> String {
    native(path).display().to_string()
}

#[path = "../tests/common/linux.rs"]
mod linux;
pub(crate) use linux::needs_linux;

/// The interpreter a test runs the helper under, as a run picks one: `VOLANT_TEST_PYTHON`, else
/// `VOLANT_PYTHON`, else Volant's runtime when it is installed, else `python3` (on Windows, the
/// distribution's). `None`, said once on stderr, when none of them is the 3.11 or later the
/// helper's `-P` needs: Ubuntu 22.04's `python3` is 3.10.
pub(crate) fn python3() -> Option<String> {
    static FOUND: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    FOUND
        .get_or_init(|| {
            let explicit = ["VOLANT_TEST_PYTHON", "VOLANT_PYTHON"]
                .into_iter()
                .find_map(|name| std::env::var(name).ok());
            let candidates: Vec<String> = match explicit {
                Some(python) => vec![python],
                None => crate::runtime::resolve::managed()
                    .map(|runtime| runtime.python.display().to_string())
                    .into_iter()
                    .chain(["python3".to_string()])
                    .collect(),
            };
            let found = candidates.iter().find(|python| {
                let flags = [crate::runtime::resolve::NO_CWD_IMPORTS, "-c", ""];
                let probe = crate::python::crossing::command(python, &flags, &[]).output();
                probe.is_ok_and(|out| out.status.success())
            });
            if found.is_none() {
                eprintln!(
                    "skipped: these tests need Python 3.11 or later, and {candidates:?} is not"
                );
            }
            found.cloned()
        })
        .clone()
}

/// A directory removed when it goes out of scope, however the test ends. Only its owner may use
/// it, as `mkdtemp` makes it on Unix: on Windows it would otherwise take the access list of the
/// temporary directory, which on a drive other than the system's lets every account write.
pub(crate) fn scratch() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a scratch directory");
    #[cfg(windows)]
    crate::owner_only::restrict(dir.path()).expect("a private scratch directory");
    dir
}

/// `rel`, written with `/`, under `dir`, each part joined as the platform joins it.
pub(crate) fn rel(dir: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(dir.to_path_buf(), |path, part| path.join(part))
}

/// `text` written at `rel` under `dir`, parents created.
pub(crate) fn write(dir: &Path, rel: &str, text: &str) -> PathBuf {
    let path = self::rel(dir, rel);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("the parent directory");
    std::fs::write(&path, text).expect("the fixture file");
    path
}

/// The process environment, which every test of the crate shares: `cargo test` runs them as
/// threads of one process. A test that changes it holds this while it runs.
static ENVIRONMENT: std::sync::Mutex<()> = std::sync::Mutex::new(());

thread_local! {
    /// Whether this thread holds [`ENVIRONMENT`] already, for a helper that changes the
    /// environment inside a test that does too.
    static HOLDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Variables a test changes, each put back as it was when the guard goes, with the environment
/// held meanwhile so no other test sees them.
pub(crate) struct Env {
    saved: Vec<(String, Option<std::ffi::OsString>)>,
    held: Option<std::sync::MutexGuard<'static, ()>>,
}

impl Env {
    /// The environment, held until the guard goes.
    pub(crate) fn hold() -> Self {
        let held = (!HOLDING.get()).then(|| {
            let guard = ENVIRONMENT
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            HOLDING.set(true);
            guard
        });
        Self {
            saved: Vec::new(),
            held,
        }
    }

    /// Sets `name` to `value`.
    pub(crate) fn set(&mut self, name: &str, value: impl AsRef<std::ffi::OsStr>) {
        self.save(name);
        // SAFETY: every test that changes the environment holds `ENVIRONMENT`.
        unsafe { std::env::set_var(name, value) };
    }

    /// Removes `name`.
    pub(crate) fn remove(&mut self, name: &str) {
        self.save(name);
        // SAFETY: as in `set`.
        unsafe { std::env::remove_var(name) };
    }

    fn save(&mut self, name: &str) {
        if !self.saved.iter().any(|(saved, _)| saved == name) {
            self.saved.push((name.to_string(), std::env::var_os(name)));
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        for (name, value) in self.saved.drain(..).rev() {
            // SAFETY: as in `set`; the guard still holds `ENVIRONMENT`.
            match value {
                Some(value) => unsafe { std::env::set_var(&name, value) },
                None => unsafe { std::env::remove_var(&name) },
            }
        }
        if self.held.take().is_some() {
            HOLDING.set(false);
        }
    }
}

thread_local! {
    static SEARCH_PATH: std::cell::RefCell<Option<std::ffi::OsString>> =
        const { std::cell::RefCell::new(None) };
}

/// The `PATH` this thread's test set, if it set one.
pub(crate) fn search_path() -> Option<std::ffi::OsString> {
    SEARCH_PATH.with_borrow(Clone::clone)
}

/// `PATH` for the programs the controller looks up on this thread, until the guard goes.
#[cfg(unix)]
pub(crate) struct SearchPath(Option<std::ffi::OsString>);

#[cfg(unix)]
impl SearchPath {
    pub(crate) fn set(path: impl AsRef<std::ffi::OsStr>) -> Self {
        let path = path.as_ref().to_os_string();
        Self(SEARCH_PATH.with_borrow_mut(|held| held.replace(path)))
    }
}

#[cfg(unix)]
impl Drop for SearchPath {
    fn drop(&mut self) {
        let before = self.0.take();
        SEARCH_PATH.with_borrow_mut(|held| *held = before);
    }
}

pub(crate) fn templar() -> Templar {
    Templar::new(std::env::temp_dir())
}

pub(crate) fn defaults() -> ConnectionDefaults {
    ConnectionDefaults {
        remote_user: None,
        connection: None,
        private_key: None,
        host_key_checking: true,
        remote_tmp: "~/.ansible/tmp".into(),
        connect_timeout: Duration::from_secs(10),
        r#become: false,
        become_user: "root".into(),
        become_allow_same_user: false,
        become_method: "sudo".into(),
        become_exe: None,
        become_flags: None,
        become_password: None,
        ssh_common_args: Vec::new(),
        ssh_extra_args: Vec::new(),
        ssh_use_tty: true,
        names: crate::transport::ConnectionNames::default(),
        plugins: crate::transport::PluginSettings::default(),
    }
}

pub(crate) fn play(yaml: &str) -> Playbook {
    parse(yaml, "x.yml").unwrap_or_else(|e| panic!("{e:#}"))
}

/// The first play of `yaml`, compiled with no fact gathering, no roles and no tag selection.
pub(crate) fn compiled(yaml: &str) -> Compiled {
    let mut pb = play(yaml);
    pb.plays[0].gather_facts = false;
    compile(
        &pb.plays[0],
        &RoleSearch::default(),
        &TagSelection::default(),
    )
    .unwrap_or_else(|e| panic!("{e:#}"))
}

pub(crate) fn task(module: &str) -> PlayTask {
    PlayTask {
        name: "t".into(),
        module: module.into(),
        ..PlayTask::empty()
    }
}

/// A host's variables as the render path carries them: the map, and an empty shared view.
pub(crate) fn hvars(v: Value) -> HostVars {
    HostVars {
        map: crate::tags::Tagged::from(vars(v)),
        ..HostVars::default()
    }
}

pub(crate) fn vars(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

/// `run` on the context of an item with `args`, of which a managed host named `untrusted`, for a
/// task written in the playbook in `dir`: a link of its own, no variables and no keyword set. A
/// test sets what it is about with a struct update.
pub(crate) fn with_context<R>(
    args: &Map<String, Value>,
    untrusted: &BTreeSet<String>,
    dir: &Path,
    run: impl FnOnce(Context<'_>) -> R,
) -> R {
    let vars = HostVars::default();
    run(Context {
        link: &LinkFacts::default(),
        args,
        args_untrusted: untrusted,
        running_vars: &vars,
        delegated: false,
        escalated: false,
        local: false,
        item_vars: &vars,
        templar: &Templar::new(dir.to_path_buf()),
        origin: &Origin {
            file_dir: dir.to_path_buf(),
            ..Origin::default()
        },
        playbook_dir: dir,
        host_named_paths: HostNamedPaths::Refuse,
        host_named_dest_dirs: None,
        warnings: &mut Vec::new(),
        environment: None,
        timeout: None,
        check_mode: false,
        diff: false,
        no_log: false,
        async_val: 0,
        action: "probe",
        module_defaults: &[],
        resolved: &crate::collection::Resolved::default(),
    })
}
