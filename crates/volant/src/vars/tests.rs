// SPDX-License-Identifier: GPL-3.0-or-later
use std::path::Path;

use super::facts::restricted_fact;
use super::load::extend;
use super::*;
use crate::template::Vars;
use crate::testing::{
    from_host_names, hosts_with_host_values, scratch, write, written, written_tree,
};
use crate::value::json;

fn tree() -> tempfile::TempDir {
    let tmp = scratch();
    let dir = tmp.path();
    for (rel, text) in [
        (
            "inventory/hosts.ini",
            "[web]\nweb1 tier=ini\n[web:vars]\nfrom=ini_group\n",
        ),
        (
            "inventory/group_vars/all.yml",
            "layer: inv_all\nonly_inv_all: 1\n",
        ),
        (
            "inventory/group_vars/web/10-first.yml",
            "layer: inv_web\nsplit: first\n",
        ),
        ("inventory/group_vars/web/20-second.yaml", "split: second\n"),
        ("inventory/host_vars/web1.json", r#"{"layer": "inv_host"}"#),
        ("play/group_vars/all", "play_all: yes\n"),
        ("play/host_vars/web1.yml", "layer: play_host\n"),
        ("play/group_vars/.hidden.yml", "hidden: true\n"),
        ("play/group_vars/all.yml~", "backup: true\n"),
    ] {
        write(dir, rel, text);
    }
    tmp
}

fn store(dir: &Path) -> (Inventory, VarStore) {
    let inv = Inventory::load(&dir.join("inventory").join("hosts.ini")).unwrap();
    let store = VarStore::new(
        &inv,
        Some(&dir.join("inventory").join("hosts.ini")),
        &dir.join("play"),
        Tagged::from(Map::new()),
    )
    .unwrap();
    (inv, store)
}

fn scope(hosts: &[&str]) -> Scope {
    let names: Vec<String> = hosts.iter().map(ToString::to_string).collect();
    Scope {
        play_hosts: names.clone().into(),
        batch_hosts: names.clone().into(),
        all_play_hosts: names.into(),
        ..Scope::default()
    }
}

/// Directories layer in name order under the play, vars_files, task vars, `set_fact` and `-e`;
/// hidden and backup files are ignored.
#[test]
fn directory_and_run_layers_stack_in_the_reference_order() {
    {
        let tmp = tree();
        let dir = tmp.path();
        let (_, mut store) = store(dir);
        let v = store.for_host("web1", &scope(&["web1"]));
        assert_eq!(
            v["layer"],
            json!("play_host"),
            "playbook host_vars is the highest directory source"
        );
        assert_eq!(v["only_inv_all"], json!(1));
        assert_eq!(
            v["split"],
            json!("second"),
            "files in a directory apply in name order"
        );
        assert_eq!(v["from"], json!("ini_group"));
        assert_eq!(v["tier"], json!("ini"));
        assert_eq!(
            v["play_all"],
            json!(true),
            "yes as data is a boolean too, matching PyYAML"
        );
        assert!(!v.contains_key("hidden") && !v.contains_key("backup"));
    }
    {
        let tmp = tree();
        let dir = tmp.path();
        let inv = Inventory::load(&dir.join("inventory").join("hosts.ini")).unwrap();
        let extra: Map<String, Value> = json!({"layer": "extra"}).as_object().unwrap().clone();
        let mut store = VarStore::new(
            &inv,
            Some(&dir.join("inventory").join("hosts.ini")),
            &dir.join("play"),
            Tagged::from(extra),
        )
        .unwrap();
        let mut sc = scope(&["web1"]);
        sc.play_vars = Tagged::from(
            json!({"layer": "play", "p": 1})
                .as_object()
                .unwrap()
                .clone(),
        );
        sc.vars_files = Arc::new(VarsFiles::new(&[Arc::new(Tagged::from(
            json!({"p": 2, "f": 1}).as_object().unwrap().clone(),
        ))]));
        sc.task_vars = Tagged::from(json!({"f": 2, "t": 1}).as_object().unwrap().clone());
        store.set_fact("web1", "t", json!(2), None);
        store.set_fact("web1", "fact", json!("set"), None);
        let v = store.for_host("web1", &sc);
        assert_eq!(v["layer"], json!("extra"), "extra vars beat everything");
        assert_eq!(v["p"], json!(2), "vars_files beat play vars");
        assert_eq!(v["f"], json!(2), "task vars beat vars_files");
        assert_eq!(v["t"], json!(2), "set_fact beats task vars");
        assert_eq!(v["fact"], json!("set"));
    }
}

/// Every host variable the engine reads to decide where, as whom or under what a task runs is
/// one a managed host cannot set through `ansible_facts`.
#[test]
fn every_host_setting_is_stripped_from_gathered_facts() {
    let reader = regex::Regex::new(
        r#"\b(?:host_setting|setting_text|setting_args)\((?:[^;"]*?,)?\s*"(ansible_[a-z0-9_]+)""#,
    )
    .unwrap();
    // A lookup or an index, not an array literal: `vars["ansible_host"]`, never `= ["..."]`.
    let bypass = regex::Regex::new(r#"(?:\.get\(|[\w)\]]\[)"(ansible_[a-z0-9_]+)""#).unwrap();
    let tests = regex::Regex::new(r"#\[cfg\(test\)\]\s*mod (?:tests|testing)\b").unwrap();
    let mut read = BTreeSet::new();
    let mut bypasses = Vec::new();
    let mut stack = vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("rs")
                || path
                    .file_name()
                    .is_some_and(|n| n == "tests.rs" || n == "test_support.rs")
            {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            let code = tests.split(&source).next().unwrap_or_default();
            for c in reader.captures_iter(code) {
                read.insert(c[1].to_string());
            }
            for c in bypass.captures_iter(code) {
                // `template` only asks whether `ansible_managed` is there before writing its
                // own; the value decides nothing and reaches the file as text. The callback reads
                // `ansible_display_skipped_hosts` in the extra variables alone. `ansible_loop_var` is
                // read in a loop item's result, where the engine has just written it, for its label.
                if !matches!(
                    &c[1],
                    "ansible_facts"
                        | "ansible_managed"
                        | "ansible_display_skipped_hosts"
                        | "ansible_loop_var"
                ) {
                    bypasses.push(format!("{}: {}", path.display(), &c[1]));
                }
            }
        }
    }
    assert!(
        bypasses.is_empty(),
        "read by name outside `host_setting`: {bypasses:?}"
    );
    // The connection settings are read through the tables of `transport::names`, which the
    // pattern above cannot see.
    read.extend(crate::transport::connection_variables().map(str::to_string));
    for known in [
        "ansible_host",
        "ansible_become_password",
        "ansible_python_interpreter",
    ] {
        assert!(read.contains(known), "the scan missed {known}: {read:?}");
    }
    let kept: Vec<_> = read.iter().filter(|n| !restricted_fact(n)).collect();
    assert!(
        kept.is_empty(),
        "a managed host can set these for itself: {kept:?}"
    );
}

/// Gathered facts rank under the play and over the inventory; a role's defaults, vars and
/// parameters sit where the reference puts them.
#[test]
#[expect(clippy::too_many_lines)]
fn facts_and_role_layers_rank_as_the_reference_ranks_them() {
    {
        let inv = Inventory::parse_ini("h1 ansible_inv=from-inventory\n").unwrap();
        let mut store =
            VarStore::new(&inv, None, Path::new("."), Tagged::from(Map::new())).unwrap();
        store.set_fact("h1", "ansible_kept", json!("from-set-fact"), None);
        let facts = json!({"ansible_inv": "Ubuntu", "ansible_play": "Ubuntu", "ansible_task": "Ubuntu", "ansible_kept": "Ubuntu"});
        store.gather_facts("h1", facts.as_object().unwrap());
        let mut sc = scope(&["h1"]);
        sc.play_vars = Tagged::from(
            json!({"ansible_play": "from-play"})
                .as_object()
                .unwrap()
                .clone(),
        );
        sc.task_vars = Tagged::from(
            json!({"ansible_task": "from-task"})
                .as_object()
                .unwrap()
                .clone(),
        );
        let v = store.for_host("h1", &sc);
        assert_eq!(
            v["ansible_inv"],
            json!("Ubuntu"),
            "a fact beats an inventory variable"
        );
        assert_eq!(
            v["ansible_play"],
            json!("from-play"),
            "a play variable beats a fact"
        );
        assert_eq!(
            v["ansible_task"],
            json!("from-task"),
            "a task variable beats a fact"
        );
        assert_eq!(
            v["ansible_kept"],
            json!("from-set-fact"),
            "a later setup keeps a set_fact"
        );
        let untrusted = from_host_names(&mut store, "h1", &sc);
        assert!(
            untrusted.contains("ansible_inv"),
            "the fact that answers is untrusted"
        );
        for name in ["ansible_play", "ansible_task", "ansible_kept"] {
            assert!(
                !untrusted.contains(name),
                "{name} answers with the author's value"
            );
        }
        assert_eq!(
            store.hostvars_shared("h1")["h1"]["ansible_kept"],
            json!("from-set-fact"),
            "hostvars ranks them the same way"
        );
    }
    {
        // ansible-core's vars cache: above a task's `vars:`, under `set_fact` in either order.
        let inv = Inventory::parse_ini("h1\n").unwrap();
        let mut store =
            VarStore::new(&inv, None, Path::new("."), Tagged::from(Map::new())).unwrap();
        store.set_fact("h1", "before", json!("set_fact"), None);
        store.set_included("h1", "before", json!("include"), None, false);
        store.set_included("h1", "after", json!("include"), None, false);
        store.set_fact("h1", "after", json!("set_fact"), None);
        store.set_included("h1", "task", json!("include"), None, false);
        let mut sc = scope(&["h1"]);
        sc.task_vars = Tagged::from(json!({"task": "task"}).as_object().unwrap().clone());
        let v = store.for_host("h1", &sc);
        assert_eq!(v["before"], json!("set_fact"));
        assert_eq!(v["after"], json!("set_fact"));
        assert_eq!(v["task"], json!("include"), "include_vars beats task vars");
        assert_eq!(
            store.hostvars_shared("h1")["h1"]["before"],
            json!("set_fact")
        );
    }
    {
        let inv = Inventory::parse_ini("h1 d=inv-host\n").unwrap();
        let role = |extra: Map<String, Value>| Scope {
            role_defaults: Tagged::from(
                json!({"d": "role-default", "shared": "role-default"})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
            role_vars: Tagged::from(
                json!({"v": "role-var", "shared": "role-var"})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
            role_params: Tagged::from(json!({"p": "param"}).as_object().unwrap().clone()),
            play_vars: Tagged::from(json!({"shared": "play-var"}).as_object().unwrap().clone()),
            task_vars: Tagged::from(extra),
            ..Scope::default()
        };

        let mut store =
            VarStore::new(&inv, None, Path::new("."), Tagged::from(Map::new())).unwrap();
        store.set_fact("h1", "p", json!("fact"), None);
        let v = store.for_host("h1", &role(Map::new()));
        assert_eq!(
            v["d"],
            json!("inv-host"),
            "a role default loses to an inventory variable"
        );
        assert_eq!(
            v["shared"],
            json!("role-var"),
            "a role's vars beat the play's own vars:"
        );
        assert_eq!(
            v["p"],
            json!("param"),
            "a role parameter beats a fact of the same name"
        );

        let task = json!({"shared": "task-var"}).as_object().unwrap().clone();
        let v = store.for_host("h1", &role(task));
        assert_eq!(
            v["shared"],
            json!("task-var"),
            "a task's vars: beat a role's vars"
        );
        assert_eq!(
            v["v"],
            json!("role-var"),
            "and leave the rest of them alone"
        );

        let extra: Map<String, Value> = json!({"p": "extra"}).as_object().unwrap().clone();
        let mut store = VarStore::new(&inv, None, Path::new("."), Tagged::from(extra)).unwrap();
        let v = store.for_host("h1", &role(Map::new()));
        assert_eq!(
            v["p"],
            json!("extra"),
            "an extra var beats a role parameter"
        );
    }
}

/// Magic variables are present, and the batch, live play and resolved play are three host lists.
#[test]
fn the_magic_variables_follow_the_batch_and_the_play() {
    {
        let tmp = tree();
        let dir = tmp.path();
        let (_, mut store) = store(dir);
        let v = store.for_host("web1", &scope(&["web1"]));
        assert_eq!(v["inventory_hostname"], json!("web1"));
        assert_eq!(v["inventory_hostname_short"], json!("web1"));
        assert_eq!(v["group_names"], json!(["web"]));
        for name in [
            "hostvars",
            "groups",
            "ansible_play_hosts",
            "ansible_play_hosts_all",
            "ansible_play_batch",
            "play_hosts",
        ] {
            assert!(
                v.get(name).is_none(),
                "{name} is handed to templates as a shared view, not merged into the map"
            );
        }
        let shared = store.shared_values(&scope(&["web1"]));
        assert_eq!(shared["groups"]["web"], json!(["web1"]));
        assert_eq!(shared["ansible_play_hosts"], json!(["web1"]));
        assert_eq!(shared["ansible_play_hosts_all"], json!(["web1"]));
        assert_eq!(shared["ansible_play_batch"], json!(["web1"]));
        // Asking the host's variables by name, which is what an argument spec does, answers for
        // the five as well: they are somewhere else, not gone.
        let host = HostVars {
            map: Tagged::from(v.clone()),
            hostvars: Arc::default(),
            shared,
            ..HostVars::default()
        };
        assert_eq!(
            host.get("groups").map(|g| &g["web"]),
            Some(&json!(["web1"]))
        );
        assert_eq!(host.get("inventory_hostname"), Some(&json!("web1")));
        assert_eq!(
            v["playbook_dir"],
            json!(dir.join("play").display().to_string())
        );
        assert_eq!(
            v["inventory_dir"],
            json!(dir.join("inventory").display().to_string())
        );
        assert_eq!(
            v["inventory_file"],
            json!(
                dir.join("inventory")
                    .join("hosts.ini")
                    .display()
                    .to_string()
            )
        );
        assert_eq!(v["omit"], json!(omit_token()));
        assert_eq!(v["ansible_check_mode"], json!(false));
    }
    {
        let inv = Inventory::parse_ini("[web]\nh1\nh2\nh3\n").unwrap();
        let mut store =
            VarStore::new(&inv, None, Path::new("."), Tagged::from(Map::new())).unwrap();
        let v = store.shared_values(&Scope {
            play_hosts: vec!["h2".into(), "h3".into()].into(),
            batch_hosts: vec!["h2".into()].into(),
            all_play_hosts: vec!["h1".into(), "h2".into(), "h3".into()].into(),
            ..Scope::default()
        });
        assert_eq!(v["ansible_play_hosts"], json!(["h2", "h3"]));
        assert_eq!(v["ansible_play_batch"], json!(["h2"]));
        assert_eq!(v["play_hosts"], json!(["h2"]));
        assert_eq!(v["ansible_play_hosts_all"], json!(["h1", "h2", "h3"]));
        // The map is cached, and the next batch is a different answer: asking again with other
        // lists has to rebuild it.
        let next = store.shared_values(&Scope {
            play_hosts: vec!["h3".into()].into(),
            batch_hosts: vec!["h3".into()].into(),
            all_play_hosts: vec!["h1".into(), "h2".into(), "h3".into()].into(),
            ..Scope::default()
        });
        assert_eq!(next["ansible_play_hosts"], json!(["h3"]));
        assert_eq!(next["ansible_play_batch"], json!(["h3"]));
    }
}

/// The run's own tag lists decide the kubeconfig block; a host fact of either name loses.
#[test]
fn the_run_s_tag_lists_decide_the_kubeconfig_block() {
    let inventory = Inventory::parse_ini("h1\n").unwrap();
    let mut store =
        VarStore::new(&inventory, None, Path::new("."), Tagged::from(Map::new())).unwrap();
    let templar = Templar::new(PathBuf::from("."));
    let condition = "kubectl_installed.rc == 0 and (k3s_server_copy_yaml.changed or 'kubeconfig' in ansible_run_tags)";
    let holds = |store: &mut VarStore| {
        let mut v = store.for_host("h1", &scope(&["h1"]));
        v.insert("kubectl_installed".into(), json!({"rc": 0}));
        v.insert("k3s_server_copy_yaml".into(), json!({"changed": false}));
        (
            templar.condition(condition, &v).unwrap(),
            v["ansible_run_tags"].clone(),
            v["ansible_skip_tags"].clone(),
        )
    };
    assert_eq!(holds(&mut store), (false, json!(["all"]), json!([])));

    store.set_host_fact("h1", "ansible_run_tags", json!(["kubeconfig"]));
    assert_eq!(holds(&mut store), (false, json!(["all"]), json!([])));

    store.set_tags(&["kubeconfig".to_string()], &[]);
    assert_eq!(holds(&mut store), (true, json!(["kubeconfig"]), json!([])));
    store.set_tags(&["all".to_string()], &["foo".to_string()]);
    assert_eq!(holds(&mut store), (false, json!(["all"]), json!(["foo"])));
}

/// `hostvars` answers for the three spellings of the controller, listed or not, as ansible-core
/// 2.19.12 does: an unlisted one is an implicit local host, a spelling of a listed one is that host.
#[rstest::rstest]
#[case::implicit_localhost("", "web1", "localhost", "localhost", json!("local"), json!(null))]
#[case::implicit_loopback("", "web1", "127.0.0.1", "localhost", json!("local"), json!(null))]
#[case::implicit_v6("", "web1", "::1", "localhost", json!("local"), json!(null))]
#[case::named_after_the_first_spelling("", "::1", "localhost", "::1", json!("local"), json!(null))]
#[case::listed_keeps_its_vars("localhost foo=1\n", "web1", "localhost", "localhost", json!(null), json!(1))]
#[case::another_spelling_is_the_listed_host("localhost foo=1\n", "web1", "::1", "localhost", json!(null), json!(1))]
#[case::the_first_listed_wins("::1 foo=2\nlocalhost foo=1\n", "web1", "127.0.0.1", "::1", json!(null), json!(2))]
fn hostvars_answers_for_every_spelling_of_the_controller(
    #[case] listed: &str,
    #[case] first_host: &str,
    #[case] spelling: &str,
    #[case] name: &str,
    #[case] connection: Value,
    #[case] foo: Value,
) {
    let tmp = scratch();
    let dir = tmp.path();
    write(
        dir,
        "inventory/hosts.ini",
        &format!("[web]\nweb1\n{listed}"),
    );
    let inv = Inventory::load(&dir.join("inventory").join("hosts.ini")).unwrap();
    let mut store = VarStore::new(
        &inv,
        Some(&dir.join("inventory").join("hosts.ini")),
        &dir.join("play"),
        Tagged::from(Map::new()),
    )
    .unwrap();
    crate::runtime::resolve::set_test_python(Some("/ctl/python3"));
    let view = store.hostvars_shared(first_host);
    let entry = &*settled(&view[spelling]);
    assert_eq!(entry["inventory_hostname"], json!(name));
    assert_eq!(
        entry.get("ansible_connection").unwrap_or(&Value::Null),
        &connection
    );
    assert_eq!(entry.get("foo").unwrap_or(&Value::Null), &foo);
    if connection == json!("local") {
        assert_eq!(entry["ansible_python_interpreter"], json!("/ctl/python3"));
    }
    assert_eq!(entry["ansible_facts"], json!({}));
}

/// Finding the controller's Python starts one, so the implicit host's entry holds a stand-in until
/// it is read, and a layer above the inventory's own still replaces the interpreter before then.
#[rstest::rstest]
#[case::the_controllers_python(None, Some("/ctl/python3"), Some(json!("/ctl/python3")))]
#[case::none_resolves(None, None, None)]
#[case::a_host_file_wins(Some("ansible_python_interpreter: /hv/python\n"), Some("/ctl/python3"), Some(json!("/hv/python")))]
fn the_implicit_hosts_interpreter_is_looked_up_when_its_entry_is_read(
    #[case] host_file: Option<&str>,
    #[case] controller: Option<&str>,
    #[case] want: Option<Value>,
) {
    let tmp = scratch();
    let dir = tmp.path();
    write(dir, "inventory/hosts.ini", "[web]\nweb1\n");
    if let Some(text) = host_file {
        write(dir, "inventory/host_vars/localhost.yml", text);
    }
    let inv = Inventory::load(&dir.join("inventory").join("hosts.ini")).unwrap();
    let mut store = VarStore::new(
        &inv,
        Some(&dir.join("inventory").join("hosts.ini")),
        &dir.join("play"),
        Tagged::from(Map::new()),
    )
    .unwrap();
    crate::runtime::resolve::set_test_python(controller);
    let view = store.hostvars_shared("web1");
    let raw = view["localhost"].get("ansible_python_interpreter");
    if host_file.is_none() {
        assert_eq!(raw, Some(&json!(PENDING_PYTHON)), "built without a lookup");
    }
    let entry = settled(&view["localhost"]);
    assert_eq!(entry.get("ansible_python_interpreter"), want.as_ref());
}

/// What a managed host returned stays data, whichever spelling of the controller a template reads
/// it through: the hosts that hold such text include every spelling once one of them does.
#[rstest::rstest]
#[case::listed("localhost\n", "localhost", true)]
#[case::listed_loopback("127.0.0.1\n", "127.0.0.1", true)]
#[case::implicit("", "localhost", true)]
#[case::implicit_under_another_spelling("", "::1", true)]
#[case::another_host("", "web1", false)]
fn the_controller_s_text_is_data_under_every_spelling(
    #[case] listed: &str,
    #[case] ran_as: &str,
    #[case] all_spellings: bool,
) {
    let tmp = scratch();
    let dir = tmp.path();
    write(
        dir,
        "inventory/hosts.ini",
        &format!("[web]\nweb1\n{listed}"),
    );
    let inv = Inventory::load(&dir.join("inventory").join("hosts.ini")).unwrap();
    let mut store = VarStore::new(&inv, None, &dir.join("play"), Tagged::from(Map::new())).unwrap();
    store.set_host_fact(ran_as, "r", json!({"stdout": "text"}));
    let held = hosts_with_host_values(&mut store, ran_as);
    for spelling in crate::inventory::LOCALHOST_NAMES {
        assert_eq!(
            held.contains(spelling),
            all_spellings,
            "{spelling} after a register under {ran_as}: {held:?}"
        );
    }
    assert!(held.contains(ran_as));
}

/// A fact the controller gathers shows in every spelling that stands for it.
#[test]
fn a_spelling_of_the_controller_follows_its_host() {
    let tmp = scratch();
    let dir = tmp.path();
    write(dir, "inventory/hosts.ini", "[web]\nweb1\nlocalhost\n");
    let inv = Inventory::load(&dir.join("inventory").join("hosts.ini")).unwrap();
    let mut store = VarStore::new(&inv, None, &dir.join("play"), Tagged::from(Map::new())).unwrap();
    assert!(store.hostvars_shared("web1")["::1"].get("marker").is_none());
    store.set_fact("localhost", "marker", json!("set"), None);
    let view = store.hostvars_shared("web1");
    assert_eq!(view["localhost"]["marker"], json!("set"));
    assert_eq!(view["127.0.0.1"]["marker"], json!("set"));
    assert_eq!(view["::1"]["marker"], json!("set"));
}

/// The view `hostvars` reads: one shared map for every host of the inventory, and a completed
/// one for a host the inventory does not carry.
#[test]
fn the_shared_hostvars_view_answers_for_every_host() {
    let tmp = tree();
    let dir = tmp.path();
    let (_, mut store) = store(dir);
    let view = store.hostvars_shared("web1");
    assert_eq!(view["web1"]["tier"], json!("ini"));
    assert!(
        view["web1"].get("hostvars").is_none(),
        "hostvars does not nest"
    );
    assert_eq!(
        view["web1"]["inventory_hostname"],
        json!("web1"),
        "the reference exposes a host's own identity through hostvars"
    );
    assert!(
        Arc::ptr_eq(&view, &store.hostvars_shared("web1")),
        "the inventory's hosts share one map"
    );
    let implicit = store.hostvars_shared("localhost");
    assert!(
        view.contains_key("localhost"),
        "the controller answers in hostvars though it is in no group"
    );
    assert!(
        !store.groups["all"].contains(&"localhost".to_string()),
        "an implicit localhost is in no group"
    );
    assert_eq!(
        implicit["localhost"]["inventory_hostname"],
        json!("localhost")
    );
    assert_eq!(
        implicit["web1"]["tier"],
        json!("ini"),
        "and it still sees the inventory"
    );
}

/// What a template reads for each name: the host's own map, the facts over it, the
/// inventory-wide values over both.
fn effective(layers: &[&Map<String, Value>]) -> Map<String, Value> {
    let mut out = Map::new();
    for layer in layers {
        extend(&mut out, layer);
    }
    out
}

/// A small xorshift, so the cases are the same on every run and a failure names its seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    /// Names shared between layers on purpose: magic ones, restricted ones, the namespace.
    fn name(&mut self) -> String {
        const NAMES: [&str; 14] = [
            "a",
            "b",
            "c",
            "ansible_x",
            "ansible_facts",
            "packages",
            "inventory_hostname",
            "omit",
            "ansible_forks",
            "groups",
            "ansible_play_hosts",
            "play_hosts",
            "ansible_connection",
            "ansible_host",
        ];
        NAMES[self.below(NAMES.len())].to_string()
    }
    fn value(&mut self, depth: u32) -> Value {
        match self.below(if depth == 0 { 3 } else { 5 }) {
            0 => json!(self.below(100)),
            1 => json!(format!("v{}", self.below(100))),
            2 => json!(null),
            3 => Value::from(self.map(depth - 1)),
            _ => json!([self.value(depth - 1), self.value(depth - 1)]),
        }
    }
    fn map(&mut self, depth: u32) -> Map<String, Value> {
        (0..self.below(4))
            .map(|_| (self.name(), self.value(depth)))
            .collect()
    }
    fn hosts(&mut self) -> Vec<String> {
        ["h1", "h2"]
            .into_iter()
            .filter(|_| self.below(2) == 0)
            .map(String::from)
            .collect()
    }
    fn scope(&mut self) -> Scope {
        Scope {
            play_vars: Tagged::from(self.map(2)),
            vars_files: Arc::new(VarsFiles::new(
                &(0..self.below(3))
                    .map(|_| Arc::new(Tagged::from(self.map(2))))
                    .collect::<Vec<_>>(),
            )),
            task_vars: Tagged::from(self.map(2)),
            role_defaults: Tagged::from(self.map(2)),
            role_vars: Tagged::from(self.map(2)),
            role_params: Tagged::from(self.map(2)),
            play_hosts: self.hosts().into(),
            batch_hosts: self.hosts().into(),
            all_play_hosts: vec!["h1".into(), "h2".into()].into(),
        }
    }
    /// A write to the store: a gather, an `include_vars`, a trusted fact or an untrusted one.
    fn write(&mut self, store: &mut VarStore) {
        let host = ["h1", "h2", "localhost"][self.below(3)];
        match self.below(4) {
            0 => {
                store.gather_facts(host, &self.map(2));
            }
            1 => store.set_fact(host, &self.name(), self.value(2), None),
            2 => store.set_included(host, &self.name(), self.value(2), None, false),
            _ => store.set_host_fact(host, &self.name(), self.value(2)),
        }
    }
}

/// The layers `layered_for_host` hands out read, name for name, like the one merged map.
#[test]
fn the_layered_view_reads_like_the_merged_one() {
    let seed = 0x5eed_1a7e_u64;
    let mut rng = Rng(seed);
    for case in 0..500 {
        let inventory = Inventory::parse_ini(
            [
                "[g]\nh1 a=1 ansible_x=inv\nh2 b=2\n",
                "h1\nh2 c=3 packages=inv\n",
            ][case % 2],
        )
        .unwrap();
        let extra = rng.map(1);
        let mut store =
            VarStore::new(&inventory, None, Path::new("."), Tagged::from(extra)).unwrap();
        let scope = rng.scope();
        for round in 0..2 {
            for _ in 0..rng.below(4) {
                rng.write(&mut store);
            }
            for host in ["h1", "h2", "localhost"] {
                let want =
                    effective(&[&store.for_host(host, &scope), &store.shared_values(&scope)]);
                let got = store.layered_for_host(host, &scope);
                let below = got.below.merged_values();
                assert_eq!(
                    effective(&[&below, &got.map, &got.facts, &got.shared]),
                    want,
                    "seed {seed:#x}, case {case}, round {round}, host {host}"
                );
            }
        }
    }
}

/// A host leaving the play or writing a fact rebuilds only its own entries; a host's facts are
/// shared and carry nothing of the inventory.
#[test]
#[expect(clippy::too_many_lines)]
fn a_write_or_a_leaving_host_rebuilds_only_its_own_entries() {
    {
        let inventory = Inventory::parse_ini("h1\nh2\nh3\n").unwrap();
        let mut store =
            VarStore::new(&inventory, None, Path::new("."), Tagged::from(Map::new())).unwrap();
        for host in ["h1", "h2", "h3"] {
            store.gather_facts(
                host,
                json!({"ansible_x": 1, "ansible_y": 2}).as_object().unwrap(),
            );
            store.set_fact(host, "ansible_x", json!("author"), None);
        }
        let all = scope(&["h1", "h2", "h3"]);
        for host in ["h1", "h2", "h3"] {
            assert_eq!(
                store.layered_for_host(host, &all).facts.get("ansible_x"),
                None
            );
        }
        let built = |store: &VarStore| {
            ["h1", "h2", "h3"].map(|h| store.facts_built.get(h).copied().unwrap_or(0))
        };
        assert_eq!(built(&store), [1, 1, 1]);
        // `h2` went unreachable: the lists move, and the two left read on.
        let left = scope(&["h1", "h3"]);
        for host in ["h1", "h3"] {
            let layers = store.layered_for_host(host, &left);
            assert_eq!(layers.facts.get("ansible_y"), Some(&json!(2)));
        }
        assert_eq!(built(&store), [1, 1, 1], "no entry of h1 or h3 built again");
        assert!(
            !store.host_facts.contains_key("h2"),
            "h2's entry left with it"
        );
        assert!(store.host_facts.contains_key("h1") && store.host_facts.contains_key("h3"));
    }
    {
        let hosts: Vec<String> = (0..50).map(|i| format!("h{i:02}")).collect();
        let text = hosts.join("\n");
        let inventory = Inventory::parse_ini(&format!("[web]\n{text}\n[db]\n{text}\n")).unwrap();
        let mut store =
            VarStore::new(&inventory, None, Path::new("."), Tagged::from(Map::new())).unwrap();
        let names: Vec<&str> = hosts.iter().map(String::as_str).collect();
        let play = scope(&names);
        let facts = json!({"ansible_x": 1, "ansible_y": 2});
        for host in &names {
            store.gather_facts(host, facts.as_object().unwrap());
        }
        store.set_fact("h01", "ansible_x", json!("author"), None);
        let plain = store.layered_for_host("h00", &play);
        assert!(
            Arc::ptr_eq(&plain.facts, &store.gathered["h00"]),
            "shared, not copied"
        );
        let outranked = store.layered_for_host("h01", &play);
        for layers in [&plain, &outranked] {
            assert!(
                layers
                    .facts
                    .keys()
                    .all(|k| store.gathered["h01"].contains_key(k)),
                "facts only: {:?}",
                layers.facts.keys().collect::<Vec<_>>()
            );
        }
        assert_eq!(outranked.facts.len(), store.gathered["h01"].len() - 1);
        assert_eq!(
            store.host_facts.len(),
            1,
            "one entry, for the host with an outranked fact"
        );
    }
    {
        let inventory = Inventory::parse_ini("h1\nh2\n").unwrap();
        let mut store =
            VarStore::new(&inventory, None, Path::new("."), Tagged::from(Map::new())).unwrap();
        let built = |store: &VarStore, host: &str| store.views_built.get(host).copied();
        let first = store.hostvars_shared("h1");
        assert_eq!(
            (built(&store, "h1"), built(&store, "h2")),
            (Some(1), Some(1))
        );
        assert!(!first["h2"].is_built(), "an entry nobody read is not built");

        store.set_host_fact("h1", "r", json!({"rc": 0}));
        let second = store.hostvars_shared("h2");
        assert_eq!(second["h1"]["r"], json!({"rc": 0}), "the write is seen");
        assert_eq!(
            (built(&store, "h1"), built(&store, "h2")),
            (Some(2), Some(1))
        );
        assert!(
            first["h1"].get("r").is_none(),
            "a held map keeps what it saw"
        );

        store.gather_facts("h2", json!({"ansible_x": 1}).as_object().unwrap());
        store.set_fact("h2", "y", json!(2), None);
        let third = store.hostvars_shared("h1");
        assert_eq!(third["h2"]["ansible_x"], json!(1));
        assert_eq!(third["h2"]["y"], json!(2));
        assert_eq!(
            (built(&store, "h1"), built(&store, "h2")),
            (Some(2), Some(2))
        );
        assert!(
            second["h2"].get("y").is_none(),
            "a held map keeps what it saw"
        );

        let fourth = store.hostvars_shared("h2");
        assert!(
            Arc::ptr_eq(&third, &fourth),
            "nothing written, nothing rebuilt"
        );
    }
}

/// Every layer keeps its trust through the layered view: gathered and untrusted names stay text.
#[test]
fn every_layer_keeps_its_trust_through_the_layered_view() {
    let tmp = scratch();
    let hosts = write(tmp.path(), "hosts.ini", "h1 i=\"{{ 1 + 1 }}\"\n");
    let inventory = Inventory::load(&hosts).unwrap();
    let payload = json!("{{ 1 + 1 }}");
    let one = |name: &str| written(&json!({name: payload}));
    let mut store = VarStore::new(&inventory, None, Path::new("."), one("e")).unwrap();
    store.gather_facts(
        "h1",
        json!({"g": "{{ 1 + 1 }}", "gp": "{{ 1 + 1 }}", "groups": "{{ 1 + 1 }}"})
            .as_object()
            .unwrap(),
    );
    store.set_fact("h1", "sf", payload.clone(), written_tree(&payload));
    store.set_host_fact("h1", "su", payload.clone());
    let mut play_vars = one("p");
    crate::testing::put_written(&mut play_vars, "gp", json!("author"));
    crate::testing::put_written(&mut play_vars, "built", json!("{{ g }}"));
    let scope = Scope {
        play_vars,
        vars_files: Arc::new(VarsFiles::new(&[Arc::new(one("f"))])),
        task_vars: one("t"),
        role_defaults: one("d"),
        role_vars: one("rv"),
        role_params: one("rp"),
        ..scope(&["h1"])
    };
    let templar = Templar::new(PathBuf::from("."));
    let hostvars = store.hostvars_shared("h1");
    let layers = store.layered_for_host("h1", &scope);
    let vars = Vars {
        map: &layers.map,
        arc: None,
        tags: Some(layers.map.tags()),
        hostvars: Some(&hostvars),
        shared: Some(&layers.shared),
        data_lists: Some(&layers.data_lists),
        facts: Some(&layers.facts),
        base: Some(&layers.below),
        converted: None,
    };
    let resolved = templar.resolve_vars(vars);
    let names = [
        "d", "i", "g", "gp", "p", "f", "rv", "t", "sf", "su", "rp", "e", "built", "groups",
    ];
    let answers: Vec<_> = names
        .iter()
        .map(|name| {
            let read = Vars {
                map: &resolved,
                tags: Some(resolved.tags()),
                ..vars
            };
            templar.render(&format!("{{{{ {name} }}}}"), read).unwrap()
        })
        .collect();
    let below = |name: &str| {
        let tree = layers.below.tree(name);
        !resolved.contains_key(name) && tree.is_some_and(|t| crate::tags::is_from_host(t.own()))
    };
    let soiled =
        |name: &str| resolved.is_from_host(name) || below(name) || layers.facts.contains_key(name);
    let inventory_wide = &layers.shared;
    let two = json!(2);
    assert_eq!(
        answers,
        [
            &two,
            &two,
            &payload,
            &json!("author"),
            &two,
            &two,
            &two,
            &two,
            &two,
            &payload,
            &two,
            &two,
            &payload,
            &inventory_wide["groups"]
        ]
        .map(Clone::clone)
    );
    assert_eq!(answers[13], json!({"all": ["h1"], "ungrouped": ["h1"]}));
    for name in ["g", "su", "built"] {
        assert!(soiled(name), "{name} is data");
    }
    assert!(!soiled("gp"), "the author's value over a fact is not");
}

/// A gathered fact reaches a template lookup, with the same text as through the merged map.
#[test]
fn a_gathered_fact_reaches_a_template_lookup() {
    let tmp = scratch();
    let dir = tmp.path();
    write(dir, "t.j2", "{{ ansible_x }} {{ template_path }}");
    let inventory = Inventory::parse_ini("h1\n").unwrap();
    let mut store = VarStore::new(&inventory, None, dir, Tagged::from(Map::new())).unwrap();
    store.gather_facts(
        "h1",
        json!({"ansible_x": "hello", "template_path": "/from/a/host"})
            .as_object()
            .unwrap(),
    );
    let play = scope(&["h1"]);
    let templar = Templar::new(dir.to_path_buf());
    let layers = store.layered_for_host("h1", &play);
    let merged = Tagged::from(store.for_host("h1", &play));
    let inventory_wide = store.shared_values(&play);
    let render = |map: &Tagged, facts: &Arc<ReadMap>| {
        let vars = Vars {
            shared: Some(&inventory_wide),
            facts: Some(facts),
            ..Vars::from(map)
        };
        templar
            .render("{{ lookup('template', 't.j2') }}", vars)
            .unwrap()
    };
    let got = render(&layers.map, &layers.facts);
    assert_eq!(got, render(&merged, &Arc::default()));
    assert_eq!(got, json!("hello t.j2"));
}

/// A short hostname drops the domain; a host sharing a group's name still gets its variables.
#[test]
fn a_short_hostname_drops_the_domain_and_a_homonym_keeps_its_variables() {
    {
        let inv = Inventory::parse_ini("web1.example.com\n").unwrap();
        let mut store =
            VarStore::new(&inv, None, Path::new("."), Tagged::from(Map::new())).unwrap();
        let v = store.for_host("web1.example.com", &scope(&["web1.example.com"]));
        assert_eq!(v["inventory_hostname_short"], json!("web1"));
    }
    {
        // Ansible warns "Found both group and host with same name" and runs the host.
        let inv = Inventory::parse_ini("[web]\ndb x=1\n[db]\n[web:vars]\nfrom=group\n").unwrap();
        let mut store =
            VarStore::new(&inv, None, Path::new("."), Tagged::from(Map::new())).unwrap();
        let v = store.for_host("db", &scope(&["db"]));
        assert_eq!(v["inventory_hostname"], json!("db"));
        assert_eq!(v["x"], json!(1));
        assert_eq!(v["from"], json!("group"));
    }
}

/// A `-e key=value` template keeps the backslashes of its literals as written, as a YAML one
/// does: measured on ansible-core 2.19.12, `-e 'e={{ "a\\nb" | length }}'` renders 4.
#[test]
fn a_key_value_extra_var_keeps_its_template_escapes() {
    let tmp = tree();
    let parsed =
        parse_extra_vars(&[r#"e='{{ "a\\nb" | length }}'"#.to_string()], tmp.path()).unwrap();
    assert_eq!(parsed["e"], json!(r#"{{ "a\\nb" | length }}"#));
}

/// Extra vars take key=value, JSON and files; a broken vars file names itself, a comment-only
/// one is empty and a scalar is refused.
#[test]
fn extra_vars_and_vars_files_are_read_or_refused_by_name() {
    {
        let tmp = tree();
        let dir = tmp.path();
        write(dir, "extra.yml", "from_file: 1\nlayer: file\n");
        let parsed = parse_extra_vars(
            &[
                "a=1 b=two".to_string(),
                r#"{"c": [1]}"#.to_string(),
                "@extra.yml".to_string(),
            ],
            dir,
        )
        .unwrap();
        assert_eq!(parsed["a"], json!("1"), "key=value extra vars are strings");
        assert_eq!(parsed["b"], json!("two"));
        assert_eq!(parsed["c"], json!([1]));
        assert_eq!(parsed["from_file"], json!(1));
        assert_eq!(parsed["layer"], json!("file"));
    }
    {
        let tmp = tree();
        let dir = tmp.path();
        write(dir, "play/group_vars/all", "a: [1,\n");
        let inv = Inventory::load(&dir.join("inventory").join("hosts.ini")).unwrap();
        let err = VarStore::new(
            &inv,
            Some(&dir.join("inventory").join("hosts.ini")),
            &dir.join("play"),
            Tagged::from(Map::new()),
        )
        .unwrap_err();
        let named = Path::new("group_vars").join("all").display().to_string();
        assert!(format!("{err:#}").contains(&named), "{err:#}");
    }
    {
        let tmp = scratch();
        let dir = tmp.path();
        for text in [
            "---\n# Empty file\n",
            "---\n# This space intentionally left blank.\n",
        ] {
            let file = dir.join("main.yml");
            std::fs::write(&file, text).unwrap();
            assert_eq!(
                load_vars_file(&file).unwrap(),
                Tagged::from(Map::new()),
                "{text:?}"
            );
        }
        for text in ["42\n", "\"x\"\n", "---\n''\n"] {
            let file = dir.join("main.yml");
            std::fs::write(&file, text).unwrap();
            let err = load_vars_file(&file).unwrap_err();
            assert!(
                format!("{err:#}").contains("a variables file must contain a mapping"),
                "{text:?}: {err:#}"
            );
        }
    }
}

/// `clear_gathered` empties what a module gathered and leaves a `set_fact`; a refreshed
/// inventory shows its new host in `groups` at once.
#[test]
fn clearing_facts_keeps_set_facts_and_a_refresh_shows_the_new_host() {
    let tmp = scratch();
    let inv = Inventory::parse_ini(
        "[g]
h1
",
    )
    .unwrap();
    let mut store = VarStore::new(&inv, None, tmp.path(), Tagged::from(Map::new())).unwrap();
    let gathered = json!({"ansible_os_family": "Debian"});
    store.gather_facts("h1", gathered.as_object().unwrap());
    store.set_fact("h1", "mine", json!(1), None);
    let at = scope(&["h1"]);
    let before = store.for_host("h1", &at);
    assert_eq!(before["ansible_os_family"], "Debian");
    store.clear_gathered(&["h1".to_string()]);
    let after = store.for_host("h1", &at);
    assert!(!after.contains_key("ansible_os_family"), "{after:?}");
    assert_eq!(after["ansible_facts"], json!({}), "{after:?}");
    assert_eq!(after["mine"], 1);

    assert_eq!(store.shared_values(&at)["groups"]["g"], json!(["h1"]));
    store.refresh_inventory(
        &Inventory::parse_ini(
            "[g]
h1
h2
",
        )
        .unwrap(),
    );
    assert_eq!(store.shared_values(&at)["groups"]["g"], json!(["h1", "h2"]));
    assert!(store.hostvars_shared("h1").contains_key("h2"));
}

/// A refresh reads the sources anew but keeps the hosts and groups `add_host` made.
#[test]
fn a_refresh_keeps_the_added_hosts() {
    let tmp = scratch();
    let inv = Inventory::parse_ini(
        "[g]
h1
",
    )
    .unwrap();
    let mut store = VarStore::new(&inv, None, tmp.path(), Tagged::from(Map::new())).unwrap();
    store.add_host("dyn", &["g_dyn".to_string()], &Map::new());
    let fresh = Inventory::parse_ini(
        "[g]
h2
",
    )
    .unwrap();
    let kept = store.refresh_inventory(&fresh);
    let groups = kept.groups();
    assert_eq!(groups["g"], ["h2"]);
    assert_eq!(groups["g_dyn"], ["dyn"]);
    assert!(store.take_inventory_changes().is_none());
}

/// A host and a group added mid-run show in `groups` and `hostvars` at once, an existing
/// host keeps its groups and gains the new ones, and the grown inventory is taken once.
#[test]
fn added_hosts_and_groups_are_visible_at_once_and_handed_over_once() {
    let tmp = scratch();
    let inv = Inventory::parse_ini(
        "[g]
h1
",
    )
    .unwrap();
    let mut store = VarStore::new(&inv, None, tmp.path(), Tagged::from(Map::new())).unwrap();
    let at = scope(&["h1"]);
    assert!(store.hostvars_shared("h1").contains_key("h1"));
    assert_eq!(store.shared_values(&at)["groups"]["g"], json!(["h1"]));

    let vars = json!({"foo": "bar"});
    store.add_host("n1", &["g1".into(), "g2".into()], vars.as_object().unwrap());
    store.add_host(
        "n1",
        &["g3".into()],
        json!({"foo": "baz"}).as_object().unwrap(),
    );
    let groups = store.shared_values(&at)["groups"].clone();
    assert_eq!(groups["g1"], json!(["n1"]));
    // A new host is a member of `all` itself, listed before the members of its groups.
    assert_eq!(groups["all"], json!(["n1", "h1"]));
    let view = store.hostvars_shared("h1");
    assert_eq!(view["n1"]["foo"], "baz");
    assert_eq!(groups["g3"], json!(["n1"]));

    store.add_to_group("h1", "web", &["roles".into()]);
    let groups = store.shared_values(&at)["groups"].clone();
    assert_eq!(groups["web"], json!(["h1"]));
    assert_eq!(
        groups["roles"],
        json!(["h1"]),
        "a parent holds its children's hosts"
    );

    let grown = store.take_inventory_changes().expect("the inventory grew");
    assert_eq!(grown.groups()["all"], ["n1", "h1"]);
    assert!(store.take_inventory_changes().is_none());
}

/// A value built from a fact that holds a template stays text: it is never rendered again.
#[test]
fn an_add_host_value_that_holds_a_template_is_data() {
    let tmp = scratch();
    let inv = Inventory::parse_ini(
        "[g]
h1
",
    )
    .unwrap();
    let mut store = VarStore::new(&inv, None, tmp.path(), Tagged::from(Map::new())).unwrap();
    let vars =
        json!({"note": "{{ lookup('pipe','id') }}", "plain": "x", "ansible_host": "10.0.0.9"});
    store.add_host("n1", &[], vars.as_object().unwrap());
    let seen = store.for_host("n1", &scope(&["n1"]));
    assert_eq!(seen["note"], "{{ lookup('pipe','id') }}");
    assert_eq!(seen["plain"], "x");
    assert_eq!(seen["ansible_host"], "10.0.0.9");
    let read = from_host_names(&mut store, "n1", &scope(&["n1"]));
    assert!(read.contains("note") && !read.contains("plain"));
}

const EVIL: &str = "{{ lookup('pipe','id') }}";
const BLOCK: &str = "a{% if x %}b{% endif %}";
const NOTE: &str = "{# note #}";

/// One `add_host` and one read of it.
struct NameRow {
    /// The host `add_host` added, and the groups it joined.
    name: &'static str,
    groups: &'static [&'static str],
    /// The host whose template reads, the hosts of its batch and of its whole play.
    reader: &'static str,
    batch: &'static [&'static str],
    whole: &'static [&'static str],
    /// The lists that taint the read, and whether `hostvars[name]` does.
    tainted: &'static [&'static str],
    host_is_data: bool,
}

const fn name_row(
    name: &'static str,
    groups: &'static [&'static str],
    reader: &'static str,
    play: &'static [&'static str],
    tainted: &'static [&'static str],
    host_is_data: bool,
) -> NameRow {
    NameRow {
        name,
        groups,
        reader,
        batch: play,
        whole: play,
        tainted,
        host_is_data,
    }
}

