// SPDX-License-Identifier: GPL-3.0-or-later
use std::os::unix::fs::PermissionsExt;

use rstest::rstest;

use super::*;
use crate::inventory::{Note, PluginConfig};

fn load(body: &str) -> (Vec<String>, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.log");
    let script = dir.path().join("inv.sh");
    let text = format!("#!/bin/sh\necho \"$@\" >> {}\n{body}\n", log.display());
    std::fs::write(&script, text).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let loaded = crate::inventory::load_sources(
        &[Source::new(&script.to_string_lossy())],
        &PluginConfig::default(),
    );
    let hosts = loaded
        .inventory
        .resolve("all")
        .hosts
        .into_iter()
        .map(|h| h.name)
        .collect();
    let calls = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect();
    (hosts, calls)
}

#[rstest]
#[case::meta(
    r#"echo '{"_meta":{"hostvars":{"h1":{}}},"g":{"hosts":["h1"]}}'"#,
    &["--list"]
)]
#[case::no_meta(
    r#"[ "$1" = --list ] && echo '{"g":{"hosts":["h1","h2"]}}' || echo '{}'"#,
    &["--list", "--host h1", "--host h2"]
)]
fn host_calls_happen_only_without_meta(#[case] body: &str, #[case] calls: &[&str]) {
    let (hosts, got) = load(body);
    assert!(!hosts.is_empty());
    assert_eq!(got, calls);
}

/// What the chain says for one script file, as `Note`s.
fn notes_of(body: &str, config: &PluginConfig) -> Vec<Note> {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("inv.sh");
    std::fs::write(&script, body).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let loaded = crate::inventory::load_sources(&[Source::new(&script.to_string_lossy())], config);
    loaded.notes
}

#[rstest]
#[case::shown(
    true,
    "echo oops >&2\necho '{\"_meta\":{\"hostvars\":{}}}'",
    Some("oops")
)]
#[case::off(false, "echo oops >&2\necho '{\"_meta\":{\"hostvars\":{}}}'", None)]
fn a_successful_scripts_stderr_is_an_error_line(
    #[case] on: bool,
    #[case] body: &str,
    #[case] said: Option<&str>,
) {
    let config = PluginConfig {
        script_stderr: on,
        ..PluginConfig::default()
    };
    let notes = notes_of(&format!("#!/bin/sh\n{body}\n"), &config);
    let errors: Vec<&str> = notes
        .iter()
        .filter_map(|n| match n {
            Note::Error(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(errors, said.into_iter().collect::<Vec<_>>());
}

#[test]
fn a_script_whose_interpreter_is_missing_names_the_errno() {
    let notes = notes_of(
        "#!/nonexistent/interpreter\necho {}\n",
        &PluginConfig::default(),
    );
    let warned = notes.iter().any(|n| {
        matches!(n, Note::Warning(text)
            if text.contains("--list': [Errno 2] No such file or directory: '")
                && text.contains("inv.sh'"))
    });
    assert!(warned, "{notes:?}");
}

/// Linux only: on macOS the standard library runs such a file through `/bin/sh` instead.
#[cfg(target_os = "linux")]
#[test]
fn an_executable_that_is_not_a_script_names_the_errno() {
    // Not an ini file either, so every plugin fails and each one says why.
    let notes = notes_of("[web\nbroken = = =\n", &PluginConfig::default());
    let warned = notes.iter().any(|n| {
        matches!(n, Note::Warning(text)
            if text.contains("--list': [Errno 8] Exec format error: '") && text.contains("inv.sh'"))
    });
    assert!(warned, "{notes:?}");
}

/// A group rewritten as its sole host gives untrusted variables; a group's own are trusted.
#[test]
fn the_variables_of_a_group_rewritten_as_a_host_are_untrusted() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("inv.sh");
    let body = r#"{"_meta":{"hostvars":{}},"g":{"hosts":[],"vars":{"a":"x","u":{"__ansible_unsafe":"y"}}},"r":{"a":"x"}}"#;
    std::fs::write(&script, format!("#!/bin/sh\necho '{body}'\n")).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let loaded = crate::inventory::load_sources(
        &[Source::new(&script.to_string_lossy())],
        &PluginConfig::default(),
    );
    let trusted = |group: &str| {
        let vars = loaded.inventory.tagged_group_vars(group);
        vars.tree("a")
            .is_some_and(|tree| crate::tags::is_trusted(tree.own()))
    };
    assert!(trusted("g"));
    assert!(!trusted("r"));
    let vars = loaded.inventory.tagged_group_vars("g");
    assert_eq!(vars.get("u"), Some(&crate::value::json!("y")));
    assert!(
        !vars
            .tree("u")
            .is_some_and(|tree| crate::tags::is_trusted(tree.own()))
    );
}

/// The decoder's refusals: a profile it has no decoder for, a vault marker that is not text.
#[rstest]
#[case::profile(
    r#"{"_meta":{"profile":"inventory_x"}}"#,
    "Unknown profile name 'inventory_x'."
)]
#[case::vault_at_the_top(r#"{"__ansible_vault":1}"#, "<class 'int'> not <class 'str'>")]
#[case::vault(
    r#"{"g":{"vars":{"v":[{"__ansible_vault":1}]}}}"#,
    "__ansible_vault is <class 'int'> not <class 'str'>"
)]
fn the_decoder_refuses_what_the_reference_refuses(#[case] body: &str, #[case] said: &str) {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("inv.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh
echo '{body}'
"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let loaded = crate::inventory::load_sources(
        &[Source::new(&script.to_string_lossy())],
        &PluginConfig::default(),
    );
    let notes = format!("{:?}", loaded.notes);
    assert!(notes.contains(said), "{notes}");
}

/// A group under itself, or under its own descendant, fails the script's whole answer, as
/// `add_child_group` refuses it in ansible-core 2.19.12: none of its hosts is kept.
#[rstest]
#[case::own_child(
    r#"{"g": {"hosts": ["a"], "children": ["g"]}}"#,
    "can't add group to itself"
)]
#[case::loop_(
    r#"{"g": {"hosts": ["a"], "children": ["h"]}, "h": {"children": ["g"]}}"#,
    "Adding group 'g' as child to 'h' creates a recursive dependency loop."
)]
fn a_group_under_itself_fails_the_script(#[case] body: &str, #[case] said: &str) {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("inv.sh");
    std::fs::write(&script, format!("#!/bin/sh\necho '{body}'\n")).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let loaded = crate::inventory::load_sources(
        &[Source::new(&script.to_string_lossy())],
        &PluginConfig::default(),
    );
    let notes = format!("{:?}", loaded.notes);
    assert!(
        notes.contains(&format!(
            "Failed to parse inventory with 'script' plugin: {said}"
        )),
        "{notes}"
    );
    assert!(loaded.inventory.all_host_names().is_empty());
}
