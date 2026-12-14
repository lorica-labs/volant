// SPDX-License-Identifier: GPL-3.0-or-later
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::value::{Map, Value, json};
use tokio::sync::watch;

use super::connect::connect_for;
use super::escalation::{become_for, remove_omit, unless_logged_in};
use super::item::{Item, Prepared};
use super::loops::flatten_once;
use super::vars::host_vars;
use super::{PlayPlan, Strategy, display, prepare};
use crate::action_plugins::Kind;
use crate::compile::{Compiled, IncludeParams, Origin, Step};
use crate::executor::coordinator::Progress;
use crate::playbook::{Flag, PlayTask};
use crate::tags::Tagged;
use crate::template::{Templar, TemplateError};
use crate::testing::{defaults, hvars, play, scratch, task, templar, write};
use crate::transport::{BecomeMethod, ConnectionDefaults, Escalation};
use crate::vars::{HostVars, VarStore, omit_token};

/// The connection keywords may be templates over a host's facts, and what they render to
/// reaches `ssh` as one argument each: a value shaped like an option or a line is refused.
#[rstest::rstest]
#[case::fact_user("remote_user", "{{ who }}", json!({"who": "deploy"}), Ok(("deploy", None, None)))]
#[case::number_port("port", "{{ p }}", json!({"p": 2222}), Ok(("", Some(2222), None)))]
#[case::string_port("port", "{{ p }}", json!({"p": " 2222 "}), Ok(("", Some(2222), None)))]
#[case::port_zero("port", "{{ p }}", json!({"p": 0}), Err("'port' must be a port number"))]
#[case::port_too_big("port", "{{ p }}", json!({"p": 70000}), Err("'port' must be a port number"))]
#[case::option_user("remote_user", "{{ who }}", json!({"who": "-oProxyCommand=touch MARKER"}), Err("'remote_user' must be a user name"))]
#[case::spaced_user("remote_user", "{{ who }}", json!({"who": "a b"}), Err("'remote_user' must be a user name"))]
#[case::quoted_user("remote_user", "{{ who }}", json!({"who": "a\"b"}), Err("'remote_user' must be a user name"))]
#[case::newline_user("remote_user", "{{ who }}", json!({"who": "a\nb"}), Err("'remote_user' must be a user name"))]
#[case::odd_connection("connection", "{{ c }}", json!({"c": "ssh -o x"}), Err("'connection' must be a plugin name"))]
fn the_connection_keywords_render_to_names_ssh_takes_as_one_argument(
    #[case] key: &str,
    #[case] raw: &str,
    #[case] facts: Value,
    #[case] want: Result<(&str, Option<u16>, Option<&str>), &str>,
) {
    let mut t = task("command");
    match key {
        "remote_user" => t.connect.remote_user = Some(raw.into()),
        "port" => t.connect.port = Some(raw.into()),
        _ => t.connect.connection = Some(raw.into()),
    }
    let got = connect_for(&t, &hvars(facts), &templar());
    match (got, want) {
        (Ok(k), Ok((user, port, connection))) => assert_eq!(
            (k.user.unwrap_or_default(), k.port, k.connection),
            (user.to_string(), port, connection.map(str::to_string))
        ),
        (Err(err), Err(says)) => assert!(err.0.contains(says), "{}", err.0),
        (got, want) => panic!("{got:?} against {want:?}"),
    }
}

/// Each shape was run through ansible-core 2.19.12 as a `debug: msg=` argument: an `omit` value
/// goes and every emptied container stays.
#[test]
fn omit_leaves_containers_behind_but_never_its_own_value() {
    let omit = json!(omit_token());
    let mut args = json!({
        "toplevel_keep": 9,
        "toplevel_drop": omit,
        "nested": {"keep": 1, "drop": omit, "deeper": {"dropme": omit, "stay": 2}},
        "alist": [omit, 1, {"inlist": omit, "other": 3}],
        "nested_list": [[1, omit], 3],
        "only_omit_list": [omit],
        "empty_after": {"k": omit},
    });
    remove_omit(&mut args);
    assert_eq!(
        args,
        json!({
            "toplevel_keep": 9,
            "nested": {"keep": 1, "deeper": {"stay": 2}},
            "alist": [1, {"other": 3}],
            "nested_list": [[1], 3],
            "only_omit_list": [],
            "empty_after": {},
        })
    );
}

/// A task naming a module the run built a payload for is prepared with that payload's module
/// half; a native task is prepared with none.
#[test]
fn a_task_is_prepared_with_the_payload_built_for_its_module() {
    let mut facts = BTreeMap::new();
    facts.insert(
        "lineinfile".to_string(),
        crate::python::ModuleFacts {
            module_fqn: "ansible.modules.lineinfile".into(),
            profile: "legacy".into(),
            rlimit_nofile: 0,
            extensions: Map::new(),
            core: true,
            deprecations: Vec::new(),
        },
    );
    // A collection's module beside one of the same short name: each task gets its own.
    for (key, fqn) in [
        ("sysctl", "ansible.modules.sysctl"),
        (
            "ansible.posix.sysctl",
            "ansible_collections.ansible.posix.plugins.modules.sysctl",
        ),
    ] {
        facts.insert(
            key.to_string(),
            crate::python::ModuleFacts {
                module_fqn: fqn.into(),
                profile: "legacy".into(),
                rlimit_nofile: 0,
                extensions: Map::new(),
                core: true,
                deprecations: Vec::new(),
            },
        );
    }
    let union = Arc::new(crate::python::Union {
        hash: "ab".into(),
        zip_b64: "UEsDBA==".into(),
        modules: facts,
        refused: BTreeMap::new(),
        natives: crate::python::Natives::default(),
    });
    let payload_of = |module: &str| {
        let mut plan = plan();
        plan.python = Some(Arc::clone(&union));
        let inventory = crate::inventory::Inventory::parse_ini(
            "h1
",
        )
        .expect("an inventory");
        let store = Mutex::new(
            VarStore::new(&inventory, None, Path::new("."), Tagged::default())
                .expect("a var store"),
        );
        let mut step = Step {
            kind: crate::compile::StepKind::Task,
            task: task(module),
            block: None,
            section: crate::compile::Section::Body,
            role: None,
            origin: Arc::new(Origin::default()),
            include_params: None,
            hosts: None,
        };
        step.task.args.insert("path".into(), json!("/tmp/x"));
        let mut warnings = Vec::new();
        let prepared = prepare(
            &step,
            "h1",
            &plan,
            &Progress::default(),
            &Templar::new(PathBuf::from(".")),
            &store,
            &defaults(),
            &mut warnings,
        )
        .expect("the task renders");
        match prepared {
            Prepared::Remote(_, _, _, payload, kind, _) => (payload, kind),
            _ => panic!("{module} is a remote task"),
        }
    };
    let (built, kind) = payload_of("lineinfile");
    let built = built.expect("the run built one for it");
    assert_eq!(built.blob, "ab");
    assert_eq!(built.facts.module_fqn, "ansible.modules.lineinfile");
    assert_eq!(kind, None);
    assert_eq!(
        payload_of("ansible.posix.sysctl")
            .0
            .expect("the run built one for it")
            .facts
            .module_fqn,
        "ansible_collections.ansible.posix.plugins.modules.sysctl"
    );
    assert!(
        payload_of("command").0.is_none(),
        "a module this release runs itself travels without a payload"
    );
    // A plugin's sub-tasks carry the payloads, so the task itself carries none: it says
    // which plugin runs it, and that is all.
    assert_eq!(
        payload_of("ansible.builtin.package"),
        (None, Some(Kind::Package))
    );
}