const EVERY_LIST: &[&str] = &[
    "ansible_play_batch",
    "ansible_play_hosts",
    "ansible_play_hosts_all",
    "groups",
    crate::template::HOSTVARS_KEYS,
    "inventory_hostname",
    "inventory_hostname_short",
    "play_hosts",
];

const EVERY_LIST_AND_GROUP_NAMES: &[&str] = &[
    "ansible_play_batch",
    "ansible_play_hosts",
    "ansible_play_hosts_all",
    "group_names",
    "groups",
    crate::template::HOSTVARS_KEYS,
    "inventory_hostname",
    "inventory_hostname_short",
    "play_hosts",
];

const NAME_ROWS: &[NameRow] = &[
    name_row("web1", &["web"], "web1", &["web1"], &[], false),
    name_row(
        "a{b}",
        &["x}{y"],
        "a{b}",
        &["a{b}"],
        EVERY_LIST_AND_GROUP_NAMES,
        true,
    ),
    name_row(
        "nh",
        &[EVIL],
        "nh",
        &["nh"],
        &["group_names", "groups"],
        false,
    ),
    name_row("nh", &[EVIL], "h1", &["h1"], &["groups"], false),
    name_row(
        "nh",
        &[NOTE],
        "nh",
        &["nh"],
        &["group_names", "groups"],
        false,
    ),
    name_row(EVIL, &[], EVIL, &[EVIL], EVERY_LIST, true),
    // The added host joins `ansible_play_hosts_all` of the play that runs.
    name_row(
        EVIL,
        &[],
        "h1",
        &["h1"],
        &[
            "ansible_play_hosts_all",
            "groups",
            crate::template::HOSTVARS_KEYS,
        ],
        true,
    ),
    NameRow {
        whole: &["h1", BLOCK],
        ..name_row(
            BLOCK,
            &[],
            "h1",
            &["h1"],
            &[
                "ansible_play_hosts_all",
                "groups",
                crate::template::HOSTVARS_KEYS,
            ],
            true,
        )
    },
];

