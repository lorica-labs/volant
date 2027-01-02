// SPDX-License-Identifier: GPL-3.0-or-later
//! What `role install` makes of the dependencies a role lists, as measured on ansible-core
//! 2.22.1: a list or an end with exit 4.

#[path = "common/process.rs"]
mod process;

use std::path::Path;
use std::time::Duration;

use rstest::rstest;

const REQUIREMENTS: &str = "meta/requirements.yml";
const META: &str = "meta/main.yml";

/// A role archive holding `meta/main.yml` and `file`.
fn role(path: &Path, file: &str, text: &str) {
    let mut members = vec![(file, text)];
    if file != META {
        members.push((META, "galaxy_info: {author: a}\n"));
    }
    let mut builder = tar::Builder::new(std::fs::File::create(path).expect("created"));
    for (name, text) in members {
        let mut header = tar::Header::new_gnu();
        header.set_size(text.len() as u64);
        header.set_mode(0o644);
        builder
            .append_data(&mut header, format!("r/{name}"), text.as_bytes())
            .expect("appended");
    }
    builder.finish().expect("finished");
}

/// `refused` is what the error says after `has `, `None` for a role that installs.
#[rstest]
#[case::a_mapping(REQUIREMENTS, "roles:\n  - {src: x}\n", &[], Some("meta/requirements.yml {'roles': [{'src': 'x'}]}"))]
#[case::a_string(REQUIREMENTS, "hello\n", &[], Some("meta/requirements.yml hello"))]
#[case::a_number(REQUIREMENTS, "5\n", &[], Some("meta/requirements.yml 5"))]
#[case::false_(REQUIREMENTS, "false\n", &[], Some("meta/requirements.yml False"))]
#[case::an_empty_file(REQUIREMENTS, "", &[], Some("meta/requirements.yml None"))]
#[case::only_a_comment(REQUIREMENTS, "# none\n", &[], Some("meta/requirements.yml None"))]
#[case::the_yaml_name("meta/requirements.yaml", "a: 1\n", &[], Some("meta/requirements.yml {'a': 1}"))]
#[case::ignoring_errors(REQUIREMENTS, "a: 1\n", &["--ignore-errors"], Some("meta/requirements.yml {'a': 1}"))]
#[case::without_dependencies(REQUIREMENTS, "a: 1\n", &["--no-deps"], None)]
#[case::an_empty_list(REQUIREMENTS, "[]\n", &[], None)]
#[case::a_file_that_does_not_parse(REQUIREMENTS, "a: [\n", &[], None)]
#[case::two_documents(REQUIREMENTS, "---\n[]\n---\na: 1\n", &[], None)]
#[case::dependencies_a_string(META, "dependencies: hello\n", &[], Some("meta/main.yml with dependencies hello"))]
#[case::dependencies_a_mapping(META, "dependencies: {a: [1, true, null]}\n", &[], Some("meta/main.yml with dependencies {'a': [1, True, None]}"))]
#[case::dependencies_false(META, "dependencies: false\n", &[], None)]
fn a_role_lists_its_dependencies_or_is_refused(
    #[case] file: &str,
    #[case] text: &str,
    #[case] options: &[&str],
    #[case] refused: Option<&str>,
) {
    let held = tempfile::tempdir().expect("a scratch directory");
    let tmp = held.path();
    role(&tmp.join("r.tar"), file, text);
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_volant"));
    command
        .args(["galaxy", "role", "install", "-p", "roles"])
        .args(options)
        .arg("r.tar")
        .current_dir(tmp)
        .env("HOME", tmp)
        .env("USERPROFILE", tmp);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("ANSIBLE_") {
            command.env_remove(key);
        }
    }
    let out = process::run_within(&mut command, Duration::from_secs(60), None);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stdout.contains("- r.tar was installed successfully"),
        "{out:?}"
    );
    let error = refused.map(|said| {
        format!("[ERROR]: Expected role dependencies to be a list. Role r.tar has {said}\n")
    });
    assert_eq!(
        out.status.code(),
        Some(if error.is_some() { 4 } else { 0 }),
        "{out:?}"
    );
    assert_eq!(stderr.replace('\r', ""), error.unwrap_or_default());
}