/// A task goes out with `force_python` wherever a native must not answer: natives off, a
/// non-core module, or ansible-core's `setup`.
#[test]
fn a_task_is_sent_to_python_where_a_native_must_not_answer() {
    use crate::python::{Facts, ModuleFacts, Natives};
    let facts = |name: &str, core: bool| ModuleFacts {
        module_fqn: format!("ansible.modules.{name}"),
        profile: "legacy".into(),
        rlimit_nofile: 0,
        extensions: Map::new(),
        core,
        deprecations: Vec::new(),
    };
    let modules = BTreeMap::from([
        ("stat".to_string(), facts("stat", true)),
        ("setup".to_string(), facts("setup", true)),
        // Built under their own names: `ansible.builtin.` never takes a `library/` module.
        ("ansible.builtin.stat".to_string(), facts("stat", true)),
        ("ansible.builtin.setup".to_string(), facts("setup", true)),
        // The module a `library/lineinfile.py` builds.
        ("lineinfile".to_string(), facts("lineinfile", false)),
        // A collection's name `runtime.yml` redirects to `ansible.builtin.setup`: the helper
        // builds ansible-core's own file, under its own name.
        ("my.coll.facts".to_string(), facts("setup", true)),
    ]);
    let forced = |natives: Natives, module: &str| -> bool {
        let mut plan = plan();
        plan.python = Some(Arc::new(crate::python::Union {
            hash: "ab".into(),
            zip_b64: "UEsDBA==".into(),
            modules: modules.clone(),
            refused: BTreeMap::new(),
            natives,
        }));
        let step = step_of(task(module), Origin::default());
        let prepared = prepare(
            &step,
            "h1",
            &plan,
            &Progress::default(),
            &Templar::new(PathBuf::from(".")),
            &store_at(Path::new(".")),
            &defaults(),
            &mut Vec::new(),
        )
        .expect("the task renders");
        let Prepared::Remote(items, _, _, Some(payload), _, _) = prepared else {
            panic!("{module} is a python task");
        };
        super::super::run::protocol_task(
            &step.task,
            &items[0],
            Some((&payload, "/usr/bin/python3")),
        )
        .force_python
    };
    let on = Natives {
        enabled: true,
        facts: Facts::Auto,
    };
    let off = Natives {
        enabled: false,
        ..on
    };
    assert_eq!(
        Natives::default(),
        off,
        "a policy nobody set is natives off"
    );
    assert!(!forced(on, "stat"));
    assert!(!forced(on, "ansible.builtin.stat"));
    assert!(forced(off, "stat"), "native_modules = false");
    assert!(
        forced(on, "lineinfile"),
        "a module that is not ansible-core's own"
    );
    assert!(forced(on, "ansible.builtin.setup"), "--facts auto");
    assert!(forced(on, "my.coll.facts"), "setup under another name");
    let python = Natives {
        facts: Facts::Python,
        ..on
    };
    assert!(forced(python, "setup"), "--facts python");
    let native = Natives {
        facts: Facts::Native,
        ..on
    };
    assert!(!forced(native, "ansible.builtin.setup"), "--facts native");
    assert!(forced(
        Natives {
            enabled: false,
            ..native
        },
        "setup"
    ));
}

fn store_at(playbook_dir: &Path) -> Mutex<VarStore> {
    let inventory = crate::inventory::Inventory::parse_ini("h1\n").expect("an inventory");
    Mutex::new(
        VarStore::new(&inventory, None, playbook_dir, Tagged::default()).expect("a var store"),
    )
}

fn step_of(task: PlayTask, origin: Origin) -> Step {
    Step {
        kind: crate::compile::StepKind::Task,
        task,
        block: None,
        section: crate::compile::Section::Body,
        role: None,
        origin: Arc::new(origin),
        include_params: None,
        hosts: None,
    }
}

fn prepared(step: &Step, store: &Mutex<VarStore>) -> Result<Vec<Item>, TemplateError> {
    let prepared = prepare(
        step,
        "h1",
        &plan(),
        &Progress::default(),
        &Templar::new(PathBuf::from(".")),
        store,
        &defaults(),
        &mut Vec::new(),
    )?;
    Ok(match prepared {
        Prepared::Skipped(items)
        | Prepared::Local(items, ..)
        | Prepared::Remote(items, _, _, _, _, _) => items,
    })
}

/// `add_host`, `group_by` and `set_stats` never connect, as in the reference: they are
/// prepared as controller-side items, so a host that is down still runs them.
#[rstest::rstest]
#[case("group_by", true)]
#[case("ansible.builtin.add_host", true)]
#[case("set_stats", true)]
#[case("uri", false)]
fn inventory_actions_are_prepared_without_a_link(#[case] module: &str, #[case] local: bool) {
    let step = step_of(task(module), Origin::default());
    let prepared = prepare(
        &step,
        "h1",
        &plan(),
        &Progress::default(),
        &Templar::new(PathBuf::from(".")),
        &store_at(Path::new(".")),
        &defaults(),
        &mut Vec::new(),
    )
    .expect("prepared");
    assert_eq!(matches!(prepared, Prepared::Local(..)), local);
}

fn failing(ignore_errors: &str) -> Step {
    let mut t = task("command");
    t.args.insert("_raw_params".into(), json!("false"));
    t.ignore_errors = Some(Flag::Template(ignore_errors.into()));
    step_of(t, Origin::default())
}

/// `assert`'s `that` is left to the conditional, so a render error in it is the conditional's
/// to report; other arguments still render.
#[test]
fn prepare_leaves_an_assert_s_that_to_the_conditional() {
    let store = store_at(Path::new("."));
    let mut t = task("assert");
    t.args.insert("that".into(), json!("{{ foo.bar == 1 }}"));
    t.args.insert("fail_msg".into(), json!("{{ 1 + 1 }}"));
    let items = prepared(&step_of(t, Origin::default()), &store)
        .expect("the render error is left to the conditional");
    assert!(!items[0].args.contains_key("that"), "{:?}", items[0].args);
    assert_eq!(items[0].args["fail_msg"], json!(2));
}

/// Each item's verdict, as `prepare` rendered it.
fn verdicts(step: &Step, store: &Mutex<VarStore>) -> Vec<Option<bool>> {
    prepared(step, store)
        .unwrap()
        .iter()
        .map(|i| i.ignore_errors)
        .collect()
}

/// A templated `ignore_errors` is read like a strict boolean, once per item, and also in an included file.
#[test]
fn a_templated_ignore_errors_is_rendered_per_item_and_in_includes() {
    {
        let store = store_at(Path::new("."));
        for (template, want) in [
            ("{{ ansible_check_mode }}", false),
            ("{{ true }}", true),
            ("{{ 1 }}", true),
            ("{{ 0.0 }}", false),
            ("{{ ' Y ' }}", true),
            ("{{ 'Off' }}", false),
            ("{{ 't' }}", true),
        ] {
            assert_eq!(
                verdicts(&failing(template), &store),
                [Some(want)],
                "{template}"
            );
        }
        for (template, shown) in [("{{ 'maybe' }}", "'maybe'"), ("{{ 2 }}", "2")] {
            let Err(err) = prepared(&failing(template), &store) else {
                panic!("{template} is not a boolean");
            };
            assert!(
                err.0.contains(&format!(
                    "Error processing keyword 'ignore_errors': The value {shown} could not be converted to 'bool'."
                )),
                "{}",
                err.0
            );
        }

        // A task a `when` left out never renders it, so a template it could not render is not
        // its problem; a task that wrote no template carries no verdict of its own.
        let mut step = failing("{{ nosuch }}");
        step.task.when = vec!["false".into()];
        assert!(prepared(&step, &store).is_ok());
        let step = step_of(task("command"), Origin::default());
        assert_eq!(verdicts(&step, &store), [None]);
    }
    {
        let store = store_at(Path::new("."));
        let mut step = failing("{{ item }}");
        step.task.loop_items = Some(json!([true, false, "yes"]));
        assert_eq!(
            verdicts(&step, &store),
            [Some(true), Some(false), Some(true)]
        );

        let mut values = Map::new();
        values.insert("item".into(), json!(false));
        step.include_params = Some(Arc::new(IncludeParams {
            values: values.into(),
        }));
        step.task.loop_items = Some(json!([true]));
        assert_eq!(verdicts(&step, &store), [Some(true)]);

        let mut step = failing("{{ true }}");
        step.task.loop_items = Some(json!([1, 2]));
        step.task.when = vec!["item == 1".into()];
        assert_eq!(verdicts(&step, &store), [Some(true), None]);
    }
    {
        let store = store_at(Path::new("."));
        let mut step = failing("{{ lenient }}");
        step.origin = Arc::new(Origin {
            depth: 1,
            ..Origin::default()
        });
        let mut values = Map::new();
        values.insert("lenient".into(), json!(true));
        step.include_params = Some(Arc::new(IncludeParams {
            values: values.into(),
        }));
        assert_eq!(verdicts(&step, &store), [Some(true)]);
    }
}