/// An `add_host` name that still holds a template taints each read of a list that carries it,
/// and a read of nothing it is in stays clean.
#[test]
fn an_add_host_name_that_holds_a_template_is_data_wherever_it_is_read() {
    const LISTS: [&str; 9] = [
        "ansible_play_batch",
        "ansible_play_hosts",
        "ansible_play_hosts_all",
        "group_names",
        "groups",
        crate::template::HOSTVARS_KEYS,
        "inventory_hostname",
        "inventory_hostname_short",
        "play_hosts",
    ];
    for row in NAME_ROWS {
        let tmp = scratch();
        let inv = Inventory::parse_ini("[g]\nh1\n").unwrap();
        let mut store = VarStore::new(&inv, None, tmp.path(), Tagged::from(Map::new())).unwrap();
        let strings = |v: &[&str]| v.iter().map(ToString::to_string).collect::<Vec<_>>();
        store.add_host(row.name, &strings(row.groups), &Map::new());
        let at = Scope {
            play_hosts: strings(row.batch).into(),
            batch_hosts: strings(row.batch).into(),
            all_play_hosts: strings(row.whole).into(),
            ..Scope::default()
        };
        let data = from_host_names(&mut store, row.reader, &at);
        let got: Vec<&str> = LISTS.into_iter().filter(|n| data.contains(*n)).collect();
        assert_eq!(
            got, row.tainted,
            "{:?} added with {:?}, read by {:?}",
            row.name, row.groups, row.reader
        );
        assert_eq!(
            crate::testing::host_name_is_data(&mut store, row.name),
            row.host_is_data,
            "{:?} as a host that holds a template",
            row.name
        );
    }
}

