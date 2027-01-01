// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::dirs::home;

/// Every sample here is expected to parse; `forks` and `timeout` are the only keys that
/// can refuse, and the tests that exercise those call `parse` directly.
fn cfg(text: &str, base: &str) -> Config {
    parse(text, Path::new(base), "ansible.cfg").expect("the sample parses")
}

/// Cross-host batching is off unless a `[volant] batching` line asks for it, and that section
/// leaves `[defaults]` undisturbed.
#[test]
fn the_volant_section_carries_the_batching_switch() {
    assert!(!Config::default().batching, "the strict linear by default");
    assert!(!cfg("[defaults]\nforks = 3\n", ".").batching);
    assert!(cfg("[volant]\nbatching = true\n", ".").batching);
    assert!(cfg("[volant]\nbatching = 1\n", ".").batching);
    assert!(!cfg("[volant]\nbatching = no\n", ".").batching);
    assert!(!cfg("[volant]\nbatching = 0\n", ".").batching);
    assert!(!cfg("[volant]\nbatching = maybe\n", ".").batching);
    // An unknown key in the section is passed over, and the section does not swallow the
    // one behind it.
    let c = cfg(
        "[volant]\nbatching = yes\nsomething_else = 4\n[defaults]\nforks = 9\n",
        ".",
    );
    assert!(c.batching);
    assert_eq!(c.forks, 9);
}