/// An undefined variable in a loop waits for the task's `when`: a false one skips, and a true
/// or absent one fails with the loop's own error.
#[test]
fn an_undefined_loop_waits_for_the_when() {
    let store = store_at(Path::new("."));
    let loops = [
        (json!("{{ nope }}"), false, None),
        (json!("{{ nope }}"), true, None),
        (json!(["{{ nope }}"]), false, Some("fileglob")),
        (json!("{{ nope }}"), false, Some("first_found")),
    ];
    for (raw, with_items, with) in loops {
        let mut t = task("debug");
        t.loop_items = Some(raw.clone());
        t.with_items = with_items;
        t.loop_with = with.map(str::to_string);
        t.when = vec!["true".into(), "nope is defined".into()];
        let items = prepared(&step_of(t.clone(), Origin::default()), &store)
            .unwrap_or_else(|e| panic!("{raw} is skipped: {}", e.0));
        assert_eq!(items.len(), 1, "{raw}: the task, not an item");
        assert_eq!(items[0].element, None);
        let skipped = items[0].skipped.as_ref().expect("skipped").0.clone();
        assert_eq!(
            Value::from(skipped),
            json!({
                "changed": false,
                "skipped": true,
                "skip_reason": "Conditional result was False",
                "false_condition": "nope is defined",
            }),
            "{raw}"
        );

        for when in [vec![], vec!["true".to_string()], vec!["(".to_string()]] {
            t.when = when.clone();
            let Err(err) = prepared(&step_of(t.clone(), Origin::default()), &store) else {
                panic!("{raw} under {when:?} fails");
            };
            assert!(err.is_undefined(), "{raw} under {when:?}: {}", err.0);
        }
    }

    // A loop that renders is untouched, and an error other than an undefined variable
    // fails the task whatever its `when` says.
    let mut t = task("debug");
    t.loop_items = Some(json!([1, 2]));
    t.when = vec!["false".into()];
    let items = prepared(&step_of(t.clone(), Origin::default()), &store).unwrap();
    assert_eq!(items.len(), 2);
    t.loop_items = Some(json!("{{ ( }}"));
    let Err(err) = prepared(&step_of(t, Origin::default()), &store) else {
        panic!("a syntax error in the loop fails the task");
    };
    assert!(!err.is_undefined(), "{}", err.0);
}

/// A role's task carries its role path and search path, and a host's facts never choose them.
#[test]
fn the_role_path_and_search_path_are_the_engine_s_own() {
    {
        let play = PathBuf::from("/srv/play");
        let role = play.join("roles").join("probe");
        let store = store_at(&play);
        store
            .lock()
            .unwrap()
            .set_host_fact("h1", "ansible_search_path", json!(["/from/a/host"]));
        let in_role = step_of(
            task("command"),
            Origin {
                file_dir: role.join("tasks"),
                role_dir: Some(role.clone()),
                parent_roles: Vec::new(),
                depth: 0,
                inherited: None,
            },
        );
        let vars = &prepared(&in_role, &store).unwrap()[0].vars;
        let shown = |path: &Path| path.display().to_string();
        assert_eq!(vars.map["role_path"], json!(shown(&role)));
        assert_eq!(
            vars.map["ansible_search_path"],
            json!([shown(&role), shown(&role.join("tasks")), shown(&play)])
        );
        assert!(!vars.is_from_host("ansible_search_path"));
        assert!(!vars.is_from_host("role_path"));

        let in_play = step_of(
            task("command"),
            Origin {
                file_dir: play.clone(),
                role_dir: None,
                parent_roles: Vec::new(),
                depth: 0,
                inherited: None,
            },
        );
        let vars = &prepared(&in_play, &store).unwrap()[0].vars;
        assert_eq!(vars.map["ansible_search_path"], json!(["/srv/play"]));
        assert!(!vars.map.contains_key("role_path"));
    }
    {
        let play = PathBuf::from("/srv/play");
        let role = play.join("roles").join("probe");
        let store = store_at(&play);
        store.lock().unwrap().gather_facts(
            "h1",
            json!({"role_path": "/tmp/x", "ansible_search_path": ["/tmp/x"]})
                .as_object()
                .unwrap(),
        );
        let in_role = step_of(
            task("command"),
            Origin {
                file_dir: role.join("tasks"),
                role_dir: Some(role.clone()),
                parent_roles: Vec::new(),
                depth: 0,
                inherited: None,
            },
        );
        let vars = &prepared(&in_role, &store).unwrap()[0].vars;
        let shown = |path: &Path| path.display().to_string();
        assert_eq!(vars.get("role_path"), Some(&json!(shown(&role))));
        assert_eq!(
            vars.get("ansible_search_path"),
            Some(&json!([
                shown(&role),
                shown(&role.join("tasks")),
                shown(&play)
            ]))
        );
        let templar = Templar::new(play.clone());
        assert_eq!(
            templar.render("{{ role_path }}", vars).unwrap(),
            json!(shown(&role)),
            "a template reads the engine's value too"
        );
        assert!(!vars.is_from_host("role_path"));
    }
}

/// A task's own `vars:` built from a lookup that needs the role's search path to find its file.
#[test]
fn a_tasks_own_vars_resolve_with_the_role_s_search_path_already_in_place() {
    let play_guard = scratch();
    let play = play_guard.path().to_path_buf();
    let role = play.join("roles").join("probe");
    std::fs::create_dir_all(role.join("templates")).expect("role dir");
    std::fs::write(role.join("templates").join("t.j2"), "{{ '{{ 1 + 1 }}' }}")
        .expect("template file");

    let store = store_at(&play);
    let mut t = task("command");
    crate::testing::put_written(
        &mut t.vars,
        "via_lookup",
        json!("{{ lookup('template', 't.j2') }}"),
    );
    let step = step_of(
        t,
        Origin {
            file_dir: role.join("tasks"),
            role_dir: Some(role.clone()),
            parent_roles: Vec::new(),
            depth: 0,
            inherited: None,
        },
    );
    let templar = Templar::new(play.clone());
    let prepared = prepare(
        &step,
        "h1",
        &plan(),
        &Progress::default(),
        &templar,
        &store,
        &defaults(),
        &mut Vec::new(),
    )
    .expect("the task renders");
    let items = match prepared {
        Prepared::Skipped(items)
        | Prepared::Local(items, ..)
        | Prepared::Remote(items, _, _, _, _, _) => items,
    };
    let vars = &items[0].vars;
    assert_eq!(vars.map["via_lookup"], json!("{{ 1 + 1 }}"));
    assert!(vars.is_from_host("via_lookup"));
}

