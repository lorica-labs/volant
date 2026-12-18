// SPDX-License-Identifier: GPL-3.0-or-later
//! The facts a host answers with: what ansible-core's `clean_facts()` keeps, and the store's
//! writes and reads of them.

use std::sync::Arc;

use crate::value::{Map, Value};

use super::{VarStore, holds_template};
use crate::inventory::is_localhost;
use crate::tags::TagTree;
/// The connection plugins ansible-core 2.19.12 ships, as its `connection_loader.all()` lists
/// them on a host with no collection installed.
const CONNECTION_PLUGINS: [&str; 6] = [
    "_paramiko_ssh",
    "local",
    "paramiko_ssh",
    "psrp",
    "ssh",
    "winrm",
];

/// The collections' connection plugins this engine drives. ansible-core strips the settings of
/// its own plugins only; these are stripped too, because a host that named its own
/// `ansible_docker_host`, user or environment would choose where its next task runs.
const ENGINE_CONNECTION_PLUGINS: [&str; 8] = [
    "docker", "podman", "chroot", "lxd", "incus", "kubectl", "aws_ssm", "paramiko",
];

/// ansible-core 2.19.12's `MAGIC_VARIABLE_MAPPING` values, which include every
/// `COMMON_CONNECTION_VARS` name, then `RESTRICTED_RESULT_KEYS` and `INTERNAL_RESULT_KEYS`.
const RESTRICTED_FACTS: [&str; 39] = [
    "ansible_become",
    "ansible_become_exe",
    "ansible_become_flags",
    "ansible_become_method",
    "ansible_become_pass",
    "ansible_become_password",
    "ansible_become_user",
    "ansible_connection",
    "ansible_connection_user",
    "ansible_docker_extra_args",
    "ansible_host",
    "ansible_module_compression",
    "ansible_network_os",
    "ansible_password",
    "ansible_pipelining",
    "ansible_port",
    "ansible_private_key_file",
    "ansible_scp_extra_args",
    "ansible_sftp_extra_args",
    "ansible_shell_executable",
    "ansible_shell_type",
    "ansible_ssh_common_args",
    "ansible_ssh_executable",
    "ansible_ssh_extra_args",
    "ansible_ssh_host",
    "ansible_ssh_pass",
    "ansible_ssh_pipelining",
    "ansible_ssh_port",
    "ansible_ssh_private_key_file",
    "ansible_ssh_timeout",
    "ansible_ssh_transfer_method",
    "ansible_ssh_user",
    "ansible_timeout",
    "ansible_user",
    "ansible_rsync_path",
    "ansible_playbook_python",
    "ansible_facts",
    "add_host",
    "add_group",
];

/// Names this engine strips although ansible-core keeps them, because it reads them where the
/// reference does not. `ansible_remote_tmp` is where the agent is cached, and for an escalated
/// link that is the target user's own `remote_tmp`, checked only by the version line the cached
/// file prints: a connecting user who could name it could plant a script there that `sudo` then
/// runs as the `become_user`. Under the reference the same name only moves the connecting user's
/// own module files, which that user can already change.
///
/// `ansible_package_use` is here for the scan's sake rather than for a privilege: `package` reads
/// it through [`host_setting`](super::host_setting) like every other name that picks what runs,
/// so the scan guarding this list stays total. A host that set it could only pick another backend
/// of a closed list, which its own `pkg_mgr` fact already does.
///
/// `ansible_async_dir` is where a job writes its status file and the directory `async_status`
/// removes one from in `cleanup`: a host that named it for itself would choose where the agent,
/// escalated or not, writes and deletes.
///
/// `ansible_executable` is the shell a chroot's commands run under: a tree that named its own
/// would choose the program its next task starts with.
///
/// `ansible_sudo_*`, `ansible_su_*` and `ansible_su_prompt_l10n` are the escalation settings of
/// one method, read like their `ansible_become_*` twins: a host must not name its own `exe`,
/// `user`, password or the directory `sudo` starts in.
///
/// `ansible_host_key_checking` and `ansible_ssh_host_key_checking` turn host key checking off
/// for a `paramiko_ssh` host: a host must not vouch for its own key.
///
/// `ansible_python_module_rlimit_nofile` sets the open file limit every module starts with: a
/// host that named its own could starve the modules the play runs there.
///
/// `ansible_interpreter_python_fallback` is the list of names a discovery probes through a shell
/// line on the host: a host that named its own would choose the interpreter every module runs
/// under.
///
/// `ansible_no_target_syslog`, `ansible_syslog_facility` and `ansible_inject_invocation` decide
/// where a module logs what it ran and whether it returns its arguments: no host chooses them.
///
/// `ansible_worker_session_isolation` keeps a command off the controller's terminal: a host that
/// turned it off could read from that terminal through a local task.
const ENGINE_RESTRICTED_FACTS: [&str; 22] = [
    "ansible_inject_invocation",
    "ansible_worker_session_isolation",
    "ansible_interpreter_python_fallback",
    "ansible_host_key_checking",
    "ansible_python_module_rlimit_nofile",
    "ansible_no_target_syslog",
    "ansible_syslog_facility",
    "ansible_ssh_host_key_checking",
    "ansible_remote_tmp",
    "ansible_executable",
    "ansible_package_use",
    "ansible_async_dir",
    "ansible_sudo_exe",
    "ansible_sudo_flags",
    "ansible_sudo_user",
    "ansible_sudo_pass",
    "ansible_sudo_chdir",
    "ansible_su_exe",
    "ansible_su_flags",
    "ansible_su_user",
    "ansible_su_pass",
    "ansible_su_prompt_l10n",
];