/// A reference setting takes every spelling `boolean()` does, and any other word is false.
#[rstest::rstest]
fn reference_switches_read_the_spellings_of_the_reference(
    #[values("1", "y", "t", "Yes", "on", "TRUE", "1.0", "0", "n", "maybe", "")] word: &str,
) {
    let on = !["0", "n", "maybe", ""].contains(&word);
    let c = cfg(
        &format!(
            "[defaults]\nforce_handlers = {word}\nshow_custom_stats = {word}\n\
             [privilege_escalation]\nbecome = {word}\n"
        ),
        ".",
    );
    assert_eq!(
        (c.force_handlers, c.show_custom_stats, c.r#become),
        (on, on, on)
    );
}

/// What `volant shadow status` wants of a playbook: 5 clean replays and 90% of its tasks by
/// default, read from `[volant]`, and a value it cannot read refused.
#[test]
fn the_volant_section_carries_the_shadow_thresholds() {
    let c = Config::default();
    assert_eq!((c.shadow_runs, c.shadow_coverage), (5, 900));
    let c = cfg(
        "[volant]
shadow_runs = 3
shadow_coverage = 0.75
",
        ".",
    );
    assert_eq!((c.shadow_runs, c.shadow_coverage), (3, 750));
    for bad in [
        "shadow_runs = 0",
        "shadow_runs = many",
        "shadow_coverage = 1.5",
        "shadow_coverage = x",
    ] {
        let err = parse(
            &format!(
                "[volant]
{bad}
"
            ),
            Path::new("."),
            "ansible.cfg",
        )
        .unwrap_err();
        assert!(err.to_string().contains("VOLANT_SHADOW_"), "{bad}: {err}");
    }
}

/// Natives are on unless the section or the environment turns them off, and a value that is no
/// switch is refused rather than read as one.
#[test]
fn the_volant_section_carries_the_native_modules_switch() {
    let mut env = crate::testing::Env::hold();
    assert!(
        cfg(
            "[defaults]
forks = 3
",
            "."
        )
        .native_modules
    );
    assert!(
        !cfg(
            "[volant]
native_modules = false
",
            "."
        )
        .native_modules
    );
    assert!(
        !cfg(
            "[volant]
native_modules = 0
",
            "."
        )
        .native_modules
    );
    assert!(
        cfg(
            "[volant]
native_modules = yes
",
            "."
        )
        .native_modules
    );
    let err = parse(
        "[volant]
native_modules = maybe
",
        Path::new("."),
        "/etc/x/ansible.cfg",
    )
    .unwrap_err();
    assert_eq!(crate::stats::error_code(&err), 5, "{err:#}");
    assert_eq!(
        format!("{err:#}"),
        "Config 'VOLANT_NATIVE_MODULES' from '/etc/x/ansible.cfg' has an invalid value: Invalid value provided for 'boolean': 'maybe'"
    );

    let saved_config = std::env::var("ANSIBLE_CONFIG").ok();
    env.set("ANSIBLE_CONFIG", "/nonexistent/volant/ansible.cfg");
    env.set("VOLANT_NATIVE_MODULES", "0");

    assert!(!Config::load().unwrap().native_modules);
    env.set("VOLANT_NATIVE_MODULES", "maybe");
    let err = Config::load().unwrap_err();
    assert!(
        format!("{err:#}").contains("from 'env: VOLANT_NATIVE_MODULES'"),
        "{err:#}"
    );
    env.remove("VOLANT_NATIVE_MODULES");
    assert!(Config::load().unwrap().native_modules);
    match saved_config {
        Some(v) => env.set("ANSIBLE_CONFIG", v),
        None => env.remove("ANSIBLE_CONFIG"),
    }
}

#[test]
fn the_vault_settings_come_from_the_file_and_the_environment() {
    let mut env = crate::testing::Env::hold();
    let c = cfg(
        "[defaults]
vault_password_file = pw
vault_identity_list = a@x, b@prompt
vault_encrypt_identity = b
",
        "/etc/x",
    );
    assert_eq!(c.vault_encrypt_identity.as_deref(), Some("b"));
    assert_eq!(c.vault_password_file, Some(PathBuf::from("/etc/x/pw")));
    assert_eq!(c.vault_identity_list, ["a@x", "b@prompt"]);
    if let Some(home) = home() {
        let c = cfg(
            "[defaults]
vault_password_file = ~/.vault_pass
",
            "/etc/x",
        );
        assert_eq!(c.vault_password_file, Some(home.join(".vault_pass")));
    }

    let saved_config = std::env::var("ANSIBLE_CONFIG").ok();
    env.set("ANSIBLE_CONFIG", "/nonexistent/volant/ansible.cfg");
    env.set("ANSIBLE_VAULT_PASSWORD_FILE", "/v/pw");
    env.set("ANSIBLE_VAULT_IDENTITY_LIST", "x@pw1, y@prompt");
    env.set("ANSIBLE_VAULT_ENCRYPT_IDENTITY", "y");

    let c = Config::load().unwrap();
    assert_eq!(c.vault_password_file, Some(PathBuf::from("/v/pw")));
    assert_eq!(c.vault_identity_list, ["x@pw1", "y@prompt"]);
    assert_eq!(c.vault_encrypt_identity.as_deref(), Some("y"));
    env.remove("ANSIBLE_VAULT_ENCRYPT_IDENTITY");
    env.remove("ANSIBLE_VAULT_PASSWORD_FILE");
    env.remove("ANSIBLE_VAULT_IDENTITY_LIST");
    match saved_config {
        Some(v) => env.set("ANSIBLE_CONFIG", v),
        None => env.remove("ANSIBLE_CONFIG"),
    }
}

/// Connection sharing is on unless the section turns it off; the two keys of the section
/// are read independently of each other.
#[test]
fn the_volant_section_can_turn_connection_sharing_off() {
    let mut env = crate::testing::Env::hold();
    assert!(cfg("[defaults]\nforks = 3\n", ".").ssh_control_master);
    assert!(!cfg("[volant]\nssh_control_master = 0\n", ".").ssh_control_master);
    assert!(!cfg("[volant]\nssh_control_master = false\n", ".").ssh_control_master);
    let c = cfg("[volant]\nbatching = yes\nssh_control_master = no\n", ".");
    assert!(c.batching && !c.ssh_control_master);
    assert!(cfg("[volant]\nssh_control_master = maybe\n", ".").ssh_control_master);

    let saved_config = std::env::var("ANSIBLE_CONFIG").ok();
    env.set("ANSIBLE_CONFIG", "/nonexistent/volant/ansible.cfg");
    env.set("VOLANT_SSH_CONTROL_MASTER", "0");

    assert!(!Config::load().unwrap().ssh_control_master);
    env.remove("VOLANT_SSH_CONTROL_MASTER");
    assert!(Config::load().unwrap().ssh_control_master);
    match saved_config {
        Some(v) => env.set("ANSIBLE_CONFIG", v),
        None => env.remove("ANSIBLE_CONFIG"),
    }
}

/// `show_task_path_on_failure` is a callback option: `y`, `t` and `1` are true in any case, every
/// other word is false, and a variable that is set wins over the file, empty or not.
#[test]
fn the_failure_path_switch_reads_the_spellings_of_the_reference() {
    let mut env = crate::testing::Env::hold();
    assert!(!Config::default().show_task_path_on_failure);
    for (word, on) in [
        ("true", true),
        ("TRUE", true),
        ("Yes", true),
        ("on", true),
        ("y", true),
        ("t", true),
        ("1", true),
        ("false", false),
        ("no", false),
        ("0", false),
        ("2", false),
        ("maybe", false),
    ] {
        let text = format!("[defaults]\nshow_task_path_on_failure = {word}\n");
        assert_eq!(cfg(&text, ".").show_task_path_on_failure, on, "{word}");
    }
    let saved_config = std::env::var("ANSIBLE_CONFIG").ok();
    let dir = std::env::temp_dir().join(format!("volant-taskpath-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch dir");
    let file = dir.join("ansible.cfg");
    std::fs::write(&file, "[defaults]\nshow_task_path_on_failure = true\n").expect("the file");
    env.set("ANSIBLE_CONFIG", &file);
    assert!(Config::load().unwrap().show_task_path_on_failure);
    for (word, on) in [("no", false), ("", false), ("maybe", false), ("T", true)] {
        env.set("ANSIBLE_SHOW_TASK_PATH_ON_FAILURE", word);
        assert_eq!(
            Config::load().unwrap().show_task_path_on_failure,
            on,
            "{word:?}"
        );
    }
    env.remove("ANSIBLE_SHOW_TASK_PATH_ON_FAILURE");
    match saved_config {
        Some(v) => env.set("ANSIBLE_CONFIG", v),
        None => env.remove("ANSIBLE_CONFIG"),
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn defaults_section_is_read_and_paths_are_anchored() {
    let c = cfg(
        "[defaults]\ninventory = hosts.ini, other\ntimeout = 3\n[ssh_connection]\ntimeout = 99\n",
        "/etc/x",
    );
    assert_eq!(
        c.inventory,
        [
            PathBuf::from("/etc/x/hosts.ini"),
            PathBuf::from("/etc/x/other")
        ]
    );
    assert_eq!(c.timeout, Duration::from_secs(3));
}

/// A `roles_path` entry comes out absolute with `.` and `..` folded out, as `os.path.abspath`
/// leaves it in ansible-core 2.19.12; the role search and `ansible_search_path` are built from it.
#[rstest::rstest]
#[case::dot_slash("./roles", "/etc/x/roles")]
#[case::bare("roles", "/etc/x/roles")]
#[case::parent("../shared/./roles", "/etc/shared/roles")]
#[case::doubled("a//b/../c", "/etc/x/a/c")]
#[case::absolute("/abs/./r/", "/abs/r")]
fn a_roles_path_entry_is_absolute_and_folded(#[case] entry: &str, #[case] expected: &str) {
    let c = cfg(&format!("[defaults]\nroles_path = {entry}\n"), "/etc/x");
    assert_eq!(c.roles_path, [crate::testing::native(expected)]);
}

#[test]
fn the_connection_keys_are_read_with_ansibles_boolean_spellings() {
    let c = cfg(
        "[defaults]\nremote_user = ops\nprivate_key_file = keys/id\nhost_key_checking = no\nremote_tmp = /var/tmp/v\n",
        "/etc/x",
    );
    assert_eq!(c.remote_user.as_deref(), Some("ops"));
    assert_eq!(c.private_key_file, Some(PathBuf::from("/etc/x/keys/id")));
    assert!(!c.host_key_checking);
    assert_eq!(c.remote_tmp, "/var/tmp/v");
    assert!(
        cfg("[defaults]\nhost_key_checking = True\n", ".").host_key_checking,
        "checking is on by default and True keeps it on"
    );
    assert!(
        cfg("[defaults]\nhost_key_checking = maybe\n", ".").host_key_checking,
        "an unreadable value leaves the safe default alone"
    );
}

#[test]
fn keep_remote_files_is_read_from_the_file() {
    assert!(!cfg("", ".").keep_remote_files);
    assert!(cfg("[defaults]\nkeep_remote_files = yes\n", ".").keep_remote_files);
}

/// `ANSIBLE_REMOTE_TMP=` used to be taken at face value, and an empty remote path makes
/// the agent's cache directory impossible to create. The file arm already refused it.
#[test]
fn a_blank_remote_tmp_is_refused_wherever_it_comes_from() {
    let mut env = crate::testing::Env::hold();
    assert_eq!(
        cfg("[defaults]\nremote_tmp =   \n", ".").remote_tmp,
        DEFAULT_REMOTE_TMP
    );
    let saved_config = std::env::var("ANSIBLE_CONFIG").ok();
    let saved_tmp = std::env::var("ANSIBLE_REMOTE_TMP").ok();
    env.set("ANSIBLE_CONFIG", "/nonexistent/volant/ansible.cfg");
    env.set("ANSIBLE_REMOTE_TMP", "   ");

    assert_eq!(Config::load().unwrap().remote_tmp, DEFAULT_REMOTE_TMP);
    env.set("ANSIBLE_REMOTE_TMP", "/var/tmp/v");
    assert_eq!(Config::load().unwrap().remote_tmp, "/var/tmp/v");
    match saved_config {
        Some(v) => env.set("ANSIBLE_CONFIG", v),
        None => env.remove("ANSIBLE_CONFIG"),
    }
    match saved_tmp {
        Some(v) => env.set("ANSIBLE_REMOTE_TMP", v),
        None => env.remove("ANSIBLE_REMOTE_TMP"),
    }
}

/// A zero or negative setting reaches the caller as zero, and a non-number is refused with the
/// reference's code 5.
#[test]
fn an_integer_setting_is_read_or_refused_with_the_reference_s_code() {
    assert_eq!(cfg("[defaults]\nforks = 12\n", ".").forks, 12);
    assert_eq!(cfg("[defaults]\nforks = 0\n", ".").forks, 0);
    assert_eq!(
        cfg("[defaults]\nforks = -1\n", ".").forks,
        0,
        "a negative value reaches the startup refusal like a literal zero"
    );
    for (text, name) in [
        ("[defaults]\nforks = many\n", "DEFAULT_FORKS"),
        ("[defaults]\ntimeout = abc\n", "DEFAULT_TIMEOUT"),
    ] {
        let err = parse(text, Path::new("."), "/etc/x/ansible.cfg").unwrap_err();
        assert_eq!(crate::stats::error_code(&err), 5, "{text}");
        let shown = format!("{err:#}");
        assert!(
            shown.contains(&format!(
                "Config '{name}' from '/etc/x/ansible.cfg' has an invalid value"
            )),
            "{shown}"
        );
        assert!(
            shown.contains("Invalid value provided for 'integer'"),
            "{shown}"
        );
    }
}

/// A negative connection timeout is refused rather than clamped, from the file and from the
/// environment alike.
#[test]
fn a_negative_timeout_is_refused_rather_than_clamped_to_no_limit() {
    assert_eq!(
        cfg("[defaults]\ntimeout = 7\n", ".").timeout,
        Duration::from_secs(7)
    );
    let err = parse(
        "[defaults]\ntimeout = -1\n",
        Path::new("."),
        "/etc/x/ansible.cfg",
    )
    .unwrap_err();
    assert_eq!(crate::stats::error_code(&err), 2, "{err:#}");
    let shown = format!("{err:#}");
    assert!(shown.contains("must be >= 0, got -1"), "{shown}");
    assert!(shown.contains("/etc/x/ansible.cfg"), "{shown}");
}

/// The same two settings from the environment are refused the same way, naming the variable as
/// the origin.
#[test]
fn the_environment_arm_refuses_a_non_integer_the_same_way() {
    let mut env = crate::testing::Env::hold();
    let saved_config = std::env::var("ANSIBLE_CONFIG").ok();
    let saved_forks = std::env::var("ANSIBLE_FORKS").ok();
    let saved_timeout = std::env::var("ANSIBLE_TIMEOUT").ok();
    env.set("ANSIBLE_CONFIG", "/nonexistent/volant/ansible.cfg");
    env.set("ANSIBLE_FORKS", "-1");

    assert_eq!(Config::load().unwrap().forks, 0);
    env.set("ANSIBLE_FORKS", "3");
    assert_eq!(Config::load().unwrap().forks, 3);
    env.set("ANSIBLE_FORKS", "abc");
    let err = Config::load().unwrap_err();
    assert_eq!(crate::stats::error_code(&err), 5);
    assert!(
        format!("{err:#}").contains("from 'env: ANSIBLE_FORKS'"),
        "{err:#}"
    );
    env.set("ANSIBLE_FORKS", "3");
    env.set("ANSIBLE_TIMEOUT", "abc");

    let err = Config::load().unwrap_err();
    assert_eq!(crate::stats::error_code(&err), 5);
    assert!(
        format!("{err:#}").contains("Config 'DEFAULT_TIMEOUT' from 'env: ANSIBLE_TIMEOUT'"),
        "{err:#}"
    );
    env.set("ANSIBLE_TIMEOUT", "9");

    assert_eq!(Config::load().unwrap().timeout, Duration::from_secs(9));
    match saved_config {
        Some(v) => env.set("ANSIBLE_CONFIG", v),
        None => env.remove("ANSIBLE_CONFIG"),
    }
    match saved_forks {
        Some(v) => env.set("ANSIBLE_FORKS", v),
        None => env.remove("ANSIBLE_FORKS"),
    }
    match saved_timeout {
        Some(v) => env.set("ANSIBLE_TIMEOUT", v),
        None => env.remove("ANSIBLE_TIMEOUT"),
    }
}

#[test]
fn the_privilege_escalation_section_is_read_and_stays_out_of_defaults() {
    let c = cfg(
        "[defaults]\nbecome_user = ignored\n[privilege_escalation]\nbecome = yes\nbecome_user = deploy\nbecome_method = sudo\n",
        ".",
    );
    assert!(c.r#become);
    assert_eq!(c.become_user, "deploy");
    assert_eq!(c.become_method, "sudo");
    let c = cfg("[privilege_escalation]\nbecome_method = su\n", ".");
    assert_eq!(
        c.become_method, "su",
        "kept as written so the escalation check can refuse it by name"
    );
    let c = cfg(
        "[privilege_escalation]\nbecome_exe = /usr/bin/sudo\nbecome_flags = -E\n",
        ".",
    );
    assert_eq!(c.become_exe.as_deref(), Some("/usr/bin/sudo"));
    assert_eq!(c.become_flags.as_deref(), Some("-E"));
    let c = cfg("[privilege_escalation]\nbecome_method =\n", ".");
    assert_eq!(
        c.become_method, DEFAULT_BECOME_METHOD,
        "a blank line asks for nothing and must not refuse every escalated run"
    );
    let c = cfg("[defaults]\nforks = 7\n", ".");
    assert_eq!(
        (c.forks, c.r#become, c.become_user.as_str()),
        (7, false, DEFAULT_BECOME_USER),
        "a file with no escalation section escalates nothing"
    );
}

#[test]
fn missing_values_keep_defaults() {
    assert_eq!(cfg("[defaults]\n", "."), Config::default());
    assert_eq!(cfg("", "."), Config::default());
}

#[test]
fn the_inventory_section_feeds_the_plugin_chain() {
    let c = cfg(
        "[inventory]\nenable_plugins = ini, host_list\nignore_extensions = .ini\n\
             ignore_patterns = ^sub, 30\nunparsed_is_failed = yes\nany_unparsed_is_failed = 1\n\
             export = true\n",
        ".",
    );
    let p = &c.inventory_plugins;
    assert_eq!(p.enabled, ["ini", "host_list"]);
    assert_eq!(p.ignore_extensions, [".ini"]);
    assert_eq!(p.ignore_patterns, ["^sub", "30"]);
    assert!(p.unparsed_is_failed && p.any_unparsed_is_failed && p.export);
    let base = std::env::temp_dir();
    let bad = parse("[inventory]\nunparsed_is_failed = maybe\n", &base, "x.cfg");
    assert!(bad.is_err(), "a bad boolean is refused");
}

/// `[volant] runtime` takes its three words, `auto` when absent, and refuses any other.
#[rstest::rstest]
#[case::absent("[defaults]\nforks = 3\n", Ok(crate::runtime::Mode::Auto))]
#[case::auto("[volant]\nruntime = auto\n", Ok(crate::runtime::Mode::Auto))]
#[case::managed("[volant]\nruntime = managed\n", Ok(crate::runtime::Mode::Managed))]
#[case::system("[volant]\nruntime = system\n", Ok(crate::runtime::Mode::System))]
#[case::other(
    "[volant]\nruntime = venv\n",
    Err("from 'ansible.cfg' has an invalid value: 'venv'; expected one of auto, managed, system")
)]
fn the_volant_section_picks_the_runtime(
    #[case] text: &str,
    #[case] expected: Result<crate::runtime::Mode, &str>,
) {
    match (parse(text, Path::new("."), "ansible.cfg"), expected) {
        (Ok(config), Ok(mode)) => assert_eq!(config.runtime, mode),
        (Err(err), Err(says)) => {
            assert_eq!(crate::stats::error_code(&err), 5, "{err:#}");
            assert!(format!("{err:#}").contains(says), "{err:#}");
        }
        (got, expected) => panic!("got {:?}, expected {expected:?}", got.map(|c| c.runtime)),
    }
}

/// `VOLANT_RUNTIME` wins over the file and is refused the same way.
#[test]
fn volant_runtime_in_the_environment_sets_the_mode() {
    let mut env = crate::testing::Env::hold();
    env.set("ANSIBLE_CONFIG", "/nonexistent/volant/ansible.cfg");
    env.set("VOLANT_RUNTIME", "managed");

    assert_eq!(
        Config::load().unwrap().runtime,
        crate::runtime::Mode::Managed
    );
    env.set("VOLANT_RUNTIME", "maybe");
    let err = Config::load().unwrap_err();
    assert!(
        format!("{err:#}").contains("from 'env: VOLANT_RUNTIME'"),
        "{err:#}"
    );
    env.remove("VOLANT_RUNTIME");
    assert_eq!(Config::load().unwrap().runtime, crate::runtime::Mode::Auto);
}

/// `find` against `find_ini_config_file` of ansible-core 2.19.12: only the world-write bit of
/// the working directory skips it, and the warning is dropped when `ANSIBLE_CONFIG` named a file.
#[cfg(unix)]
#[rstest::rstest]
#[case::plain_directory(0o755, "file", "none", true, true, "cwd", false)]
#[case::group_writable(0o770, "file", "none", true, true, "cwd", false)]
#[case::world_writable(0o777, "file", "none", true, true, "home", true)]
#[case::world_bit_alone(0o703, "file", "none", true, true, "home", true)]
#[case::sticky_does_not_exempt(0o1777, "file", "none", true, true, "home", true)]
#[case::falls_to_system(0o777, "file", "none", false, true, "system", true)]
#[case::nothing_else(0o777, "file", "none", false, false, "none", true)]
#[case::no_file_no_warning(0o777, "none", "none", true, true, "home", false)]
#[case::dangling_link_is_no_file(0o777, "dangling", "none", true, true, "home", false)]
#[case::link_to_a_file_counts(0o777, "link", "none", true, true, "home", true)]
#[case::link_in_a_plain_directory(0o755, "link", "none", true, true, "cwd", false)]
#[case::env_file_wins_and_is_quiet(0o777, "file", "file", true, true, "env", false)]
#[case::env_file_in_a_plain_directory(0o755, "file", "file", true, true, "env", false)]
#[case::env_directory(0o755, "file", "directory", true, true, "directory", false)]
#[case::env_empty(0o755, "file", "empty", true, true, "cwd", false)]
#[case::env_empty_reads_a_writable_directory(0o777, "file", "empty", true, true, "cwd", false)]
#[case::env_without_a_file(0o755, "file", "gone", true, true, "cwd", false)]
#[case::env_without_a_file_warns(0o777, "file", "gone", true, true, "home", true)]
fn the_working_directory_is_a_source_unless_world_writable(
    #[case] mode: u32,
    #[case] in_cwd: &str,
    #[case] explicit: &str,
    #[case] home_has: bool,
    #[case] system_has: bool,
    #[case] source: &str,
    #[case] skipped: bool,
) {
    use std::os::unix::fs::PermissionsExt as _;
    let root = tempfile::tempdir().unwrap();
    let dir = |name: &str| {
        let path = root.path().join(name);
        std::fs::create_dir(&path).unwrap();
        path
    };
    let (cwd, home, other) = (dir("cwd"), dir("home"), dir("other"));
    let system = root.path().join("system.cfg");
    let env_file = other.join("env.cfg");
    std::fs::write(&env_file, "").unwrap();
    std::fs::write(other.join("ansible.cfg"), "").unwrap();
    match in_cwd {
        "file" => std::fs::write(cwd.join("ansible.cfg"), "").unwrap(),
        "link" => std::os::unix::fs::symlink(&env_file, cwd.join("ansible.cfg")).unwrap(),
        "dangling" => {
            std::os::unix::fs::symlink(other.join("gone"), cwd.join("ansible.cfg")).unwrap();
        }
        _ => {}
    }
    if home_has {
        std::fs::write(home.join(".ansible.cfg"), "").unwrap();
    }
    if system_has {
        std::fs::write(&system, "").unwrap();
    }
    let explicit = match explicit {
        "file" => Some(env_file.clone()),
        "directory" => Some(other.clone()),
        "empty" => Some(PathBuf::new()),
        "gone" => Some(other.join("gone")),
        _ => None,
    };
    std::fs::set_permissions(&cwd, std::fs::Permissions::from_mode(mode)).unwrap();
    let found = locate::find(
        explicit.as_deref().map(Path::as_os_str),
        &cwd,
        Some(&home),
        &system,
    );
    std::fs::set_permissions(&cwd, std::fs::Permissions::from_mode(0o755)).unwrap();
    let expected = match source {
        "cwd" => Some(cwd.join("ansible.cfg")),
        "home" => Some(home.join(".ansible.cfg")),
        "system" => Some(system),
        "env" => Some(env_file),
        "directory" => Some(other.join("ansible.cfg")),
        _ => None,
    };
    assert_eq!(found.path, expected, "the file read");
    assert_eq!(found.skipped, skipped, "the warning");
}

/// A working directory that cannot be read is no source and draws no warning, as in the
/// reference, which catches the `OSError` and goes on.
#[test]
fn a_working_directory_that_is_gone_is_skipped_without_a_warning() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(home.join(".ansible.cfg"), "").unwrap();
    let found = locate::find(
        None,
        &root.path().join("gone"),
        Some(&home),
        &root.path().join("none"),
    );
    assert_eq!(found.path, Some(home.join(".ansible.cfg")));
    assert!(!found.skipped);
}

/// The warning is the reference's, word for word.
#[test]
fn the_world_writable_warning_is_the_references() {
    assert_eq!(
        locate::world_writable_warning(Path::new("/tmp/x")),
        "Ansible is being run in a world writable directory (/tmp/x), ignoring it as an \
         ansible.cfg source. For more information see \
         https://docs.ansible.com/ansible/devel/reference_appendices/config.html#cfg-in-world-writable-dir"
    );
}

/// A directory whose mode cannot be read counts as world-writable, so it is no source.
#[cfg(unix)]
#[test]
fn a_directory_that_is_gone_counts_as_world_writable() {
    let dir = tempfile::tempdir().unwrap();
    assert!(is_world_writable(&dir.path().join("gone")));
}

/// `[volant] host_named_paths` takes its three words, `allow` when absent, and refuses any other
/// with the key, the words and the value.
#[rstest::rstest]
#[case::absent("[defaults]\nforks = 3\n", Ok(HostNamedPaths::Allow))]
#[case::allow("[volant]\nhost_named_paths = allow\n", Ok(HostNamedPaths::Allow))]
#[case::contained(
    "[volant]\nhost_named_paths = contained\n",
    Ok(HostNamedPaths::Contained)
)]
#[case::refuse("[volant]\nhost_named_paths = refuse\n", Ok(HostNamedPaths::Refuse))]
#[case::spaced("[volant]\nhost_named_paths =  refuse \n", Ok(HostNamedPaths::Refuse))]
#[case::other(
    "[volant]\nhost_named_paths = sometimes\n",
    Err(
        "Config 'VOLANT_HOST_NAMED_PATHS' from 'ansible.cfg' has an invalid value: 'sometimes'; expected one of allow, contained, refuse"
    )
)]
#[case::capitalised(
    "[volant]\nhost_named_paths = Allow\n",
    Err("has an invalid value: 'Allow'; expected one of allow, contained, refuse")
)]
#[case::empty(
    "[volant]\nhost_named_paths =\n",
    Err("has an invalid value: ''; expected one of allow, contained, refuse")
)]
#[case::wrong_section("[defaults]\nhost_named_paths = refuse\n", Ok(HostNamedPaths::Allow))]
fn the_volant_section_picks_how_a_host_named_source_is_read(
    #[case] text: &str,
    #[case] expected: Result<HostNamedPaths, &str>,
) {
    match (parse(text, Path::new("."), "ansible.cfg"), expected) {
        (Ok(config), Ok(mode)) => assert_eq!(config.host_named_paths, mode),
        (Err(err), Err(says)) => {
            assert_eq!(crate::stats::error_code(&err), 5, "{err:#}");
            assert!(format!("{err:#}").contains(says), "{err:#}");
        }
        (got, expected) => panic!(
            "got {:?}, expected {expected:?}",
            got.map(|c| c.host_named_paths)
        ),
    }
}