fn plan() -> PlayPlan {
    PlayPlan {
        plan: watch::channel(Arc::new(Compiled::default())).1,
        force_handlers: false,
        lockstep: false,
        strategy: Strategy::Linear,
        kept: super::Kept::default(),
        queue: Vec::new(),
        turns: crate::executor::driver::Turns::default(),
        play_vars: Tagged::default(),
        play_name: "all".into(),
        vars_files: HashMap::new(),
        all_play_hosts: Vec::new().into(),
        r#become: (None, None),
        become_user: None,
        python: None,
        step: None,
    }
}

/// The `become` flag and its target user: host variable, then task keyword, then play keyword, then root.
#[test]
fn become_follows_the_variable_then_the_task_then_the_play() {
    {
        let templar = templar();
        let escalate = |task_become, play_become, host: Value| {
            let mut t = task("command");
            t.r#become = task_become;
            let mut p = plan();
            p.r#become = (play_become, None);
            become_for(&t, &p, &hvars(host), &defaults(), &templar).unwrap()
        };
        assert!(
            escalate(None, Some(true), json!({"ansible_become": false})).is_none(),
            "the variable turns a play's become off"
        );
        assert!(
            escalate(None, None, json!({"on": 1, "ansible_become": "{{ on }}"})).is_some(),
            "a template is rendered first, and 1 is true"
        );
        assert!(
            escalate(None, Some(false), json!({"ansible_become": true})).is_some(),
            "and turns it on where the play said no"
        );
        assert!(
            escalate(Some(true), None, json!({"ansible_become": false})).is_none(),
            "a task keyword loses to the variable too"
        );
        assert!(
            escalate(Some(false), Some(true), json!({})).is_none(),
            "with no variable, the task keyword beats the play's"
        );
        assert!(
            escalate(None, Some(true), json!({})).is_some(),
            "and the play keyword stands on its own"
        );
        assert!(
            escalate(None, None, json!({"ansible_become": "yes"})).is_some(),
            "a variable spelled the way Ansible content spells it is still a boolean"
        );
    }
    {
        let templar = templar();
        let mut t = task("command");
        t.r#become = Some(true);
        let mut p = plan();
        p.become_user = Some("play".into());
        assert_eq!(
            become_for(&t, &p, &HostVars::default(), &defaults(), &templar)
                .unwrap()
                .unwrap()
                .user,
            "play"
        );
        t.become_user = Some("task".into());
        assert_eq!(
            become_for(&t, &p, &HostVars::default(), &defaults(), &templar)
                .unwrap()
                .unwrap()
                .user,
            "task"
        );
        let host = hvars(json!({"ansible_become_user": "host"}));
        assert_eq!(
            become_for(&t, &p, &host, &defaults(), &templar)
                .unwrap()
                .unwrap()
                .user,
            "host",
            "the variable wins here as well"
        );
        let bare = task("command");
        let mut d = defaults();
        d.r#become = true;
        assert_eq!(
            become_for(&bare, &plan(), &HostVars::default(), &d, &templar)
                .unwrap()
                .unwrap()
                .user,
            "root",
            "nothing said anywhere means root, as in Ansible"
        );
        let templated = hvars(json!({"ansible_become_user": "{{ who }}", "who": "deploy"}));
        assert_eq!(
            become_for(&t, &p, &templated, &defaults(), &templar)
                .unwrap()
                .unwrap()
                .user,
            "deploy",
            "a templated user is resolved before the link is keyed by it"
        );
    }
}

/// A `become_user` that does not render, and an unsupported method, are refused by name.
#[test]
fn a_become_that_cannot_be_honoured_says_why() {
    {
        let templar = templar();
        let mut t = task("command");
        t.r#become = Some(true);
        t.become_user = Some("{{ item }}".into());
        t.loop_items = Some(json!(["root", "deploy"]));
        let err = become_for(&t, &plan(), &HostVars::default(), &defaults(), &templar).unwrap_err();
        assert!(
            err.0.contains("rendering 'become_user' {{ item }}"),
            "{}",
            err.0
        );
    }
    {
        let templar = templar();
        let mut t = task("command");
        t.r#become = Some(true);
        let err = become_for(
            &t,
            &plan(),
            &hvars(json!({"ansible_become_method": "doas"})),
            &defaults(),
            &templar,
        )
        .unwrap_err();
        assert!(
            err.0.contains("doas") && err.0.contains("not supported"),
            "{}",
            err.0
        );
        assert_eq!(
            become_for(
                &task("command"),
                &plan(),
                &hvars(json!({"ansible_become_method": "doas"})),
                &defaults(),
                &templar,
            )
            .unwrap(),
            None,
            "a task that escalates nowhere is not refused for a method it never runs"
        );
        let d = ConnectionDefaults {
            become_method: "doas".into(),
            ..defaults()
        };
        let err = become_for(&t, &plan(), &HostVars::default(), &d, &templar).unwrap_err();
        assert!(
            err.0.contains("doas") && err.0.contains("not supported"),
            "the defaults are refused for an escalating task the startup pass could not see: {}",
            err.0
        );
        assert_eq!(
            become_for(
                &task("command"),
                &plan(),
                &HostVars::default(),
                &d,
                &templar
            )
            .unwrap(),
            None,
            "and the same defaults leave a task that never escalates alone"
        );
    }
}

/// The method, `become_exe` and `become_flags` one task resolves to.
type Program<'a> = (BecomeMethod, Vec<&'a str>, Option<Vec<&'a str>>);

/// `become_method`, `become_exe` and `become_flags`: the host variable over the keyword over
/// the defaults, templates rendered, words split, and a value that cannot be split refused.
#[rstest::rstest]
#[case::defaults(json!({}), (None, None, None), Ok((BecomeMethod::Sudo, vec![], None)))]
#[case::keywords(json!({}), (Some("su"), Some("/bin/su"), Some("- -m")), Ok((BecomeMethod::Su, vec!["/bin/su"], Some(vec!["-", "-m"]))))]
#[case::host_over_keyword(json!({"ansible_become_method": "sudo", "ansible_become_exe": "/opt/sudo", "ansible_become_flags": "-E"}), (Some("su"), Some("/bin/su"), Some("-")), Ok((BecomeMethod::Sudo, vec!["/opt/sudo"], Some(vec!["-E"]))))]
#[case::sudo_own_vars(json!({"ansible_sudo_exe": "/opt/sudo", "ansible_sudo_flags": "-E"}), (None, None, None), Ok((BecomeMethod::Sudo, vec!["/opt/sudo"], Some(vec!["-E"]))))]
#[case::own_var_over_become_var(json!({"ansible_become_exe": "/a", "ansible_sudo_exe": "/b", "ansible_become_flags": "-E", "ansible_sudo_flags": "-P"}), (None, None, None), Ok((BecomeMethod::Sudo, vec!["/b"], Some(vec!["-P"]))))]
#[case::su_own_vars(json!({"ansible_su_exe": "/opt/su", "ansible_sudo_exe": "/ignored"}), (Some("su"), None, None), Ok((BecomeMethod::Su, vec!["/opt/su"], None)))]
#[case::bad_l10n(json!({"ansible_su_prompt_l10n": {"de": "Passwort"}}), (Some("su"), None, None), Err("must be a list of strings"))]
#[case::templated(json!({"tool": "/usr/bin/sudo -E"}), (None, Some("{{ tool }}"), None), Ok((BecomeMethod::Sudo, vec!["/usr/bin/sudo", "-E"], None)))]
#[case::no_flags(json!({}), (None, None, Some("")), Ok((BecomeMethod::Sudo, vec![], Some(vec![]))))]
#[case::unbalanced(json!({}), (None, None, Some("-H 'x")), Err("'become_flags' has unbalanced quotes"))]
#[case::unknown_keyword(json!({}), (Some("doas"), None, None), Err("become_method 'doas' is not supported yet"))]
fn the_escalation_program_comes_from_the_variable_the_keyword_or_the_defaults(
    #[case] vars: Value,
    #[case] keywords: (Option<&str>, Option<&str>, Option<&str>),
    #[case] want: Result<Program<'static>, &'static str>,
) {
    let mut t = task("command");
    t.r#become = Some(true);
    t.connect.become_method = keywords.0.map(str::to_string);
    t.connect.become_exe = keywords.1.map(str::to_string);
    t.connect.become_flags = keywords.2.map(str::to_string);
    let got = become_for(&t, &plan(), &hvars(vars), &defaults(), &templar());
    match (got, want) {
        (Ok(Some(e)), Ok((method, exe, flags))) => {
            assert_eq!(e.method, method);
            assert_eq!(e.exe, exe);
            assert_eq!(
                e.flags,
                flags.map(|f| f.into_iter().map(str::to_string).collect())
            );
        }
        (Err(err), Err(says)) => assert!(err.0.contains(says), "{}", err.0),
        (got, want) => panic!("got {got:?}, wanted {want:?}"),
    }
}