/// `group_by` names a group from a registered result the way `add_host` does: the group, and
/// each parent, is data when it holds a template, and a read of the lists that carry it taints.
#[test]
fn a_group_by_name_that_holds_a_template_is_data_wherever_it_is_read() {
    let evil = "{{ lookup('pipe','id') }}";
    for (group, parents) in [(evil, vec![]), ("kind", vec![evil]), ("kind", vec!["a"])] {
        let tmp = scratch();
        let inv = Inventory::parse_ini("[g]\nh1\n").unwrap();
        let mut store = VarStore::new(&inv, None, tmp.path(), Tagged::from(Map::new())).unwrap();
        let parents: Vec<String> = parents.iter().map(ToString::to_string).collect();
        store.add_to_group("h1", group, &parents);
        let data = from_host_names(&mut store, "h1", &scope(&["h1"]));
        let holds = group == evil || parents.iter().any(|p| p == evil);
        assert_eq!(
            data.contains("groups"),
            holds,
            "groups after {group:?} under {parents:?}"
        );
        // A group is not among `hostvars`' keys: a nested template of a host still renders.
        assert!(
            !data.contains(crate::template::HOSTVARS_KEYS),
            "hostvars after {group:?}"
        );
        if group == evil {
            assert!(data.contains("group_names"), "group_names after {group:?}");
        }
    }
}