/// Whether ansible-core's `clean_facts()` removes a fact of this name before it becomes a
/// variable: a connection or escalation setting, `ansible_<connection plugin>_*` unless it ends
/// in `_bridge` or `_gwbridge`, any `ansible_become_*`, any `ansible_*_interpreter`, and the
/// engine's own result keys - except `ansible_ssh_host_key_*`, which `setup` reports and which
/// it always keeps.
pub(super) fn restricted_fact(key: &str) -> bool {
    if key.starts_with("ansible_ssh_host_key_") && key != "ansible_ssh_host_key_checking" {
        return false;
    }
    let plugin_setting = CONNECTION_PLUGINS
        .iter()
        .chain(&ENGINE_CONNECTION_PLUGINS)
        .any(|plugin| {
            key.strip_prefix("ansible_")
                .and_then(|rest| rest.strip_prefix(plugin))
                .is_some_and(|rest| rest.starts_with('_'))
        })
        && !key.ends_with("_bridge")
        && !key.ends_with("_gwbridge");
    // `^ansible_.*_interpreter$`: both underscores are its own, so `ansible_interpreter` is not.
    let interpreter = key.len() >= "ansible__interpreter".len()
        && key.starts_with("ansible_")
        && key.ends_with("_interpreter");
    RESTRICTED_FACTS.contains(&key)
        || ENGINE_RESTRICTED_FACTS.contains(&key)
        || key.starts_with("ansible_become_")
        || plugin_setting
        || interpreter
}

/// ansible-core's `strip_internal_keys()`: every `_ansible_*` key, at any depth, goes without a
/// word.
pub(crate) fn strip_internal_keys(value: &mut Value) {
    match value {
        Value::Object(map) => {
            Arc::make_mut(map).retain(|key, _| !key.starts_with("_ansible_"));
            Arc::make_mut(map)
                .values_mut()
                .for_each(strip_internal_keys);
        }
        Value::Array(items) => Arc::make_mut(items)
            .iter_mut()
            .for_each(strip_internal_keys),
        _ => {}
    }
}

/// A module's `ansible_facts` the two ways the reference files them: the names that land flat,
/// through `clean_facts()`, and the copy `namespace_facts()` makes, the prefix `setup` returned
/// taken off except on `ansible_local`. The third list holds the restricted names
/// `clean_facts()` took out of the flat half.
pub(super) fn split_facts(
    facts: &Map<String, Value>,
) -> (Map<String, Value>, Map<String, Value>, Vec<String>) {
    let mut flat = Map::new();
    let mut namespaced = Map::new();
    let mut restricted = Vec::new();
    // `inject_facts_as_vars = false` leaves `ansible_local` as the one fact that lands flat.
    let inject = crate::config::run().inject_facts;
    for (key, value) in facts {
        if restricted_fact(key) {
            restricted.push(key.clone());
        } else if !key.starts_with("_ansible_") && (inject || key == "ansible_local") {
            let mut value = value.clone();
            strip_internal_keys(&mut value);
            flat.insert(key.clone(), value);
        }
        namespaced.insert(bare_name(key).to_string(), value.clone());
    }
    (flat, namespaced, restricted)
}

