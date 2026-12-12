// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::{Path, PathBuf};

use rstest::rstest;

use super::*;

fn paths(list: &[&str]) -> Vec<PathBuf> {
    list.iter()
        .map(|path| crate::testing::native(path))
        .collect()
}

/// `-p PATH` installs under `PATH/ansible_collections`, unless `PATH` already is that directory.
#[test]
fn the_collections_root() {
    assert_eq!(
        collections_root(Path::new("/work/cols")),
        PathBuf::from("/work/cols/ansible_collections")
    );
    assert_eq!(
        collections_root(Path::new("/work/cols/ansible_collections")),
        PathBuf::from("/work/cols/ansible_collections")
    );
}

/// Measured on ansible-core 2.19.12 with `-p /work/cols` and the default collections paths.
#[test]
fn a_collections_path_outside_the_configured_ones_is_warned_about() {
    let configured = paths(&[
        "/home/u/.ansible/collections",
        "/usr/share/ansible/collections",
    ]);
    let native = crate::testing::native_text;
    assert_eq!(
        collections_path_warning(&crate::testing::native("/work/cols"), &configured),
        Some(format!(
            "The specified collections path '{}' is not part of the configured Ansible collections paths '{}'. The installed collection will not be picked up in an Ansible run, unless within a playbook-adjacent collections directory.",
            native("/work/cols"),
            crate::testing::path_list(&[
                &native("/home/u/.ansible/collections"),
                &native("/usr/share/ansible/collections")
            ])
        ))
    );
    for inside in [
        "/home/u/.ansible/collections",
        "/home/u/.ansible",
        "/usr/share/ansible/collections/ansible_collections",
    ] {
        assert_eq!(
            collections_path_warning(&crate::testing::native(inside), &configured),
            None,
            "{inside}"
        );
    }
}

#[test]
fn the_roles_paths_put_p_first() {
    let configured = paths(&["/home/u/.ansible/roles", "/etc/ansible/roles"]);
    assert_eq!(roles_paths(None, &configured), configured);
    let with = roles_paths(Some("/work/roles"), &configured);
    assert_eq!(with[0], crate::testing::native("/work/roles"));
    assert_eq!(with[1..], configured[..]);
}

#[rstest]
#[case::both(&["a.b"], Some("x.yml"), Failure::error("The positional collection_name arg and --requirements-file are mutually exclusive."))]
#[case::neither(&[], None, Failure::error("You must specify a collection name or a requirements file."))]
#[case::missing_file(&[], Some("/nonexistent/nope.yml"), Failure::error("The requirements file '/nonexistent/nope.yml' does not exist."))]
fn the_collection_requirement_errors(
    #[case] names: &[&str],
    #[case] file: Option<&str>,
    #[case] want: Failure,
) {
    let names: Vec<String> = names.iter().map(|s| (*s).to_string()).collect();
    let want = match file {
        Some(path) if path.starts_with('/') => Failure::error(format!(
            "The requirements file '{}' does not exist.",
            crate::testing::native_text(path)
        )),
        _ => want,
    };
    assert_eq!(one_of_collections_requirements(&names, file), Err(want));
}

#[rstest]
#[case::neither(&[], None, Failure::options("- you must specify a user/role name or a roles file"))]
#[case::not_yaml(&[], Some("roles.txt"), Failure::error("Invalid role requirements file, it must end with a .yml or .yaml extension"))]
#[case::missing_file(&[], Some("/nonexistent/nope.yml"), Failure::error("The requirements file '/nonexistent/nope.yml' does not exist."))]
fn the_role_requirement_errors(
    #[case] names: &[&str],
    #[case] file: Option<&str>,
    #[case] want: Failure,
) {
    let names: Vec<String> = names.iter().map(|s| (*s).to_string()).collect();
    let want = match file {
        Some(path) if path.starts_with('/') => Failure::error(format!(
            "The requirements file '{}' does not exist.",
            crate::testing::native_text(path)
        )),
        _ => want,
    };
    assert_eq!(one_of_roles_requirements(&names, file), Err(want));
}

#[test]
fn names_alone_need_no_file() {
    let names = vec!["a.b".to_string()];
    assert_eq!(one_of_collections_requirements(&names, None), Ok(None));
    assert_eq!(one_of_roles_requirements(&names, None), Ok(None));
}