/// A host or group name that holds `{` is data wherever the inventory came from: the one the run
/// starts with, and the one `meta: refresh_inventory` reads again.
#[test]
fn an_inventory_name_that_holds_template_syntax_is_data() {
    const EVIL: &str = "{{ lookup('pipe','id') }}";
    // What a read of `h1` finds data: `groups`, `group_names`, `hostvars`' keys, and whether
    // `hostvars['{{x}}']` is.
    type Data = (bool, bool, bool, bool);
    let reads = |store: &mut VarStore| -> Data {
        let data = from_host_names(store, "h1", &scope(&["h1"]));
        (
            data.contains("groups"),
            data.contains("group_names"),
            data.contains(crate::template::HOSTVARS_KEYS),
            crate::testing::host_name_is_data(store, "{{x}}"),
        )
    };
    let rows: [(&str, &str, &str, Data); 4] = [
        ("group", "h1", EVIL, (true, true, false, false)),
        ("brace", "h1", "a{b", (true, true, false, false)),
        ("host", "{{x}}", "g", (true, false, true, true)),
        ("clean", "h2", "g", (false, false, false, false)),
    ];
    for (what, host, group, expected) in rows {
        let tmp = scratch();
        let mut inv = Inventory::parse_ini("[g]\nh1\n").unwrap();
        inv.add_member(host, group);
        let mut store = VarStore::new(&inv, None, tmp.path(), Tagged::from(Map::new())).unwrap();
        assert_eq!(reads(&mut store), expected, "{what}: on load");
        let clean = Inventory::parse_ini("[g]\nh1\n").unwrap();
        let mut store = VarStore::new(&clean, None, tmp.path(), Tagged::from(Map::new())).unwrap();
        assert_eq!(
            reads(&mut store),
            (false, false, false, false),
            "{what}: before"
        );
        store.refresh_inventory(&inv);
        assert_eq!(reads(&mut store), expected, "{what}: after a refresh");
    }
}