/// The name a fact has under `ansible_facts`: without the `ansible_` prefix `setup` adds.
fn bare_name(key: &str) -> &str {
    match key.strip_prefix("ansible_") {
        Some(bare) if key != "ansible_local" => bare,
        _ => key,
    }
}

/// What a host that has gathered nothing, or whose facts were cleared, answers for its facts:
/// `ansible_facts` is there and empty. Measured on ansible-core 2.19.12, `ansible_facts | length`
/// reads 0 on a host that never ran `setup`, and `ansible_facts is defined` is true.
pub(super) fn no_facts() -> &'static Arc<crate::vars::ReadMap> {
    static EMPTY: std::sync::OnceLock<Arc<crate::vars::ReadMap>> = std::sync::OnceLock::new();
    EMPTY.get_or_init(|| {
        Arc::new(Map::from_iter([("ansible_facts".to_string(), Value::from(Map::new()))]).into())
    })
}

impl VarStore {
    /// Writes a fact the playbook wrote: `include_vars`, and the engine's own bookkeeping. Whatever
    /// the name held before, the value has `tree` and nothing else.
    ///
    /// A value still holding a template is rendered again by every task that reads it, and what
    /// it names can be another host's variable; see [`VarStore::templated_facts`].
    pub fn set_fact(&mut self, host: &str, key: &str, value: Value, tree: Option<TagTree>) {
        self.templated_facts |= holds_template(&value);
        self.write_fact(host, key, value, tree);
    }

    /// Writes a variable `include_vars` read, `data` when the file held what a managed host
    /// returned. It lands under the `set_fact` layer, see `VarStore::included`.
    pub fn set_included(
        &mut self,
        host: &str,
        key: &str,
        value: Value,
        tree: Option<TagTree>,
        data: bool,
    ) {
        self.templated_facts |= !data && holds_template(&value);
        let tree = if data {
            Some(crate::tags::from_host(tree))
        } else {
            tree
        };
        self.included_halves.remove(host);
        Arc::make_mut(self.included.entry(host.to_string()).or_default()).insert(
            key.to_string(),
            value,
            tree,
        );
        self.forget_host(host);
    }

    /// Whether the playbook has written, while the run went, a fact that is still a template: an
    /// `include_vars` file whose values render, most often. Nothing before the run could read
    /// what such a value names, so from then on the executor makes every step a boundary.
    pub fn templated_facts(&self) -> bool {
        self.templated_facts
    }

    fn write_fact(&mut self, host: &str, key: &str, value: Value, tree: Option<TagTree>) {
        Arc::make_mut(self.facts.entry(host.to_string()).or_default()).insert(
            key.to_string(),
            value,
            tree,
        );
        self.forget_host(host);
    }

    /// Writes a fact that came from a managed host: a module result, a `register`, a `set_fact`.
    /// The name is data from here on, and a template that reads it is not rendered again.
    pub fn set_host_fact(&mut self, host: &str, key: &str, value: Value) {
        self.set_registered(host, key, value, None);
    }

    /// [`VarStore::set_host_fact`] for a registered result, with the tags of its parts. Not
    /// `set_fact`: a template a host returned is data and is never rendered, so it reads nothing.
    pub fn set_registered(&mut self, host: &str, key: &str, value: Value, tree: Option<TagTree>) {
        self.write_fact(host, key, value, Some(crate::tags::from_host(tree)));
    }