/// Escalation user and password names in ansible-core 2.19.12's order: the method's own name,
/// then `ansible_become_pass`, then `ansible_become_password`; a null is not set.
#[rstest::rstest]
#[case::password(json!({"ansible_become_password": "a"}), None, "a", "root")]
#[case::pass_over_password(json!({"ansible_become_password": "a", "ansible_become_pass": "b"}), None, "b", "root")]
#[case::sudo_pass_over_both(json!({"ansible_become_password": "a", "ansible_become_pass": "b", "ansible_sudo_pass": "c"}), None, "c", "root")]
#[case::su_pass_for_su(json!({"ansible_become_pass": "b", "ansible_su_pass": "d", "ansible_sudo_pass": "c"}), Some("su"), "d", "root")]
#[case::sudo_pass_ignored_by_su(json!({"ansible_sudo_pass": "c"}), Some("su"), "from the defaults", "root")]
#[case::number(json!({"ansible_become_password": 1234}), None, "1234", "root")]
#[case::null_is_not_set(json!({"ansible_become_password": null, "ansible_sudo_pass": "c"}), None, "c", "root")]
#[case::list_is_no_password(json!({"ansible_become_password": ["a"]}), None, "from the defaults", "root")]
#[case::user(json!({"ansible_become_user": "a", "ansible_sudo_user": "b"}), None, "from the defaults", "b")]
#[case::su_user(json!({"ansible_become_user": "a", "ansible_su_user": "b", "ansible_sudo_user": "c"}), Some("su"), "from the defaults", "b")]
fn the_escalation_user_and_password_follow_the_alias_order_of_the_reference(
    #[case] vars: Value,
    #[case] method: Option<&str>,
    #[case] password: &str,
    #[case] user: &str,
) {
    let mut t = task("command");
    t.r#become = Some(true);
    t.connect.become_method = method.map(str::to_string);
    let mut d = defaults();
    d.become_password = Some("from the defaults".into());
    let e = become_for(&t, &plan(), &hvars(vars), &d, &templar())
        .unwrap()
        .unwrap();
    assert_eq!(e.password.as_deref(), Some(password));
    assert_eq!(e.user, user);
}

/// The password never has to be quoted, logged or formatted, so the one place it could still
/// leak is a `Debug` that a `-vvv` diagnostic reaches.
#[test]
fn the_become_password_is_redacted_in_debug_output() {
    let escalation = Escalation {
        method: BecomeMethod::Su,
        user: "root".into(),
        password: Some("s3cret".into()),
        exe: Vec::new(),
        flags: None,
        prompt_l10n: Vec::new(),
        chdir: None,
        keep_preamble: false,
        success_timeout: None,
    };
    assert!(!format!("{escalation:?}").contains("s3cret"));
    let mut d = defaults();
    d.become_password = Some("s3cret".into());
    assert!(!format!("{d:?}").contains("s3cret"));
}

/// Becoming the user the connection logs in as is no escalation, unless
/// `become_allow_same_user` asks for one; an unknown login user always escalates.
#[test]
fn an_escalation_to_the_login_user_is_dropped() {
    let to = |user: &str| Escalation {
        method: BecomeMethod::Sudo,
        user: user.into(),
        password: None,
        exe: Vec::new(),
        flags: None,
        prompt_l10n: Vec::new(),
        chdir: None,
        keep_preamble: false,
        success_timeout: None,
    };
    let me = crate::transport::login_name();
    let local = crate::transport::Transport::Local;
    let mut d = defaults();
    assert_eq!(unless_logged_in(Some(to(&me)), Some(&local), &d), None);
    assert!(unless_logged_in(Some(to("someone-else")), Some(&local), &d).is_some());
    assert!(unless_logged_in(Some(to(&me)), None, &d).is_some());
    assert!(unless_logged_in(Some(to("")), Some(&local), &d).is_some());
    d.become_allow_same_user = true;
    assert!(unless_logged_in(Some(to(&me)), Some(&local), &d).is_some());
}