/// A vaulted vars file is read with the run's secrets; one it cannot read is named.
#[test]
fn a_vaulted_vars_file_is_decrypted_or_refused_by_name() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("v.yml");
    let sealed = crate::vault::encrypt(
        b"a: '{{ b }}'
n: 5
",
        b"pw",
        Some("dev"),
    )
    .unwrap();
    std::fs::write(&file, sealed).unwrap();
    crate::vault::install(crate::vault::Secrets::new(vec![b"pw".to_vec()]));
    assert_eq!(
        load_vars_file(&file).unwrap().into_values(),
        json!({"a": "{{ b }}", "n": 5})
            .as_object()
            .cloned()
            .unwrap()
    );
    crate::vault::install(crate::vault::Secrets::new(vec![b"nope".to_vec()]));
    let err = load_vars_file(&file).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!(
            "Invalid vars_files file '{}': Decryption failed (no vault secrets were found that could decrypt).",
            file.display()
        )
    );
    assert!(err.is::<VaultFile>());
}

/// The implicit `localhost` gets the controller's interpreter, at the layer of its implicit
/// connection; a named host or nothing resolved leaves it unset.
#[rstest::rstest]
#[case::implicit(Some("/ctl/python3"), "", &[], false, Some("/ctl/python3"))]
#[case::nothing_resolves(None, "", &[], false, None)]
#[case::named_in_the_inventory(Some("/ctl/python3"), "localhost\n", &[], false, None)]
#[case::host_vars_file(Some("/ctl/python3"), "", &[("host_vars/localhost.yml", "ansible_python_interpreter: /hv/python\n")], false, Some("/hv/python"))]
#[case::play_vars(Some("/ctl/python3"), "", &[], true, Some("/play/python"))]
#[case::group_vars_all_loses(Some("/ctl/python3"), "", &[("group_vars/all.yml", "ansible_python_interpreter: /gv/python
")], false, Some("/ctl/python3"))]
fn the_implicit_localhost_runs_under_the_controller_python(
    #[case] controller: Option<&str>,
    #[case] hosts: &str,
    #[case] files: &[(&str, &str)],
    #[case] play_var: bool,
    #[case] expected: Option<&str>,
) {
    let tmp = scratch();
    let dir = tmp.path();
    write(dir, "inventory/hosts.ini", &format!("[web]\nweb1\n{hosts}"));
    for (rel, text) in files {
        write(dir, &format!("inventory/{rel}"), text);
    }
    let inv = Inventory::load(&dir.join("inventory").join("hosts.ini")).unwrap();
    let mut store = VarStore::new(
        &inv,
        Some(&dir.join("inventory").join("hosts.ini")),
        &dir.join("play"),
        Tagged::from(Map::new()),
    )
    .unwrap();
    crate::runtime::resolve::set_test_python(controller);
    let mut sc = scope(&["localhost"]);
    if play_var {
        sc.play_vars = Tagged::from(
            json!({"ansible_python_interpreter": "/play/python"})
                .as_object()
                .unwrap()
                .clone(),
        );
    }
    let got = store
        .for_host("localhost", &sc)
        .get("ansible_python_interpreter")
        .and_then(Value::as_str)
        .map(str::to_owned);
    assert_eq!(got.as_deref(), expected);
}

/// `-e` beats the controller's interpreter too.
#[test]
fn an_extra_var_beats_the_controller_python_of_the_implicit_localhost() {
    let tmp = tree();
    let dir = tmp.path();
    let inv = Inventory::load(&dir.join("inventory").join("hosts.ini")).unwrap();
    let extra = json!({"ansible_python_interpreter": "/e/python"})
        .as_object()
        .unwrap()
        .clone();
    let mut store = VarStore::new(
        &inv,
        Some(&dir.join("inventory").join("hosts.ini")),
        &dir.join("play"),
        Tagged::from(extra),
    )
    .unwrap();
    crate::runtime::resolve::set_test_python(Some("/ctl/python3"));
    let v = store.for_host("localhost", &scope(&["localhost"]));
    assert_eq!(v["ansible_python_interpreter"], json!("/e/python"));
}

/// A role default sits below the inventory layer, so the implicit value beats it.
#[test]
fn a_role_default_loses_to_the_controller_python_of_the_implicit_localhost() {
    let tmp = tree();
    let dir = tmp.path();
    let (_, mut store) = store(dir);
    crate::runtime::resolve::set_test_python(Some("/ctl/python3"));
    let mut sc = scope(&["localhost"]);
    sc.role_defaults = Tagged::from(
        json!({"ansible_python_interpreter": "/role/python"})
            .as_object()
            .unwrap()
            .clone(),
    );
    let v = store.for_host("localhost", &sc);
    assert_eq!(v["ansible_python_interpreter"], json!("/ctl/python3"));
}

/// A host's entry is trusted when every template it holds is, and a mark needs a value to mark.
#[test]
fn a_host_entry_is_trusted_only_when_each_of_its_templates_is() {
    let body = json!({"a": "{{ x }}", "b": ["{{ y }}"], "c": 1});
    assert!(HostEntry::from(written(&body)).all_templates_trusted());
    assert!(!HostEntry::untagged(body).all_templates_trusted());
    assert!(HostEntry::untagged(json!({"a": ["plain"]})).all_templates_trusted());
    let mut vars = written(&json!({"a": "{{ x }}", "b": "{{ y }}"}));
    vars.mark_from_host("a");
    vars.mark_from_host("absent");
    assert!(vars.is_from_host("a") && !vars.is_from_host("b"));
    assert!(!vars.contains_key("absent") && !vars.is_from_host("absent"));
}