    /// Merges the `ansible_facts` a module returned into one host's facts, under both the names
    /// the reference gives them.
    ///
    /// Each key lands flat as the module spelled it, **and** under `ansible_facts` without the
    /// `ansible_` prefix `setup` puts on every name it returns: ansible-core's `clean_facts()`
    /// adds no prefix and `namespace_facts()` takes it off. So `ansible_distribution` is flat and
    /// `distribution` namespaced, and a bare `module_setup` or `packages` is bare in both.
    /// Measurement 10 of plan 1.5 is what settles the pair: `gather_facts: true` followed by a
    /// `set_fact: ansible_hostname: SHADOWED` leaves both readable, the flat name masked and
    /// `ansible_facts.hostname` still holding what the host reported. So the two are separate
    /// names and a later write to one leaves the other alone. Writing only the flat half breaks
    /// `ansible_facts['hostname']`, which is how playbooks that survived the injection being
    /// turned off read a fact.
    ///
    /// The namespace is merged rather than replaced: a run gathers with `setup` and then asks
    /// `package_facts` for more, and the second must not drop what the first found.
    ///
    /// Untrusted, every one of them, and this is the entry point that makes that true for a whole
    /// module result at once. They are a managed host's own words - a hostname the host chose, a
    /// package name it printed - so a template in a value is text from here on.
    ///
    /// Never flat under a restricted name: a managed host must not choose the address, user,
    /// `ssh` arguments or interpreter of its own next task, and gathered facts rank over the
    /// inventory that normally sets them. `restricted_fact` is ansible-core's `clean_facts()`;
    /// what it takes out is returned, the names not yet warned about in this run, for the
    /// caller's `Removed restricted key from module data` warning. The namespaced copy keeps
    /// them, as the reference's does: nothing reads a connection setting from there.
    pub fn gather_facts(&mut self, host: &str, facts: &Map<String, Value>) -> Vec<String> {
        let removed = self.merge_gathered(host, facts);
        if !self.caching() {
            return removed;
        }
        self.persisted
            .entry(host.to_string())
            .or_default()
            .extend(facts.iter().map(|(k, v)| (k.clone(), v.clone())));
        self.write_cache(host);
        removed
    }

    /// Sets the fact cache the run writes to and whether `gathering` is `smart`.
    pub fn set_fact_cache(&mut self, cache: Option<crate::fact_cache::FactCache>, smart: bool) {
        self.fact_cache = cache;
        self.smart = smart;
    }

    pub fn fail_cache(&mut self, failure: crate::fact_cache::CacheFailure) {
        self.cache_failure = Some(failure);
    }

    pub fn take_cache_failure(&mut self) -> Option<crate::fact_cache::CacheFailure> {
        self.cache_failure.take()
    }

    /// Takes what the cache held for `host`, in its tagged form, as that host's gathered facts,
    /// without writing it back. A value that comes back tagged keeps its tags.
    pub fn load_cached(&mut self, host: &str, cached: Map<String, Value>) {
        let mut facts = Map::new();
        let mut trees = Vec::new();
        for (key, value) in &cached {
            let (value, tree) = crate::fact_cache::split(value.clone());
            if let Some(tree) = tree {
                trees.push((key.clone(), tree));
            }
            facts.insert(key.clone(), value);
        }
        self.merge_gathered(host, &facts);
        if !trees.is_empty() {
            let (flat, _, _) = split_facts(&facts);
            let mut tags = crate::tags::TagMap::new();
            let mut namespaced = Vec::new();
            for (key, tree) in trees {
                if flat.contains_key(&key) {
                    tags.insert(key.clone(), tree.clone());
                }
                namespaced.push((bare_name(&key).to_string(), tree));
            }
            tags.insert(
                "ansible_facts".into(),
                TagTree::Node(
                    crate::tags::TagSetId::NONE,
                    crate::tags::Children::Map(namespaced.into()),
                ),
            );
            self.gathered_tags.insert(host.to_string(), Arc::new(tags));
        }
        self.persisted.insert(host.to_string(), cached);
    }

    /// Whether anything reads `persisted` back: a `jsonfile` cache, or `gathering = smart`.
    fn caching(&self) -> bool {
        self.fact_cache.is_some() || self.smart
    }