/// `VOLANT_HOST_NAMED_PATHS` wins over the file and is refused the same way.
#[test]
fn volant_host_named_paths_in_the_environment_sets_the_mode() {
    let mut env = crate::testing::Env::hold();
    env.set("ANSIBLE_CONFIG", "/nonexistent/volant/ansible.cfg");
    env.set("VOLANT_HOST_NAMED_PATHS", "contained");

    assert_eq!(
        Config::load().unwrap().host_named_paths,
        HostNamedPaths::Contained
    );
    env.set("VOLANT_HOST_NAMED_PATHS", "maybe");
    let err = Config::load().unwrap_err();
    assert!(
        format!("{err:#}").contains(
            "Config 'VOLANT_HOST_NAMED_PATHS' from 'env: VOLANT_HOST_NAMED_PATHS' has an invalid value: 'maybe'; expected one of allow, contained, refuse"
        ),
        "{err:#}"
    );
    env.remove("VOLANT_HOST_NAMED_PATHS");
    assert_eq!(
        Config::load().unwrap().host_named_paths,
        HostNamedPaths::Allow
    );
}

/// `text`, written for Unix, as the same setting is written on this platform: on Windows the
/// entries are separated by `;` and `/srv` and `/` are on the current drive.
fn on_platform(text: &str) -> String {
    if !cfg!(windows) {
        return text.to_string();
    }
    let root = crate::testing::native_text("/");
    let mut text = text.replace("colon-separated", crate::dirs::LIST_KIND);
    for (unix, windows) in [
        (" : ", " ; "),
        ("::", ";;"),
        (":~", ";~"),
        (":/srv", ";/srv"),
    ] {
        text = text.replace(unix, windows);
    }
    text.replace("/srv", &format!("{root}srv"))
        .replace("= /\n", &format!("= {root}\n"))
        .replace("'/'", &format!("'{root}'"))
}