/// The variables the items of a loop share leave the templates in the map, keep the text of a
/// managed host as data, and still answer every read the whole map did.
#[test]
fn the_variables_items_share_keep_templates_apart_and_stay_readable() {
    let mut vars = HostVars::default();
    vars.map.insert("plain".into(), json!(1), None);
    crate::testing::put_written(&mut vars.map, "built", json!("{{ item }}"));
    vars.map
        .insert_from_host("printed".into(), json!("{{ 7 * 6 }}"));
    let mut vars = vars.shared_by_items();
    assert!(vars.map.contains_key("built") && vars.map.len() == 1);
    assert_eq!(vars.get("plain"), Some(&json!(1)));
    assert_eq!(vars.get("printed"), Some(&json!("{{ 7 * 6 }}")));
    assert!(vars.is_from_host("printed"));
    assert_eq!(vars.own_variables().len(), 3);
    // A write lands over the shared value and leaves the share alone.
    vars.insert("plain".into(), json!(2));
    assert_eq!(vars.get("plain"), Some(&json!(2)));
    assert_eq!(vars.base.get("plain"), Some(&json!(1)));
    let templar = Templar::new(std::env::temp_dir());
    assert_eq!(
        templar.render("{{ plain }}-{{ printed }}", &vars).unwrap(),
        json!("2-{{ 7 * 6 }}")
    );
    // A template left in the map that reads the host's text from the share renders it as data
    // once the item is bound, and is data itself from then on.
    vars.insert("item".into(), json!("a"));
    let echo = json!("{{ printed }}-{{ item }}");
    let tree = written_tree(&echo);
    vars.insert_tagged("echo".into(), echo, tree);
    vars.map = templar.resolve_vars(&vars);
    assert_eq!(vars.map["built"], json!("a"));
    assert!(vars.is_from_host("echo") && !vars.is_from_host("built"));
    assert_eq!(
        templar.render("{{ echo }}", &vars).unwrap(),
        json!("{{ 7 * 6 }}-a")
    );
}

/// What a directory read gives, in order: the files and the variables. The tree holds mixed-case
/// names, hidden entries, `sub` and `sub-b`, a nested directory and a text file.
#[rstest::rstest]
#[case::directories_by_path_then_files_by_name(0.0, None, &[], &["yaml", "yml", "json"], true,
    &["A.yml", "a.yaml", "b.json", ".hid/h.yml", "sub/s.yml", "sub-b/x.yml", "sub/deep/d.yml"][..])]
#[case::depth_one_is_the_directory_itself(1.0, None, &[], &["yaml", "yml", "json"], true,
    &["A.yml", "a.yaml", "b.json"][..])]
#[case::depth_two(2.0, None, &[], &["yaml", "yml", "json"], true,
    &["A.yml", "a.yaml", "b.json", ".hid/h.yml", "sub/s.yml", "sub-b/x.yml"][..])]
#[case::a_negative_depth_reads_nothing(-1.0, None, &[], &["yaml", "yml", "json"], true, &[][..])]
#[case::a_fractional_depth_is_compared_as_it_is(1.5, None, &[], &["yaml", "yml", "json"], true,
    &["A.yml", "a.yaml", "b.json"][..])]
#[case::files_matching_searches_the_name(0.0, Some("^[ab]"), &[], &["yaml", "yml", "json"], true,
    &["a.yaml", "b.json"][..])]
#[case::files_matching_does_not_see_the_path(0.0, Some("sub"), &[], &["yaml", "yml", "json"], true, &[][..])]
#[case::ignore_files_is_anchored_at_the_end(0.0, None, &["a", r".*\.json"], &["yaml", "yml", "json"], true,
    &["A.yml", "a.yaml", ".hid/h.yml", "sub/s.yml", "sub-b/x.yml", "sub/deep/d.yml"][..])]
#[case::extensions_replace_the_default(0.0, None, &[], &["yml"], true,
    &["A.yml", ".hid/h.yml", "sub/s.yml", "sub-b/x.yml", "sub/deep/d.yml"][..])]
#[case::extensions_are_compared_with_their_case(0.0, None, &[], &["YML"], true, &[][..])]
#[case::an_extension_written_with_its_dot_matches_nothing(0.0, None, &[], &[".yml"], true, &[][..])]
fn a_directory_is_read_in_the_references_order(
    #[case] depth: f64,
    #[case] matching: Option<&str>,
    #[case] ignore: &[&str],
    #[case] extensions: &[&str],
    #[case] ignore_unknown: bool,
    #[case] expected: &[&str],
) {
    let tmp = scratch();
    for (rel, text) in [
        ("A.yml", "a_upper: 1\n"),
        ("a.yaml", "a_lower: 1\n"),
        ("b.json", "{\"b\": 1}\n"),
        ("notes.txt", "free text\n"),
        (".hid/h.yml", "h: 1\n"),
        ("sub/s.yml", "s: 1\n"),
        ("sub/deep/d.yml", "d: 1\n"),
        ("sub-b/x.yml", "x: 1\n"),
    ] {
        write(tmp.path(), rel, text);
    }
    let scan = Scan::new(
        matching,
        extensions.iter().map(|e| json!(e)).collect(),
        ignore_unknown,
    )
    .unwrap()
    .ignoring(ignore.iter().map(ToString::to_string).collect())
    .with_depth(depth);
    let top = tmp.path().to_str().unwrap();
    let read = include_dir(top, &scan).ok().expect("the directory reads");
    let shown: Vec<String> = read
        .files
        .iter()
        .map(|f| f.strip_prefix(&format!("{top}/")).unwrap().to_string())
        .collect();
    assert_eq!(shown, expected);
    assert_eq!(read.facts.len(), expected.len());
    assert!(!read.encrypted);
}

/// A later file replaces the keys of an earlier one whole, and a file with nothing in it adds
/// nothing and is still listed.
#[test]
fn a_later_file_replaces_whole_values() {
    let tmp = scratch();
    write(tmp.path(), "1.yml", "k: {a: 1}\nlist: [1]\nonly: 1\n");
    write(tmp.path(), "2.yml", "k: {b: 2}\nlist: [2]\n");
    write(tmp.path(), "3.yml", "# nothing\n");
    let scan = Scan::new(None, ["yml"].map(|e| json!(e)).to_vec(), false).unwrap();
    let read = include_dir(tmp.path().to_str().unwrap(), &scan)
        .ok()
        .expect("the directory reads");
    assert_eq!(
        Value::from(read.facts),
        json!({"k": {"b": 2}, "list": [2], "only": 1})
    );
    assert_eq!(read.files.len(), 3);
}

/// What goes wrong in a directory, as the reference words it: a returned failure keeps the
/// variables read before it, a raised one leaves no result.
#[rstest::rstest]
#[case::extension_without_the_skip(&["a.yml", "sub/b.yml", "sub/c.txt"], "sub/c.txt does not have a valid extension: yaml, yml, json", &["a.yml", "sub/b.yml"], json!({"a": 1}))]
#[case::not_a_mapping(&["a.yml", "sub/list.yml"], "sub/list.yml must be stored as a dictionary/hash", &["a.yml"], json!({"a": 1}))]
#[case::a_scalar_is_not_a_mapping(&["scalar.yml"], "scalar.yml must be stored as a dictionary/hash", &[], json!({}))]
fn a_directory_that_cannot_be_read_says_why(
    #[case] names: &[&str],
    #[case] message: &str,
    #[case] files: &[&str],
    #[case] facts: Value,
) {
    let tmp = scratch();
    for name in names {
        let text = match *name {
            n if n.ends_with("list.yml") => "- 1\n",
            n if n.ends_with("scalar.yml") => "42\n",
            n if n.ends_with(".txt") => "text\n",
            n if n.ends_with("b.yml") => "b: 1\n",
            _ => "a: 1\n",
        };
        write(tmp.path(), name, text);
    }
    let top = tmp.path().to_str().unwrap();
    let scan = Scan::new(
        None,
        ["yaml", "yml", "json"].map(|e| json!(e)).to_vec(),
        false,
    )
    .unwrap();
    let Err(Failure::Returned {
        message: got,
        facts: kept,
        files: read,
        ..
    }) = include_dir(top, &scan)
    else {
        panic!("the module answers this failure");
    };
    let (file, rest) = message.split_once(' ').expect("a file, then the sentence");
    let file = crate::playbook::python_repr(&json!(format!("{top}/{file}")));
    assert_eq!(got, format!("{file} {rest}"));
    assert_eq!(Value::from(kept), facts);
    let want: Vec<String> = files.iter().map(|f| format!("{top}/{f}")).collect();
    assert_eq!(read, want);
}

/// Python's sentence for a pattern its `re` module refuses, with the position it counts.
#[rstest::rstest]
#[case("(", Some("missing ), unterminated subpattern at position 0"))]
#[case("a(b(c)", Some("missing ), unterminated subpattern at position 1"))]
#[case("ab)", Some("unbalanced parenthesis at position 2"))]
#[case("x[ab", Some("unterminated character set at position 1"))]
#[case("[]a", Some("unterminated character set at position 0"))]
#[case("*a", Some("nothing to repeat at position 0"))]
#[case("a|+", Some("nothing to repeat at position 2"))]
#[case("(?:a)+", None)]
#[case(r"\(a", None)]
#[case("[(]a", None)]
#[case("a*?", None)]
fn a_pattern_python_refuses_is_worded_as_python_words_it(
    #[case] pattern: &str,
    #[case] expected: Option<&str>,
) {
    assert_eq!(python_regex_error(pattern).as_deref(), expected);
}

/// `os.path.join`: an absolute tail wins, a trailing slash is not doubled, `..` is kept.
#[rstest::rstest]
#[case("/a", "b", "/a/b")]
#[case("/a/", "b", "/a/b")]
#[case("/a", "/b", "/b")]
#[case("/a/x", "../y", "/a/x/../y")]
#[case("", "b", "b")]
fn paths_join_as_python_joins_them(#[case] head: &str, #[case] tail: &str, #[case] want: &str) {
    assert_eq!(join_path(head, tail), want);
}