#[test]
fn labels_show_strings_bare_and_the_rest_as_python_does() {
    assert_eq!(display(&json!("one")), "one");
    assert_eq!(
        display(&json!({"r": 1, "d": "nan"})),
        "{'r': 1, 'd': 'nan'}"
    );
    assert_eq!(
        display(&json!([1, "a", true, null])),
        "[1, 'a', True, None]"
    );
    assert_eq!(display(&json!(["it's", "a\\b\n"])), r#"["it's", 'a\\b\n']"#);
    assert_eq!(display(&json!(3)), "3");
}

#[test]
fn with_items_flattens_one_level_only() {
    assert_eq!(
        flatten_once(vec![(json!([1, [2]]), None), (json!(3), None)]),
        vec![(json!(1), None), (json!([2]), None), (json!(3), None)]
    );
}

/// A delegate is the inventory's host, the local host for the implicit spellings, or an ssh
/// target of that name, with its variables merged as any host's.
#[test]
fn a_delegate_is_the_inventory_s_host_or_an_implicit_one() {
    let inventory = crate::inventory::Inventory::parse_ini(
        "h3 ansible_host=10.0.0.3
",
    )
    .expect("an inventory");
    let store = Mutex::new(
        VarStore::new(&inventory, None, Path::new("."), Tagged::default()).expect("a var store"),
    );
    let templar = templar();
    let live = Progress::default();
    let plan = plan();
    let of = |name: &str| {
        host_vars(
            name,
            &plan,
            &Tagged::default(),
            None,
            None,
            &live,
            &templar,
            &store,
            &Origin::default(),
            Path::new("."),
        )
    };

    assert_eq!(of("h3").get("ansible_host"), Some(&json!("10.0.0.3")));

    for name in ["localhost", "127.0.0.1", "::1"] {
        assert_eq!(
            of(name).get("ansible_connection"),
            Some(&json!("local")),
            "{name}"
        );
    }

    let stranger = of("nosuch");
    assert_eq!(stranger.get("ansible_connection"), None);
    assert_eq!(
        stranger.get("ansible_host"),
        Some(&json!("nosuch")),
        "an unknown name is an ssh target of that name, not a refusal"
    );
}

/// A loop renders `delegate_to` per item: an item naming another host than the first carries its
/// own delegate and link, and a loop whose items all name one host shares the task's link.
#[rstest::rstest]
#[case("[h2, h3, h2]", &[None, Some("h3"), None])]
#[case("[h2, h2]", &[None, None])]
#[case("[h2, h1]", &[None, Some("h1")])]
fn a_loop_delegates_item_by_item(#[case] list: &str, #[case] own: &[Option<&str>]) {
    let step = loaded(
        &format!(
            "- hosts: all\n  tasks:\n    - command: echo\n      delegate_to: \"{{{{ item }}}}\"\n      loop: {list}\n"
        ),
        Origin::default(),
    );
    let items = prepared(&step, &store_at(Path::new("."))).expect("prepared");
    let delegates: Vec<Option<&str>> = items
        .iter()
        .map(|item| item.delegate.as_ref().and_then(|d| d.name.as_deref()))
        .collect();
    assert_eq!(delegates, own);
    assert!(
        items
            .iter()
            .filter_map(|item| item.delegate.as_ref())
            .all(|d| matches!(d.transport, Some(Ok(_))))
    );
}

/// The one task of `yaml`, read by the loader, as a step written in `origin`.
fn loaded(yaml: &str, origin: Origin) -> Step {
    let pb = play(yaml);
    let Some(crate::playbook::TaskOrBlock::Task(t)) = pb.plays[0].tasks.first() else {
        panic!("one task");
    };
    step_of(t.clone(), origin)
}

/// What each item binds the loop variable to, and whether it binds it as data.
fn bound(step: &Step, store: &Mutex<VarStore>) -> Result<Vec<(Value, bool)>, TemplateError> {
    Ok(prepared(step, store)?
        .iter()
        .map(|item| {
            let var = &step.task.loop_var;
            (item.vars.map[var].clone(), item.vars.is_from_host(var))
        })
        .collect())
}

/// The `airgap` role's `with_first_found` copy: the first candidate that exists is the item,
/// `skip` makes none a skipped task, and otherwise it fails.
#[test]
fn with_first_found_walks_the_file_it_found_and_nothing_under_skip() {
    let dir = scratch();
    let task = |skip: &str| {
        format!(
            "- hosts: all\n  tasks:\n    - name: Distribute K3s binary\n      copy:\n        src: \"{{{{ item }}}}\"\n        dest: /usr/local/bin/k3s\n      with_first_found:\n        - files:\n            - \"{{{{ airgap_dir }}}}/k3s-{{{{ k3s_arch }}}}\"\n            - \"{{{{ airgap_dir }}}}/k3s\"\n{skip}      vars:\n        airgap_dir: {}\n        k3s_arch: arm64\n",
            dir.path().display()
        )
    };
    let store = store_at(dir.path());
    let step = loaded(&task("          skip: true\n"), Origin::default());
    assert_eq!(step.task.loop_with.as_deref(), Some("first_found"));

    assert_eq!(bound(&step, &store).unwrap(), []);
    // The item is the term as written, `<airgap_dir>/k3s`.
    write(dir.path(), "k3s", "x");
    let plain = format!("{}/k3s", dir.path().display());
    assert_eq!(bound(&step, &store).unwrap(), [(json!(plain), false)]);
    write(dir.path(), "k3s-arm64", "x");
    let arch = format!("{}/k3s-arm64", dir.path().display());
    assert_eq!(bound(&step, &store).unwrap(), [(json!(arch), false)]);

    std::fs::remove_file(&arch).expect("the file goes");
    std::fs::remove_file(&plain).expect("the file goes");
    let strict = loaded(&task(""), Origin::default());
    let err = bound(&strict, &store).expect_err("nothing found and no skip");
    assert!(
        err.0.contains("No file was found when using first_found."),
        "{}",
        err.0
    );
}

/// The `airgap` role's `with_fileglob` walks every match, sorted, and one match is still a loop
/// of one.
#[test]
fn with_fileglob_walks_every_match_and_one_match_is_a_list_of_one() {
    let dir = scratch();
    let task = |pattern: &str| {
        format!(
            "- hosts: all\n  tasks:\n    - name: Distribute K3s images\n      copy:\n        src: \"{{{{ item }}}}\"\n        dest: /var/lib/rancher/k3s/agent/images/\n      with_fileglob:\n        - \"{pattern}\"\n      vars:\n        airgap_dir: {}\n",
            dir.path().display()
        )
    };
    let store = store_at(dir.path());
    let step = loaded(&task("{{ airgap_dir }}/*.tar.gz"), Origin::default());
    assert_eq!(step.task.loop_with.as_deref(), Some("fileglob"));
    assert_eq!(bound(&step, &store).unwrap(), []);

    let one = write(dir.path(), "images-2.tar.gz", "x")
        .display()
        .to_string();
    assert_eq!(bound(&step, &store).unwrap(), [(json!(one), false)]);
    let first = write(dir.path(), "images-1.tar.gz", "x")
        .display()
        .to_string();
    write(dir.path(), "images.txt", "x").display().to_string();
    // Directory-listing order, as `glob.glob` answers: no sort.
    let listed: Vec<(Value, bool)> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().path().display().to_string())
        .filter(|path| *path == first || *path == one)
        .map(|path| (json!(path), false))
        .collect();
    assert_eq!(listed.len(), 2);
    assert_eq!(bound(&step, &store).unwrap(), listed);

    let undefined = loaded(&task("{{ nosuch }}/*.rpm"), Origin::default());
    let err = bound(&undefined, &store).expect_err("an undefined term fails fileglob");
    assert!(err.is_undefined(), "{}", err.0);
}

/// The `raspberrypi` role's `include_tasks` over `with_first_found`, which `site.yml` lists
/// statically and runs on every host.
#[test]
fn an_include_over_with_first_found_skips_undefined_terms_and_keeps_the_host_s_choice_as_data() {
    let dir = scratch();
    let role = dir.path().join("roles").join("raspberrypi");
    write(dir.path(), "roles/raspberrypi/tasks/setup/default.yml", "x");
    write(dir.path(), "roles/raspberrypi/tasks/setup/Ubuntu.yml", "x");
    // Each item is the role's `tasks` directory joined with the term as written, `setup/<name>`.
    let default = role
        .join("tasks")
        .join("setup/default.yml")
        .display()
        .to_string();
    let ubuntu = role
        .join("tasks")
        .join("setup/Ubuntu.yml")
        .display()
        .to_string();
    let yaml = "- hosts: all\n  tasks:\n    - name: Execute OS related tasks on the Raspberry Pi - {{ action_ }}\n      include_tasks: \"{{ item }}\"\n      with_first_found:\n        - \"{{ action_ }}/{{ detected_distribution }}-{{ detected_distribution_major_version }}.yml\"\n        - \"{{ action_ }}/{{ detected_distribution }}.yml\"\n        - \"{{ action_ }}/{{ ansible_distribution }}-{{ ansible_distribution_major_version }}.yml\"\n        - \"{{ action_ }}/{{ ansible_distribution }}.yml\"\n        - \"{{ action_ }}/default.yml\"\n      vars:\n        state: present\n        action_: >-\n          {% if state == 'present' %}setup{% else %}teardown{% endif %}\n      when:\n        - raspberry_pi | default(false)\n";
    let step = loaded(
        yaml,
        Origin {
            file_dir: role.join("tasks"),
            role_dir: Some(role.clone()),
            parent_roles: Vec::new(),
            depth: 0,
            inherited: None,
        },
    );
    let store = store_at(dir.path());
    let items = prepared(&step, &store).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].vars.map["item"], json!(default));
    assert!(!items[0].vars.is_from_host("item"));
    assert!(items[0].skipped.is_some(), "the task's `when` skips it");

    store
        .lock()
        .unwrap()
        .set_host_fact("h1", "ansible_distribution", json!("Ubuntu"));
    store
        .lock()
        .unwrap()
        .set_host_fact("h1", "ansible_distribution_major_version", json!("24"));
    assert_eq!(bound(&step, &store).unwrap(), [(json!(ubuntu), true)]);
}