/// `[volant] host_named_dest_dirs` is a colon-separated list of absolute directories, unset when
/// absent and empty when blank, and refuses any other entry with the key, the value and the entry.
#[rstest::rstest]
#[case::absent("[defaults]\nforks = 3\n", Ok(None))]
#[case::one("[volant]\nhost_named_dest_dirs = /srv/fetch\n", Ok(Some(vec!["/srv/fetch"])))]
#[case::two(
    "[volant]\nhost_named_dest_dirs = /srv/a : /srv/b/\n",
    Ok(Some(vec!["/srv/a", "/srv/b/"]))
)]
#[case::blank("[volant]\nhost_named_dest_dirs =\n", Ok(Some(vec![])))]
#[case::wrong_section("[defaults]\nhost_named_dest_dirs = /srv/a\n", Ok(None))]
#[case::relative(
    "[volant]\nhost_named_dest_dirs = fetch\n",
    Err(
        "has an invalid value: 'fetch'; expected a colon-separated list of absolute directories (entry 'fetch' is not an absolute path)"
    )
)]
#[case::tilde(
    "[volant]\nhost_named_dest_dirs = /srv/a:~/fetch\n",
    Err("(entry '~/fetch' is not an absolute path)")
)]
#[case::dotdot(
    "[volant]\nhost_named_dest_dirs = /srv/a/../b\n",
    Err("(entry '/srv/a/../b' has a '..' component)")
)]
#[case::empty_entry(
    "[volant]\nhost_named_dest_dirs = /srv/a::/srv/b\n",
    Err("(entry '' is empty)")
)]
#[case::root(
    "[volant]\nhost_named_dest_dirs = /\n",
    Err("(entry '/' is the root directory)")
)]
fn the_volant_section_names_the_directories_a_host_named_dest_may_use(
    #[case] text: &str,
    #[case] expected: Result<Option<Vec<&str>>, &str>,
) {
    match (
        parse(&on_platform(text), Path::new("/base"), "ansible.cfg"),
        expected,
    ) {
        (Ok(config), Ok(dirs)) => {
            let want: Option<Vec<PathBuf>> = dirs.map(|dirs| {
                dirs.into_iter()
                    .map(|dir| PathBuf::from(on_platform(dir)))
                    .collect()
            });
            assert_eq!(config.host_named_dest_dirs, want);
        }
        (Err(err), Err(says)) => {
            assert_eq!(crate::stats::error_code(&err), 5, "{err:#}");
            let said = format!("{err:#}");
            assert!(said.contains("Config 'VOLANT_HOST_NAMED_DEST_DIRS' from 'ansible.cfg'"));
            assert!(said.contains(&on_platform(says)), "{said}");
        }
        (got, expected) => panic!(
            "got {:?}, expected {expected:?}",
            got.map(|c| c.host_named_dest_dirs)
        ),
    }
}