    /// Whether `gathering = smart` has no need to gather `host`: the cache holds facts a gather
    /// left, which the reference marks with `_ansible_facts_gathered`.
    pub fn skips_gathering(&self, host: &str) -> bool {
        self.smart
            && self
                .persisted
                .get(host)
                .and_then(|facts| facts.get("_ansible_facts_gathered"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
    }

    /// Adds a `set_fact` that said `cacheable: true` to `host`'s cache entry.
    /// The file is written by [`VarStore::write_cache`], once per task.
    pub fn cache_fact(&mut self, host: &str, key: &str, value: &Value, tree: Option<&TagTree>) {
        if !self.caching() {
            return;
        }
        if !crate::fact_cache::fits(value) {
            eprintln!(
                "[WARNING]: The fact '{key}' of {host} nests too deep for the fact cache and is not cached."
            );
            return;
        }
        self.persisted
            .entry(host.to_string())
            .or_default()
            .insert(key.to_string(), crate::fact_cache::tag(value, tree));
    }

    pub fn write_cache(&self, host: &str) {
        if let (Some(cache), Some(entry)) = (&self.fact_cache, self.persisted.get(host))
            && let Err(err) = cache.write(host, entry)
        {
            eprintln!("[WARNING]: Unable to write the fact cache entry of {host}: {err}");
        }
    }

    fn merge_gathered(&mut self, host: &str, facts: &Map<String, Value>) -> Vec<String> {
        // Before the write, so the store holds the only reference it can: a task still holding
        // the gathered map keeps its snapshot, and this write goes to a copy.
        self.host_facts.remove(host);
        let (flat, namespaced, restricted) = split_facts(facts);
        self.forget_gathered_tags(host, &flat, &namespaced);
        let gathered = Arc::make_mut(self.gathered.entry(host.to_string()).or_default());
        let mut namespace = gathered
            .get("ansible_facts")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        gathered.extend(flat);
        namespace.extend(namespaced);
        gathered.insert("ansible_facts".into(), Value::from(namespace));
        self.forget_host(host);
        let mut removed: Vec<String> = restricted
            .into_iter()
            .filter(|key| self.warned_restricted.insert(key.clone()))
            .collect();
        // The reference's order is a Python set's; name order at least reads the same each run.
        removed.sort();
        removed
    }

    /// Drops the tags of the names a gather writes again: what a module returns carries none.
    fn forget_gathered_tags(
        &mut self,
        host: &str,
        flat: &Map<String, Value>,
        namespaced: &Map<String, Value>,
    ) {
        let Some(tags) = self.gathered_tags.get_mut(host) else {
            return;
        };
        let tags = Arc::make_mut(tags);
        tags.retain(|name, _| !flat.contains_key(name));
        if let Some(TagTree::Node(own, crate::tags::Children::Map(kids))) =
            tags.get("ansible_facts").cloned()
        {
            let kept: Vec<_> = Vec::from(kids)
                .into_iter()
                .filter(|(name, _)| !namespaced.contains_key(name))
                .collect();
            match TagTree::node(own, crate::tags::Children::Map(kept.into())) {
                Some(tree) => tags.insert("ansible_facts".into(), tree),
                None => tags.shift_remove("ansible_facts"),
            };
        }
        if tags.is_empty() {
            self.gathered_tags.remove(host);
        }
    }

    /// Whether `host` is the `localhost` the reference conjures because the inventory has none.
    /// A spelling that another host of the inventory answers to is that host, not an implicit one.
    pub fn is_implicit_localhost(&self, host: &str) -> bool {
        is_localhost(host)
            && !self.inventory_vars.contains_key(host)
            && self.controller_alias(host).is_none()
    }

    /// The inventory's own host that answers to `host`: see `Inventory::controller_alias`.
    pub fn controller_alias(&self, host: &str) -> Option<&str> {
        if !is_localhost(host) || self.inventory_vars.contains_key(host) {
            return None;
        }
        self.groups["all"]
            .iter()
            .map(String::as_str)
            .find(|name| is_localhost(name))
    }

    /// Whether every one of `hosts` already holds `key` among the facts a module returned.
    pub fn all_gathered(&self, hosts: &[String], key: &str) -> bool {
        hosts.iter().all(|host| {
            self.gathered
                .get(host)
                .is_some_and(|facts| facts.contains_key(key))
        })
    }
}
