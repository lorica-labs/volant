// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::Path;

#[cfg(unix)]
use rstest::rstest;

use super::Role;
use super::archive::extract;

/// An uncompressed tar of `(name, link target)`, a file without a target, the names written by hand: the builder
/// refuses the ones a hostile archive carries.
fn archive(path: &Path, members: &[(&str, Option<&str>)]) {
    let mut builder = tar::Builder::new(std::fs::File::create(path).expect("created"));
    for (name, link) in members {
        let data: &[u8] = if link.is_some() { b"" } else { b"x: 1\n" };
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        if let Some(link) = link {
            header.set_entry_type(tar::EntryType::Symlink);
            header.as_old_mut().linkname[..link.len()].copy_from_slice(link.as_bytes());
        }
        header.set_cksum();
        builder.append(&header, data).expect("appended");
    }
    builder.finish().expect("finished");
}

fn role(roles: &Path) -> Role {
    Role {
        name: "r".into(),
        src: "r.tar".into(),
        version: None,
        scm: None,
        path: roles.join("r"),
    }
}

/// `@` stands for a directory outside the roles.
#[rstest]
#[case::a_link_through_a_link(&[("r/a", Some(".")), ("r/a/b", Some("..")), ("r/b/evil", None)])]
#[case::an_absolute_link_from_the_root(&[("/x", Some("@")), ("/x/evil", None)])]
#[case::a_link_whose_path_comes_later(&[("r/l", Some("d/e/../..")), ("r/d", Some(".")), ("r/e/f", None), ("r/l/evil", None)])]
#[case::a_file_over_a_link(&[("r/l", Some("d/e/../../evil")), ("r/d", Some(".")), ("r/e/f", None), ("r/l", None)])]
#[case::the_install_info(&[("r/l", Some("d/e/../../evil")), ("r/d", Some(".")), ("r/e/f", None), ("r/meta/.galaxy_install_info", Some("../l"))])]
#[case::a_parent_directory(&[("r/../evil", None)])]
#[cfg(unix)]
fn nothing_is_written_outside_the_role(#[case] hostile: &[(&str, Option<&str>)]) {
    let dir = tempfile::tempdir().expect("a directory");
    let (roles, outside) = (dir.path().join("roles"), dir.path().join("outside"));
    std::fs::create_dir(&roles).expect("made");
    std::fs::create_dir(&outside).expect("made");
    let at = outside.display().to_string();
    let meta = if hostile[0].0.starts_with('/') {
        "/meta/main.yml"
    } else {
        "r/meta/main.yml"
    };
    let mut members = vec![(meta, None)];
    members.extend(
        hostile
            .iter()
            .map(|(name, link)| (*name, link.map(|l| if l == "@" { at.as_str() } else { l }))),
    );
    let tar = dir.path().join("r.tar");
    archive(&tar, &members);
    assert!(extract(&role(&roles), &tar, false).is_err());
    let names = |of: &Path| -> Vec<_> {
        std::fs::read_dir(of)
            .expect("listed")
            .map(|e| e.expect("read").file_name())
            .collect()
    };
    assert_eq!(names(&roles), ["r"]);
    assert!(names(&outside).is_empty());
}

#[test]
fn a_link_inside_the_role_is_kept() {
    let dir = tempfile::tempdir().expect("a directory");
    let tar = dir.path().join("r.tar");
    archive(
        &tar,
        &[
            ("top/meta/main.yml", None),
            ("top/tasks/main.yml", None),
            ("top/tasks/other.yml", Some("../tasks/main.yml")),
        ],
    );
    let role = role(dir.path());
    extract(&role, &tar, false).expect("extracted");
    assert!(role.path.join("meta/.galaxy_install_info").is_file());
    #[cfg(unix)]
    assert_eq!(
        std::fs::read_to_string(role.path.join("tasks/other.yml")).expect("read"),
        "x: 1\n"
    );
}