/// `VOLANT_HOST_NAMED_DEST_DIRS` replaces the file's list and is refused the same way.
#[test]
fn volant_host_named_dest_dirs_in_the_environment_sets_the_list() {
    let mut env = crate::testing::Env::hold();
    env.set("ANSIBLE_CONFIG", "/nonexistent/volant/ansible.cfg");
    env.set("VOLANT_HOST_NAMED_DEST_DIRS", on_platform("/srv/a:/srv/b"));

    assert_eq!(
        Config::load().unwrap().host_named_dest_dirs,
        Some(vec![
            PathBuf::from(on_platform("/srv/a")),
            PathBuf::from(on_platform("/srv/b"))
        ])
    );
    env.set("VOLANT_HOST_NAMED_DEST_DIRS", "");
    assert_eq!(
        Config::load().unwrap().host_named_dest_dirs,
        Some(Vec::new())
    );
    env.set("VOLANT_HOST_NAMED_DEST_DIRS", "rel");
    let err = Config::load().unwrap_err();
    assert!(
        format!("{err:#}").contains(&on_platform(
            "Config 'VOLANT_HOST_NAMED_DEST_DIRS' from 'env: VOLANT_HOST_NAMED_DEST_DIRS' has an invalid value: 'rel'; expected a colon-separated list of absolute directories (entry 'rel' is not an absolute path)"
        )),
        "{err:#}"
    );
    env.remove("VOLANT_HOST_NAMED_DEST_DIRS");
    assert_eq!(Config::load().unwrap().host_named_dest_dirs, None);
}