/// An `ignore_files` pattern is compiled when a file is tested against it, so a directory with
/// nothing to test passes and one with a file fails with the reference's sentence, as a cause.
#[test]
fn an_ignore_pattern_that_is_no_regular_expression_fails_at_the_first_file() {
    let tmp = scratch();
    let top = tmp.path().to_str().unwrap();
    let scan = || {
        Scan::new(None, vec![json!("yml")], false)
            .expect("a scan")
            .ignoring(vec!["(".into()])
    };
    assert!(include_dir(top, &scan()).is_ok());
    write(tmp.path(), "a.yml", "a: 1\n");
    let Err(Failure::Raised { text, chain }) = include_dir(top, &scan()) else {
        panic!("the action raises this failure");
    };
    assert_eq!(
        text,
        "Invalid regular expression: '(': missing ), unterminated subpattern at position 0"
    );
    assert!(matches!(chain, Chain::Pattern(0)));
}

/// The store's view of an inventory costs in proportion to its hosts: one walk over the groups
/// serves every host. Asked host by host, each host walked every group again, and four times the
/// hosts took sixteen times as long.
///
/// Timed on Linux only: macOS runners measured 500 hosts against 4,000 at 39 times as long, where
/// Linux measures eight and doubles again at 8,000. A wall-clock bound that holds there would not
/// catch the regression here.
#[cfg(target_os = "linux")]
#[test]
fn the_store_of_an_inventory_grows_linearly_with_its_hosts() {
    use std::fmt::Write as _;
    let build = |hosts: usize| {
        let mut text = String::new();
        for c in 0..20 {
            writeln!(text, "[c{c}]").unwrap();
            for h in (c..hosts).step_by(20) {
                writeln!(text, "h{h}").unwrap();
            }
        }
        for pair in 0..hosts / 20 {
            writeln!(text, "[ab{pair}]").unwrap();
            for h in pair * 20..pair * 20 + 20 {
                writeln!(text, "h{h}").unwrap();
            }
        }
        for a in 0..hosts / 200 {
            writeln!(text, "[a{a}:children]").unwrap();
            for pair in a * 10..a * 10 + 10 {
                writeln!(text, "ab{pair}").unwrap();
            }
        }
        Inventory::parse_ini(&text).unwrap()
    };
    let time = |hosts: usize| {
        let inventory = build(hosts);
        (0..5)
            .map(|_| {
                let start = std::time::Instant::now();
                VarStore::new(&inventory, None, Path::new("."), Tagged::default()).unwrap();
                start.elapsed()
            })
            .min()
            .unwrap()
    };
    // Eight times the hosts: a linear store takes about eight times as long, a quadratic one
    // sixty-four. The bound sits well between the two, and the measure is taken up to three
    // times: a quadratic store misses every time, a busy runner rarely three times running.
    let mut last = (std::time::Duration::ZERO, std::time::Duration::ZERO);
    let linear = (0..3).any(|_| {
        last = (time(500), time(4000));
        last.1 < last.0 * 24
    });
    let (small, large) = last;
    assert!(
        linear,
        "500 hosts took {small:?} and 4,000 took {large:?}: more than linear"
    );
}

/// The values of a whole-file-encrypted vars file are trusted and carry `SourceWasEncrypted`.
#[test]
fn the_values_of_an_encrypted_vars_file_are_trusted_and_marked_encrypted() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("v.yml");
    crate::vault::install(crate::vault::Secrets::new(vec![b"pw".to_vec()]));
    let text = crate::vault::encrypt(
        b"a: '{{ x }}'
",
        b"pw",
        None,
    )
    .unwrap();
    std::fs::write(&path, text).unwrap();
    let loaded = load_vars_file(&path).unwrap();
    let set = crate::tags::get(loaded.tree("a").unwrap().own());
    assert!(set.trusted && set.source_encrypted);
}

/// A fact the cache gives back tagged keeps its origin, flat and under `ansible_facts`, and its
/// place among the layers: over the inventory, under the play.
#[test]
fn a_cached_fact_keeps_its_tags_and_its_rank() {
    let tmp = scratch();
    let hosts = write(tmp.path(), "hosts.ini", "h1 foo=inventory low=inventory\n");
    let inventory = Inventory::load(&hosts).unwrap();
    let mut store = VarStore::new(&inventory, None, Path::new("."), Tagged::default()).unwrap();
    let tagged = |value: &str, line: u32| json!({"value": value, "tags": [{"path": "/p.yml", "line_num": line, "col_num": 7, "__ansible_type": "Origin"}, {"__ansible_type": "TrustedAsTemplate"}], "__ansible_type": "_AnsibleTaggedStr"});
    let cached =
        json!({"foo": tagged("bar", 3), "low": tagged("cached", 4), "ansible_os_family": "Debian"});
    store.load_cached("h1", cached.as_object().unwrap().clone());
    let scope = Scope {
        play_vars: written(&json!({"low": "play"})),
        ..scope(&["h1"])
    };
    let layers = store.layered_for_host("h1", &scope);
    let vars = Vars {
        map: &layers.map,
        arc: None,
        tags: Some(layers.map.tags()),
        hostvars: None,
        shared: Some(&layers.shared),
        data_lists: Some(&layers.data_lists),
        facts: Some(&layers.facts),
        base: Some(&layers.below),
        converted: None,
    };
    let templar = Templar::new(PathBuf::from("."));
    let render = |text: &str| templar.render(text, vars).unwrap();
    assert_eq!(
        render("{{ foo }}|{{ low }}|{{ ansible_os_family }}"),
        json!("bar|play|Debian")
    );
    assert_eq!(
        render("{{ foo | ansible._protomatter.origin }}"),
        json!("/p.yml:3:7")
    );
    assert_eq!(
        render("{{ ansible_facts.foo | ansible._protomatter.origin }}"),
        json!("/p.yml:3:7")
    );
    assert_eq!(
        render("{{ ansible_facts.os_family | ansible._protomatter.tag_names }}"),
        json!([])
    );
}

/// Hosts of the same groups read one copy of what the groups set, however many they are, and each
/// still reads its own variables over it. A copy per host grew with hosts times group variables.
#[test]
fn hosts_of_the_same_groups_share_their_group_variables() {
    let tmp = scratch();
    let hosts = write(
        tmp.path(),
        "hosts.ini",
        "[web]\nh1 own=one shared=host\nh2 own=two\n[web:vars]\nshared=group\n",
    );
    let inventory = Inventory::load(&hosts).unwrap();
    let mut store = VarStore::new(&inventory, None, Path::new("."), Tagged::default()).unwrap();
    let maps: Vec<&Map<String, Value>> = store.static_maps().collect();
    let shared: Vec<_> = maps
        .iter()
        .filter(|m| m.contains_key("shared") && !m.contains_key("own"))
        .collect();
    assert_eq!(shared.len(), 2);
    assert!(
        std::ptr::eq(*shared[0], *shared[1]),
        "one copy for both hosts"
    );
    let h1 = store.for_host("h1", &scope(&["h1", "h2"]));
    let h2 = store.for_host("h2", &scope(&["h1", "h2"]));
    assert_eq!((&h1["own"], &h1["shared"]), (&json!("one"), &json!("host")));
    assert_eq!(
        (&h2["own"], &h2["shared"]),
        (&json!("two"), &json!("group"))
    );

    let settings = inventory.resolve_settings("web");
    assert_eq!(settings.hosts.len(), 2);
    assert!(
        settings
            .hosts
            .iter()
            .all(|h| !h.vars.contains_key("shared"))
    );
}

/// A task reads its host's group variables where the store holds them: only a value that holds a
/// template comes into its own map.
#[test]
fn a_task_map_holds_no_plain_group_variable() {
    let tmp = scratch();
    write(tmp.path(), "inventory/hosts.ini", "[web]\nweb1\n");
    write(
        tmp.path(),
        "inventory/group_vars/web.yml",
        "plain: 1\nrendered: \"{{ plain }}\"\n",
    );
    let (_, mut store) = store(tmp.path());
    let got = store.layered_for_host("web1", &Scope::default());
    assert!(!got.map.contains_key("plain"));
    assert_eq!(got.below.get("plain"), Some(&json!(1)));
    assert!(got.map.contains_key("rendered"));
}

/// A registered result is read where the store holds it: every task's layers share the one value,
/// so a task does not copy what its host registered, however large it is.
#[test]
fn a_registered_result_is_shared_by_every_task_not_copied() {
    let tmp = scratch();
    let hosts = write(tmp.path(), "hosts.ini", "h1\n");
    let inventory = Inventory::load(&hosts).unwrap();
    let mut store = VarStore::new(&inventory, None, Path::new("."), Tagged::default()).unwrap();
    let lines: Vec<String> = (0..1000).map(|n| n.to_string()).collect();
    store.set_host_fact("h1", "r", json!({"stdout_lines": lines}));
    let scope = Scope {
        task_vars: written(&json!({"t": 1})),
        ..scope(&["h1"])
    };
    let first = store.layered_for_host("h1", &scope);
    let second = store.layered_for_host("h1", &scope);
    assert!(
        !first.map.contains_key("r"),
        "the result was copied into the map"
    );
    let (a, b) = (
        first.below.get("r").unwrap(),
        second.below.get("r").unwrap(),
    );
    assert!(std::ptr::eq(a, b), "each task holds its own copy");
    assert!(
        first
            .below
            .tree("r")
            .is_some_and(|t| crate::tags::is_from_host(t.own()))
    );
}

/// The facts a module returns leave the gathered ones in one copy, not one per name: `setup`
/// under `changed_when` returns every gathered name, which made the write quadratic.
#[test]
fn returned_facts_leave_the_gathered_ones_in_one_copy() {
    let gathered: Map<String, Value> = (0..8000)
        .map(|n| (format!("ansible_fact_{n}"), json!(format!("value {n}"))))
        .collect();
    let mut vars = HostVars {
        facts: Arc::new(gathered.clone().into()),
        ..HostVars::default()
    };
    let started = std::time::Instant::now();
    vars.returned_facts(&gathered);
    let took = started.elapsed();
    assert!(
        vars.facts.is_empty(),
        "every returned name beats the gathered one"
    );
    assert_eq!(vars.get("ansible_fact_7"), Some(&json!("value 7")));
    assert!(vars.is_from_host("ansible_fact_7"));
    assert!(
        took < std::time::Duration::from_secs(1),
        "the write took {took:?}"
    );
}
