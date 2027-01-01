// SPDX-License-Identifier: GPL-3.0-or-later

use crate::tags::Tagged;
use crate::value::Value;

use super::init::{Init, create};

fn init<'a>(name: &'a str, path: &'a str, skeleton: Option<&'a str>) -> Init<'a> {
    let mut extra_vars = Tagged::default();
    extra_vars.insert("min_ansible_version".into(), Value::from("2.17"), None);
    Init {
        name,
        role_type: None,
        init_path: path,
        force: false,
        skeleton,
        ignore: &[],
        extra_vars,
    }
}

/// ansible-core's default skeleton, as ansible-galaxy 2.19.12 writes it for `ns_x.name_y`.
#[test]
fn the_default_skeleton_is_ansible_cores() {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().to_str().expect("a UTF-8 path");
    assert_eq!(create(&init("ns_x.name_y", path, None)).ok(), Some(0));
    let root = dir.path().join("ns_x/name_y");
    let read = |p: &str| std::fs::read_to_string(root.join(p)).expect("written");
    assert_eq!(
        read("README.md"),
        "# Ansible Collection - ns_x.name_y\n\nDocumentation for the collection.\n"
    );
    assert!(read("galaxy.yml").contains("\nnamespace: ns_x\n"));
    assert!(read("galaxy.yml").contains("\nname: name_y\n"));
    assert!(read("plugins/README.md").ends_with(
        "[Working With Plugins](https://docs.ansible.com/ansible-core/2.22/plugins/plugins.html).\n"
    ));
    assert!(read("meta/runtime.yml").starts_with("#SPDX-License-Identifier: MIT-0\n---\n"));
    for empty in ["docs", "roles"] {
        assert_eq!(
            std::fs::read_dir(root.join(empty)).expect("made").count(),
            0
        );
    }
    let again = create(&init("ns_x.name_y", path, None)).expect_err("it exists");
    assert!(
        again
            .message
            .contains("already exists. You can use --force")
    );
}

/// A skeleton of the operator's: its `.j2` files rendered with `--extra-vars`, the rest copied.
#[test]
fn a_skeleton_directory_is_rendered_and_copied() {
    let dir = tempfile::tempdir().expect("a directory");
    let skeleton = dir.path().join("skel");
    std::fs::create_dir_all(skeleton.join("plugins/.git")).expect("made");
    std::fs::write(
        skeleton.join("README.j2"),
        "Requires ansible-core >={{ min_ansible_version }}\n",
    )
    .expect("written");
    std::fs::write(skeleton.join("plugins/x.py"), "x\n").expect("written");
    let path = dir.path().to_str().expect("a UTF-8 path");
    let ignore = ["^.git$".to_string()];
    let given = Init {
        ignore: &ignore,
        ..init("ns.coll", path, skeleton.to_str())
    };
    assert_eq!(create(&given).ok(), Some(0));
    let root = dir.path().join("ns/coll");
    assert_eq!(
        std::fs::read_to_string(root.join("README")).expect("rendered"),
        "Requires ansible-core >=2.17\n"
    );
    assert!(root.join("plugins/x.py").is_file());
    assert!(!root.join("plugins/.git").exists());
}

/// `role init` for each `--type`: its files, the two empty directories and the role's name.
#[rstest::rstest]
#[case("default", "tasks/main.yml", "# tasks file for my-role\n")]
#[case("container", "meta/container.yml", "Ansible Container service")]
#[case("apb", "apb.yml", "name: my-role")]
#[case("network", "library/example_facts.py", "my-role")]
fn a_role_type_has_its_skeleton(#[case] role_type: &str, #[case] file: &str, #[case] holds: &str) {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().to_str().expect("a UTF-8 path");
    let given = Init {
        role_type: Some(role_type),
        extra_vars: Tagged::default(),
        ..init("my-role", path, None)
    };
    assert_eq!(create(&given).ok(), Some(0));
    let root = dir.path().join("my-role");
    let read = std::fs::read_to_string(root.join(file)).expect("written");
    assert!(read.contains(holds), "{read}");
    for empty in ["files", "templates"] {
        assert_eq!(
            std::fs::read_dir(root.join(empty)).expect("made").count(),
            0
        );
    }
}

/// A type ansible-core ships no skeleton for is refused by name, with nothing written.
#[test]
fn an_unknown_role_type_is_refused() {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().to_str().expect("a UTF-8 path");
    let given = Init {
        role_type: Some("../default"),
        ..init("my-role", path, None)
    };
    let refused = create(&given).expect_err("no such type");
    assert!(refused.message.contains("'../default' has no skeleton"));
    assert!(!dir.path().join("my-role").exists());
}

/// A skeleton's link cannot send a rendered file out of the role.
#[cfg(unix)]
#[test]
fn a_rendered_file_does_not_follow_a_link_of_the_skeleton() {
    let dir = tempfile::tempdir().expect("a directory");
    let skeleton = dir.path().join("skel");
    std::fs::create_dir(&skeleton).expect("made");
    let outside = dir.path().join("outside");
    std::os::unix::fs::symlink(&outside, skeleton.join("x")).expect("linked");
    std::fs::write(skeleton.join("x.j2"), "{{ role_name }}\n").expect("written");
    std::fs::write(&outside, "kept").expect("written");
    let path = dir.path().to_str().expect("a UTF-8 path");
    let given = Init {
        role_type: Some("default"),
        ..init("my-role", path, skeleton.to_str())
    };
    // The order of a directory's entries decides which of the two is written first; either way
    // the run fails and the file outside is as it was.
    assert!(create(&given).is_err());
    assert_eq!(std::fs::read_to_string(outside).expect("read"), "kept");
}

/// A template written in `-e` is rendered where the skeleton reads it; the role's name is not.
#[test]
fn a_template_in_extra_vars_is_rendered() {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().to_str().expect("a UTF-8 path");
    let extra = [r#"{"description": "of {{ role_name }}"}"#.to_string()];
    let given = Init {
        role_type: Some("default"),
        extra_vars: crate::vars::parse_extra_vars(&extra, dir.path()).expect("parses"),
        ..init("{{ 7 }}", path, None)
    };
    assert_eq!(create(&given).ok(), Some(0));
    let meta = std::fs::read_to_string(dir.path().join("{{ 7 }}/meta/main.yml")).expect("written");
    assert!(meta.contains("description: of {{ 7 }}\n"), "{meta}");
}