/// Colour follows ansible-core 2.19.12: `--no-color`, then `force_color`, then `nocolor`; and
/// `deprecation_warnings` reads like any switch.
#[rstest::rstest]
#[case::default("", false, anstream::ColorChoice::Auto)]
#[case::force("force_color = true", false, anstream::ColorChoice::Always)]
#[case::nocolor("nocolor = 1", false, anstream::ColorChoice::Never)]
#[case::force_beats_nocolor(
    "force_color = yes\nnocolor = yes",
    false,
    anstream::ColorChoice::Always
)]
#[case::flag_beats_force("force_color = yes", true, anstream::ColorChoice::Never)]
fn colour_settings_choose_as_the_reference_does(
    #[case] lines: &str,
    #[case] flag: bool,
    #[case] want: anstream::ColorChoice,
) {
    let config = cfg(&format!("[defaults]\n{lines}\n"), ".");
    assert_eq!(config.color_choice(flag), want);
}

#[test]
fn deprecation_warnings_are_on_unless_the_file_turns_them_off() {
    assert!(Config::default().deprecation_warnings);
    assert!(!cfg("[defaults]\ndeprecation_warnings = False\n", ".").deprecation_warnings);
    assert!(
        parse(
            "[defaults]\nnocolor = maybe\n",
            Path::new("."),
            "ansible.cfg"
        )
        .is_err()
    );
}

/// `[ssh_connection] usetty` is on without a line, and reads like the reference's callback
/// options: an unknown word is off.
#[rstest::rstest]
#[case("", true)]
#[case("[ssh_connection]\nusetty = False\n", false)]
#[case("[ssh_connection]\nusetty = true\n", true)]
#[case("[ssh_connection]\nusetty = maybe\n", false)]
#[case("[defaults]\nusetty = False\n", true)]
fn the_ssh_terminal_setting_is_read_from_its_section(#[case] text: &str, #[case] on: bool) {
    assert_eq!(cfg(text, ".").ssh_usetty, on);
}

/// The container connections' settings come from their own sections, and `podman_extra_args`
/// and `executable` from `[defaults]`.
#[test]
fn the_container_connections_read_their_sections() {
    let config = cfg(
        "[docker_connection]\nextra_cli_args = --host tcp://h\nprivileged = yes\nworking_dir = /srv\ntimeout = 30\n\
         [chroot_connection]\nexe = /usr/sbin/chroot\ndisable_root_check = true\n\
         [defaults]\npodman_extra_args = --remote\nexecutable = /bin/bash\n",
        ".",
    );
    let docker = &config.plugins.docker;
    assert_eq!(docker.extra_cli_args.as_deref(), Some("--host tcp://h"));
    assert_eq!(docker.privileged, Some(true));
    assert_eq!(docker.working_dir.as_deref(), Some("/srv"));
    assert_eq!(docker.timeout, Some(Duration::from_secs(30)));
    assert_eq!(
        config.plugins.chroot.exe.as_deref(),
        Some("/usr/sbin/chroot")
    );
    assert_eq!(config.plugins.chroot.disable_root_check, Some(true));
    assert_eq!(
        config.plugins.chroot.executable.as_deref(),
        Some("/bin/bash")
    );
    assert_eq!(
        config.plugins.podman.extra_args.as_deref(),
        Some("--remote")
    );
}

#[rstest::rstest]
#[case("[docker_connection]\nprivileged = maybe\n")]
#[case("[docker_connection]\ntimeout = soon\n")]
#[case("[chroot_connection]\ndisable_root_check = sometimes\n")]
fn a_container_setting_that_does_not_read_is_refused(#[case] text: &str) {
    assert!(
        parse(text, Path::new("."), "ansible.cfg").is_err(),
        "{text}"
    );
}

/// `paramiko_ssh` reads its own section, `[ssh_connection] timeout` and `[defaults] remote_port`,
/// its own section beating the other two whatever their order in the file.
#[test]
fn the_paramiko_connection_reads_its_section() {
    let config = cfg(
        "[paramiko_connection]\nremote_user = ops\nremote_port = 2222\nprivate_key_file = /k\n\
         host_key_checking = no\nhost_key_auto_add = yes\nrecord_host_keys = no\n\
         look_for_keys = no\nuse_rsa_sha2_algorithms = no\nproxy_command = nc %h %p\npty = no\n\
         timeout = 4\nbanner_timeout = 1.5\n\
         [ssh_connection]\ntimeout = 9\n[defaults]\nremote_port = 2300\n",
        ".",
    );
    let paramiko = &config.plugins.paramiko;
    assert_eq!(
        *paramiko,
        crate::transport::ParamikoSettings {
            remote_user: Some("ops".into()),
            port: Some(2222),
            defaults_port: Some(2300),
            private_key_file: Some(PathBuf::from("/k")),
            host_key_checking: Some(false),
            host_key_auto_add: Some(true),
            record_host_keys: Some(false),
            look_for_keys: Some(false),
            use_rsa_sha2_algorithms: Some(false),
            proxy_command: Some("nc %h %p".into()),
            pty: Some(false),
            timeout: Some(Duration::from_secs(4)),
            ssh_timeout: Some(Duration::from_secs(9)),
        }
    );
}

/// ansible-core 2.22.1 ignores the section of the removed plugin, and reads `remote_port` for `ssh`.
#[rstest::rstest]
#[case("[paramiko_connection]\npty = maybe\n", true)]
#[case("[paramiko_connection]\nremote_port = 70000\n", true)]
#[case("[paramiko_connection]\nbanner_timeout = soon\n", true)]
#[case("[defaults]\nremote_port = x\n", false)]
fn an_invalid_paramiko_setting_stops_nothing(#[case] text: &str, #[case] runs: bool) {
    let read = parse(text, Path::new("."), "ansible.cfg");
    assert_eq!(read.is_ok(), runs, "{text}");
}

/// The four callback settings of `[defaults]`, the list split on commas and the directories made
/// absolute against the file's own.
#[test]
fn the_callback_settings_are_read_from_defaults() {
    let config = cfg(
        &format!(
            "[defaults]\nstdout_callback = minimal\ncallbacks_enabled = timer, profile_tasks,\n\
             callback_plugins = {}\nbin_ansible_callbacks = True\n",
            crate::testing::path_list(&["plugins", "/opt/cb"])
        ),
        "/etc/x",
    );
    let callbacks = &config.callbacks;
    assert_eq!(callbacks.stdout.as_deref(), Some("minimal"));
    assert_eq!(callbacks.enabled, ["timer", "profile_tasks"]);
    assert!(callbacks.adhoc_loads);
    assert_eq!(callbacks.plugin_dirs.len(), 2);
    assert!(callbacks.plugin_dirs[0].ends_with("etc/x/plugins"));
    assert!(callbacks.plugin_dirs[1].ends_with("opt/cb"));
    let refused = parse(
        "[defaults]\nbin_ansible_callbacks = maybe\n",
        Path::new("."),
        "ansible.cfg",
    );
    assert!(refused.is_err());
}