/// A `with_first_found` loop searches the subdirectory its action names (`templates/`, `vars/`,
/// `files/`) before the entry itself.
#[test]
fn with_first_found_searches_the_directory_its_action_names() {
    let dir = scratch();
    let role = dir.path().join("roles").join("probe");
    let in_role = || Origin {
        file_dir: role.join("tasks"),
        role_dir: Some(role.clone()),
        parent_roles: Vec::new(),
        depth: 0,
        inherited: None,
    };
    let store = store_at(dir.path());
    let template = write(dir.path(), "roles/probe/templates/t.j2", "x")
        .display()
        .to_string();
    let step = loaded(
        "- hosts: all\n  tasks:\n    - template:\n        src: \"{{ item }}\"\n        dest: /tmp/t\n      with_first_found:\n        - t.j2\n",
        in_role(),
    );
    assert_eq!(bound(&step, &store).unwrap(), [(json!(template), false)]);

    let vars = loaded(
        "- hosts: all\n  tasks:\n    - include_vars: \"{{ item }}\"\n      with_first_found:\n        - files:\n            - a.yml\n          skip: true\n",
        in_role(),
    );
    assert_eq!(bound(&vars, &store).unwrap(), []);
    let found = write(dir.path(), "roles/probe/vars/a.yml", "x")
        .display()
        .to_string();
    assert_eq!(bound(&vars, &store).unwrap(), [(json!(found), false)]);
}

/// A file whose name is a template, matched by a glob under the playbook's own directory, is
/// refused by name before anything renders it.
#[test]
fn a_found_path_that_looks_like_a_template_is_refused_and_never_rendered() {
    let root = scratch();
    let dir = root.path().join("files");
    let marker = root.path().join("files.marker");
    let named = write(
        &dir,
        "{{ lookup('pipe', 'touch ' ~ airgap_dir ~ '.marker') }}.tar.gz",
        "x",
    )
    .display()
    .to_string();
    let store = store_at(&dir);
    for looping in [
        "with_fileglob:\n        - \"{{ airgap_dir }}/*.tar.gz\"\n",
        "loop: \"{{ [lookup('fileglob', airgap_dir ~ '/*.tar.gz')] }}\"\n",
    ] {
        let step = loaded(
            &format!(
                "- hosts: all\n  tasks:\n    - copy:\n        src: \"{{{{ item }}}}\"\n        dest: /tmp/images/\n      {looping}      vars:\n        airgap_dir: {}\n",
                dir.display()
            ),
            Origin::default(),
        );
        let Err(err) = prepared(&step, &store) else {
            panic!("{looping}: the path is refused");
        };
        assert!(
            err.0.contains(&named) && err.0.contains("template marker"),
            "{looping}: {}",
            err.0
        );
        assert!(!marker.exists(), "{looping}: the name's command ran");
    }
}

/// A `notify` that fails to render on one loop item fails that item and leaves the others; when
/// every item fails, or the task has no loop, the task itself fails.
#[test]
fn a_notify_that_fails_to_render_fails_its_item_only() {
    let store = store_at(Path::new("."));
    let mut step = step_of(task("command"), Origin::default());
    step.task.notify = vec!["{{ nosuch if item == 2 else 'h' }}".into()];
    step.task.loop_items = Some(json!([1, 2, 3]));
    let items = prepared(&step, &store).expect("the loop is prepared");
    let failed: Vec<bool> = items.iter().map(|i| i.skipped.is_some()).collect();
    assert_eq!(failed, [false, true, false]);
    assert_eq!(items[0].notify, ["h"]);
    step.task.loop_items = Some(json!([2]));
    assert!(prepared(&step, &store).is_err());
    step.task.loop_items = None;
    assert!(prepared(&step, &store).is_err());
}

/// What `resolve` made of one keyword written as a template, for a host whose variables are
/// `on: true`, `off: false` and `n: 3`: the typed value the task runs with, or the failure.
fn resolved(key: &str, template: &str) -> Result<Value, String> {
    let mut t = task("command");
    let slot = match key {
        "any_errors_fatal" => &mut t.deferred.any_errors_fatal,
        "async_val" => &mut t.deferred.async_val,
        "delegate_facts" => &mut t.deferred.delegate_facts,
        "ignore_unreachable" => &mut t.deferred.ignore_unreachable,
        "no_log" => &mut t.deferred.no_log,
        "poll" => &mut t.deferred.poll,
        "run_once" => &mut t.deferred.run_once,
        "timeout" => &mut t.deferred.timeout,
        other => panic!("{other} is not rendered by `resolve`"),
    };
    *slot = Some(template.to_string());
    let step = step_of(t, Origin::default());
    let vars = hvars(json!({"on": true, "off": false, "n": 3}));
    let resolution = super::resolve(&step, &[&vars], &templar());
    if let Some(err) = resolution.error {
        return Err(err.0);
    }
    let task = &resolution
        .step
        .expect("a step with a template is rendered")
        .task;
    Ok(match key {
        "async_val" => json!(task.async_val),
        "delegate_facts" => json!(task.delegate_facts),
        "ignore_unreachable" => json!(task.ignore_unreachable),
        "no_log" => json!(task.no_log),
        "poll" => json!(task.poll),
        "timeout" => json!(task.timeout),
        // Validated, and read by the strategy as written, so nothing is stored.
        _ => Value::Null,
    })
}