/// The environment beats the file for the four callback settings.
#[test]
fn the_callback_settings_are_read_from_the_environment() {
    let mut env = crate::testing::Env::hold();
    let dirs = crate::testing::path_list(&["/a", "/b"]);
    let names = [
        ("ANSIBLE_CONFIG", "/nonexistent/volant/ansible.cfg"),
        ("ANSIBLE_STDOUT_CALLBACK", " oneline "),
        ("ANSIBLE_CALLBACKS_ENABLED", "timer,junit"),
        ("ANSIBLE_CALLBACK_PLUGINS", dirs.as_str()),
        ("ANSIBLE_LOAD_CALLBACK_PLUGINS", "yes"),
    ];
    for (name, value) in names {
        env.set(name, value);
    }
    let callbacks = Config::load().unwrap().callbacks;
    assert_eq!(callbacks.stdout.as_deref(), Some("oneline"));
    assert_eq!(callbacks.enabled, ["timer", "junit"]);
    assert_eq!(callbacks.plugin_dirs.len(), 2);
    assert!(callbacks.adhoc_loads);
    env.set("ANSIBLE_LOAD_CALLBACK_PLUGINS", "maybe");
    assert!(Config::load().is_err());
    for (name, _) in names {
        env.remove(name);
    }
}

/// `callback_format_pretty` reads a word that is no boolean as false, from the file and from the
/// environment, which wins.
#[test]
fn pretty_results_is_read_leniently() {
    let mut env = crate::testing::Env::hold();
    assert_eq!(
        cfg("[defaults]\ncallback_format_pretty = maybe\n", ".")
            .callbacks
            .pretty_results,
        Some(false)
    );
    assert_eq!(
        cfg("[defaults]\ncallback_format_pretty = Yes\n", ".")
            .callbacks
            .pretty_results,
        Some(true)
    );
    assert_eq!(cfg("", ".").callbacks.pretty_results, None);
    let names = [
        ("ANSIBLE_CONFIG", "/nonexistent/volant/ansible.cfg"),
        ("ANSIBLE_CALLBACK_FORMAT_PRETTY", "true"),
    ];
    for (name, value) in names {
        env.set(name, value);
    }
    assert_eq!(Config::load().unwrap().callbacks.pretty_results, Some(true));
    for (name, _) in names {
        env.remove(name);
    }
}

/// `json_indent` is a whole number, from the file or the environment.
#[test]
fn json_indent_is_read_as_a_number() {
    assert_eq!(
        cfg("[defaults]\njson_indent = 2\n", ".")
            .callbacks
            .json_indent,
        Some(2)
    );
    let refused = parse(
        "[defaults]\njson_indent = wide\n",
        Path::new("."),
        "ansible.cfg",
    );
    assert!(refused.is_err());
}

/// `ANSIBLE_JSON_INDENT` beats the file and must be a whole number too.
#[test]
fn json_indent_is_read_from_the_environment() {
    let mut env = crate::testing::Env::hold();
    let names = [
        ("ANSIBLE_CONFIG", "/nonexistent/volant/ansible.cfg"),
        ("ANSIBLE_JSON_INDENT", "3"),
    ];
    for (name, value) in names {
        env.set(name, value);
    }
    assert_eq!(Config::load().unwrap().callbacks.json_indent, Some(3));
    env.set("ANSIBLE_JSON_INDENT", "wide");
    assert!(Config::load().is_err());
    for (name, _) in names {
        env.remove(name);
    }
}

/// `host_group_vars` runs at a stage as `_plugin_should_run` of ansible-core 2.19.12 decides: its
/// own `stage` first, else `run_vars_plugins`, and never once `vars_plugins_enabled` leaves it out.
#[rstest::rstest]
#[case::demand("", [false, true, true])]
#[case::start("run_vars_plugins = start\n", [true, false, true])]
#[case::own_stage(
    "run_vars_plugins = start\n[vars_host_group_vars]\nstage = task\n",
    [false, true, false]
)]
#[case::own_all("[vars_host_group_vars]\nstage = all\n", [true, true, true])]
#[case::disabled("vars_plugins_enabled = acme.demo.late\n", [false, false, false])]
fn host_group_vars_runs_at_the_stages_its_settings_give(
    #[case] text: &str,
    #[case] runs: [bool; 3],
) {
    let c = cfg(&format!("[defaults]\n{text}"), ".");
    let got = ["inventory", "task", "all"].map(|stage| c.vars_plugins.host_group_vars_runs(stage));
    assert_eq!(got, runs);
}

/// What may load besides `host_group_vars`: any other enabled name, then the Python files of the
/// configured directories and of each playbook's `vars_plugins/`, with no `_` name among them.
#[test]
fn the_vars_plugins_found_are_other_names_and_python_files() {
    let root = tempfile::tempdir().unwrap();
    let configured = root.path().join("configured");
    let playbook = root.path().join("playbook");
    std::fs::create_dir_all(&configured).unwrap();
    std::fs::create_dir_all(playbook.join("vars_plugins")).unwrap();
    for file in ["one.py", "notes.txt", "__init__.py"] {
        std::fs::write(configured.join(file), "").unwrap();
    }
    std::fs::write(playbook.join("vars_plugins").join("two.py"), "").unwrap();
    let plugins = VarsPlugins {
        dirs: vec![configured.clone()],
        enabled: vec!["host_group_vars".into(), "acme.demo.late".into()],
        ..VarsPlugins::default()
    };
    let found = plugins.found(std::slice::from_ref(&playbook));
    let files = [
        configured.join("one.py"),
        playbook.join("vars_plugins").join("two.py"),
    ];
    let expected: Vec<String> = std::iter::once("acme.demo.late".to_string())
        .chain(files.iter().map(|f| f.display().to_string()))
        .collect();
    assert_eq!(found, expected);
    let none = VarsPlugins {
        dirs: Vec::new(),
        ..VarsPlugins::default()
    };
    assert!(none.found(&[]).is_empty(), "the default loads nothing else");
}

/// The display settings of `[defaults]`, `[diff]` and `[colors]`: the three result switches read
/// as callback options (an unknown word is false), `verbosity` as an integer, a colour by its
/// name, `colorN`, `rgbRGB` or `grayN`.
#[test]
fn the_display_settings_are_read_from_the_file() {
    let shown = Config::default().display;
    assert!(shown.skipped_hosts && shown.ok_hosts && !shown.args_to_stdout);
    assert_eq!((shown.verbosity, shown.diff_always), (0, false));
    let c = cfg(
        "[defaults]\ndisplay_skipped_hosts = no\ndisplay_ok_hosts = maybe\ndisplay_args_to_stdout = yes\nverbosity = 2\n[diff]\nalways = true\n[colors]\nok = bright cyan\nerror = nope\nchanged = rgb123\n",
        ".",
    );
    let shown = c.display;
    assert!(!shown.skipped_hosts && !shown.ok_hosts && shown.args_to_stdout);
    assert_eq!((shown.verbosity, shown.diff_always), (2, true));
    assert_eq!(
        shown.colors,
        [
            ("ok".to_string(), "1;36".to_string()),
            ("changed".to_string(), "38;5;67".to_string())
        ]
    );
    assert!(
        parse(
            "[defaults]\nverbosity = loud\n",
            Path::new("."),
            "ansible.cfg"
        )
        .is_err()
    );
}