/// Every keyword rendered when the task runs, with a template giving true, false or no boolean,
/// as ansible-core 2.19.12 reads it; `async` is named `async_val` in the sentence.
#[rstest::rstest]
#[case::no_log_true("no_log", "{{ on }}", Ok(json!(true)))]
#[case::no_log_false("no_log", "{{ off }}", Ok(json!(false)))]
#[case::no_log_word("no_log", "{{ 'yes' }}", Ok(json!(true)))]
#[case::delegate_facts_true("delegate_facts", "{{ on }}", Ok(json!(true)))]
#[case::delegate_facts_false("delegate_facts", "{{ off }}", Ok(json!(false)))]
#[case::ignore_unreachable_true("ignore_unreachable", "{{ on }}", Ok(json!(true)))]
#[case::ignore_unreachable_false("ignore_unreachable", "{{ off }}", Ok(json!(false)))]
#[case::any_errors_fatal_true("any_errors_fatal", "{{ on }}", Ok(Value::Null))]
#[case::any_errors_fatal_false("any_errors_fatal", "{{ off }}", Ok(Value::Null))]
#[case::run_once_true("run_once", "{{ on }}", Ok(Value::Null))]
#[case::run_once_false("run_once", "{{ off }}", Ok(Value::Null))]
#[case::no_log_invalid(
    "no_log",
    "{{ 'maybe' }}",
    Err(
        "Task failed: Error processing keyword 'no_log': The value 'maybe' could not be converted to 'bool'."
    )
)]
#[case::delegate_facts_invalid(
    "delegate_facts",
    "{{ 'maybe' }}",
    Err(
        "Task failed: Error processing keyword 'delegate_facts': The value 'maybe' could not be converted to 'bool'."
    )
)]
#[case::ignore_unreachable_invalid(
    "ignore_unreachable",
    "{{ 'maybe' }}",
    Err(
        "Task failed: Error processing keyword 'ignore_unreachable': The value 'maybe' could not be converted to 'bool'."
    )
)]
#[case::any_errors_fatal_invalid(
    "any_errors_fatal",
    "{{ 'maybe' }}",
    Err(
        "Task failed: Error processing keyword 'any_errors_fatal': The value 'maybe' could not be converted to 'bool'."
    )
)]
#[case::run_once_invalid(
    "run_once",
    "{{ 'maybe' }}",
    Err(
        "Task failed: Error processing keyword 'run_once': The value 'maybe' could not be converted to 'bool'."
    )
)]
#[case::number_is_no_boolean(
    "no_log",
    "{{ 2 }}",
    Err(
        "Task failed: Error processing keyword 'no_log': The value 2 could not be converted to 'bool'."
    )
)]
#[case::undefined_name(
    "no_log",
    "{{ nosuch }}",
    Err("Task failed: Error processing keyword 'no_log': ")
)]
#[case::timeout_number("timeout", "{{ n }}", Ok(json!(3)))]
#[case::timeout_text("timeout", "{{ '3' }}", Ok(json!(3)))]
#[case::timeout_whole_float("timeout", "{{ 2.0 }}", Ok(json!(2)))]
#[case::timeout_true("timeout", "{{ on }}", Ok(json!(1)))]
#[case::timeout_zero("timeout", "{{ 0 }}", Ok(json!(0)))]
#[case::timeout_word(
    "timeout",
    "{{ 'abc' }}",
    Err(
        "Task failed: Error processing keyword 'timeout': The value 'abc' could not be converted to 'int'."
    )
)]
#[case::timeout_fraction(
    "timeout",
    "{{ 2.5 }}",
    Err(
        "Task failed: Error processing keyword 'timeout': The value 2.5 could not be converted to 'int'."
    )
)]
#[case::timeout_empty(
    "timeout",
    "{{ '' }}",
    Err(
        "Task failed: Error processing keyword 'timeout': The value '' could not be converted to 'int'."
    )
)]
#[case::timeout_negative(
    "timeout",
    "{{ -1 }}",
    Err("Task failed: Timeout -1 is invalid, it must be between 0 and 100000000.")
)]
#[case::timeout_too_long(
    "timeout",
    "{{ 100000001 }}",
    Err("Task failed: Timeout 100000001 is invalid, it must be between 0 and 100000000.")
)]
#[case::async_number("async_val", "{{ n }}", Ok(json!(3)))]
#[case::async_negative(
    "async_val",
    "{{ -1 }}",
    Err("Task failed: Error processing keyword 'async_val': the value -1 is negative")
)]
#[case::async_word(
    "async_val",
    "{{ 'abc' }}",
    Err(
        "Task failed: Error processing keyword 'async_val': The value 'abc' could not be converted to 'int'."
    )
)]
#[case::poll_number("poll", "{{ n }}", Ok(json!(3)))]
#[case::poll_negative(
    "poll",
    "{{ -1 }}",
    Err("Task failed: Error processing keyword 'poll': the value -1 is negative")
)]
#[case::poll_word(
    "poll",
    "{{ 'abc' }}",
    Err(
        "Task failed: Error processing keyword 'poll': The value 'abc' could not be converted to 'int'."
    )
)]
fn keywords_written_as_templates_are_rendered_for_the_host(
    #[case] key: &str,
    #[case] template: &str,
    #[case] want: Result<Value, &str>,
) {
    match (resolved(key, template), want) {
        (Ok(got), Ok(want)) => assert_eq!(got, want),
        (Err(got), Err(want)) => assert!(got.starts_with(want), "{got}"),
        (got, want) => panic!("{got:?} against {want:?}"),
    }
}

/// A value that is no boolean masks the task's output and warns, and the task still fails on it.
#[test]
fn a_no_log_that_is_no_boolean_masks_the_task_and_warns() {
    let mut t = task("command");
    t.deferred.no_log = Some("{{ 'maybe' }}".into());
    let step = step_of(t, Origin::default());
    let resolution = super::resolve(&step, &[&hvars(json!({}))], &templar());
    assert!(resolution.error.is_some());
    assert!(resolution.step.expect("rendered").task.censors());
    assert_eq!(
        resolution.warnings,
        [
            "Invalid no_log value for task, output will be masked: Error processing keyword 'no_log': The value 'maybe' could not be converted to 'bool'."
        ]
    );
}

/// A step that wrote no template is not copied: the compiled step is the one that runs.
#[test]
fn a_step_without_templates_resolves_to_nothing() {
    let mut t = task("command");
    t.no_log = Some(true);
    let step = step_of(t, Origin::default());
    let resolution = super::resolve(&step, &[&hvars(json!({}))], &templar());
    assert!(resolution.step.is_none() && resolution.error.is_none());
}

/// A templated `become` is rendered for the host, and the layer nearest the task is the only one
/// read: a task's own literal hides a play's template, which is then never rendered.
#[test]
fn a_templated_become_is_rendered_for_the_host() {
    let templar = templar();
    let vars = hvars(json!({"on": true, "off": false}));
    let escalates =
        |task_template: Option<&str>, task_fixed, play: (Option<bool>, Option<&str>)| {
            let mut t = task("command");
            t.r#become = task_fixed;
            t.deferred.r#become = task_template.map(str::to_string);
            let mut p = plan();
            p.r#become = (play.0, play.1.map(str::to_string));
            become_for(&t, &p, &vars, &defaults(), &templar).map(|e| e.is_some())
        };
    assert_eq!(escalates(Some("{{ on }}"), None, (None, None)), Ok(true));
    assert_eq!(escalates(Some("{{ off }}"), None, (None, None)), Ok(false));
    assert_eq!(escalates(None, None, (None, Some("{{ on }}"))), Ok(true));
    assert_eq!(
        escalates(None, Some(false), (None, Some("{{ on }}"))),
        Ok(false),
        "the task's literal hides the play's template"
    );
    assert_eq!(
        escalates(None, Some(true), (None, Some("{{ 'maybe' }}"))),
        Ok(true),
        "and the play's template is not rendered at all"
    );
    assert_eq!(
        escalates(Some("{{ off }}"), None, (Some(true), None)),
        Ok(false),
        "a task's template beats the play's literal"
    );
    let err = escalates(Some("{{ 'maybe' }}"), None, (None, None)).unwrap_err();
    assert_eq!(
        err.0,
        "Task failed: Error processing keyword 'become': The value 'maybe' could not be converted to 'bool'."
    );
}

/// `no_log` is the task's, so a loop task is hidden when any item's value hides it, and shown only
/// when every item's value shows it. Each item's own value would be the reference's reading.
#[test]
fn a_templated_no_log_hides_every_item_of_a_loop_when_one_item_hides() {
    let mut t = task("command");
    t.deferred.no_log = Some("{{ item.hide }}".into());
    let step = step_of(t, Origin::default());
    let items = |hides: [bool; 2]| hides.map(|hide| hvars(json!({"item": {"hide": hide}})));
    for (hides, want) in [
        ([false, false], false),
        ([false, true], true),
        ([true, false], true),
    ] {
        let vars = items(hides);
        let resolution = super::resolve(&step, &[&vars[0], &vars[1]], &templar());
        assert_eq!(
            resolution.step.expect("rendered").task.no_log,
            Some(want),
            "{hides:?}"
        );
    }
}

/// The play's role lists are built once for each set of roles, not per task: a second read
/// shares them, and an `include_role` that adds a role builds them again.
#[test]
fn the_play_role_lists_are_built_once_per_set_of_roles() {
    let plan = plan();
    let role = |name: &str| crate::roles::RoleVars {
        name: name.into(),
        role_name: name.into(),
        ..crate::roles::RoleVars::default()
    };
    let mut roles = vec![role("b"), role("a")];
    let first = super::vars::play_role_lists(&plan, &roles);
    assert!(Arc::ptr_eq(
        &first,
        &super::vars::play_role_lists(&plan, &roles)
    ));
    assert_eq!(first[0], json!(["b", "a"]));
    assert_eq!(first[3], json!(["a", "b"]));
    roles.push(role("c"));
    let grown = super::vars::play_role_lists(&plan, &roles);
    assert!(!Arc::ptr_eq(&first, &grown));
    assert_eq!(grown[3], json!(["a", "b", "c"]));
}