/// The run settings: the reference's defaults, then every key of `[defaults]` and `[inventory]`
/// read as the reference's own type, a word that is no boolean and an unknown pattern mode refused.
#[test]
fn the_run_settings_are_read_from_the_file() {
    let shown = Config::default().run;
    assert_eq!(shown.task_timeout, 0);
    assert!(shown.inject_facts && shown.error_on_missing_handler && shown.unparsed_warning);
    assert!(!shown.any_errors_fatal && !shown.retry_files);
    assert_eq!(shown.host_pattern_mismatch, Mismatch::Warning);
    let c = cfg(
        "[defaults]\ntask_timeout = 7\ninject_facts_as_vars = no\nany_errors_fatal = yes\nerror_on_missing_handler = false\nretry_files_enabled = true\nretry_files_save_path = /var/retry\n[inventory]\nhost_pattern_mismatch = error\ninventory_unparsed_warning = off\n",
        ".",
    );
    let shown = c.run;
    assert_eq!(shown.task_timeout, 7);
    assert!(!shown.inject_facts && shown.any_errors_fatal && !shown.error_on_missing_handler);
    assert!(shown.retry_files && !shown.unparsed_warning);
    assert_eq!(shown.retry_path, Some(PathBuf::from("/var/retry")));
    assert_eq!(shown.host_pattern_mismatch, Mismatch::Error);
    for bad in [
        "[defaults]\nany_errors_fatal = maybe\n",
        "[defaults]\ntask_timeout = soon\n",
        "[inventory]\nhost_pattern_mismatch = loud\n",
    ] {
        assert!(parse(bad, Path::new("."), "ansible.cfg").is_err(), "{bad}");
    }
}

/// `[defaults] transport` and `ANSIBLE_TRANSPORT` name the connection of a host that names none;
/// a blank value leaves the default alone.
#[test]
fn the_transport_comes_from_the_file_and_the_environment() {
    let mut env = crate::testing::Env::hold();
    assert_eq!(Config::default().transport, None);
    assert_eq!(
        cfg("[defaults]\ntransport = local\n", ".")
            .transport
            .as_deref(),
        Some("local")
    );
    assert_eq!(cfg("[defaults]\ntransport =\n", ".").transport, None);
    assert_eq!(
        cfg("[ssh_connection]\ntransport = local\n", ".").transport,
        None
    );
    env.set("ANSIBLE_CONFIG", "/nonexistent/volant/ansible.cfg");
    env.set("ANSIBLE_TRANSPORT", " local ");

    assert_eq!(Config::load().unwrap().transport.as_deref(), Some("local"));
    env.set("ANSIBLE_TRANSPORT", "");
    assert_eq!(Config::load().unwrap().transport, None);
    env.remove("ANSIBLE_TRANSPORT");
}

/// `become_allow_same_user` is off unless the file or the environment turns it on; an unknown
/// word reads as off.
#[test]
fn become_allow_same_user_comes_from_the_file_and_the_environment() {
    let mut env = crate::testing::Env::hold();
    assert!(!Config::default().become_allow_same_user);
    let on = "[privilege_escalation]\nbecome_allow_same_user = yes\n";
    assert!(cfg(on, ".").become_allow_same_user);
    let unknown = "[privilege_escalation]\nbecome_allow_same_user = maybe\n";
    assert!(!cfg(unknown, ".").become_allow_same_user);
    env.set("ANSIBLE_CONFIG", "/nonexistent/volant/ansible.cfg");
    env.set("ANSIBLE_BECOME_ALLOW_SAME_USER", "1");

    assert!(Config::load().unwrap().become_allow_same_user);
    env.set("ANSIBLE_BECOME_ALLOW_SAME_USER", "maybe");
    assert!(!Config::load().unwrap().become_allow_same_user);
    env.remove("ANSIBLE_BECOME_ALLOW_SAME_USER");
}

/// A variable exported with no value, over a file that sets something else. An integer is
/// ansible-core's default and a switch is off; `host_key_checking` keeps what the file says, where
/// ansible-core turns the check off.
#[test]
fn an_empty_variable_is_the_default_of_a_typed_setting() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ansible.cfg");
    std::fs::write(
        &file,
        "[defaults]\nforks = 7\ntimeout = 77\ntask_timeout = 8\nverbosity = 2\n\
         fact_caching_timeout = 9\njson_indent = 1\nlocalhost_warning = true\n",
    )
    .unwrap();
    let mut env = crate::testing::Env::hold();
    env.set("ANSIBLE_CONFIG", &file);
    for name in [
        "ANSIBLE_FORKS",
        "ANSIBLE_TIMEOUT",
        "ANSIBLE_TASK_TIMEOUT",
        "ANSIBLE_VERBOSITY",
        "ANSIBLE_CACHE_PLUGIN_TIMEOUT",
        "ANSIBLE_JSON_INDENT",
        "ANSIBLE_LOG_VERBOSITY",
        "ANSIBLE_REMOTE_PORT",
        "ANSIBLE_DOCKER_TIMEOUT",
        "ANSIBLE_LOCALHOST_WARNING",
        "ANSIBLE_HOST_KEY_CHECKING",
        "ANSIBLE_CALLBACK_RESULT_INDENTATION",
    ] {
        env.set(name, "");
    }
    let config = Config::load().unwrap();
    assert_eq!(config.forks, 5);
    assert_eq!(config.timeout, Duration::from_secs(10));
    assert_eq!(config.run.task_timeout, 0);
    assert_eq!(config.display.verbosity, 0);
    assert_eq!(config.fact_caching_timeout, 86400);
    assert_eq!(config.callbacks.json_indent, Some(4));
    assert_eq!(config.callbacks.result_indentation, None);
    assert!(!config.localhost_warning);
    assert!(config.host_key_checking);
}

/// A setting with a closed list of words refuses any other, an empty one included.
#[rstest::rstest]
#[case("gathering", "DEFAULT_GATHERING", "implicit, explicit, smart")]
#[case("hash_behaviour", "DEFAULT_HASH_BEHAVIOUR", "replace, merge")]
#[case("duplicate_dict_key", "DUPLICATE_YAML_DICT_KEY", "error, warn, ignore")]
fn a_word_outside_the_choices_is_refused(
    #[case] key: &str,
    #[case] name: &str,
    #[case] valid: &str,
    #[values("", "foo")] word: &str,
) {
    let text = format!("[defaults]\n{key} = {word}\n");
    let err = parse(&text, Path::new("."), "a.cfg").unwrap_err();
    assert_eq!(crate::stats::error_code(&err), 5);
    assert_eq!(
        format!("{err:#}"),
        format!(
            "Config '{name}' from 'a.cfg' has an invalid value '{word}'. Valid values are: {valid}."
        )
    );
}
