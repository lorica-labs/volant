// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

/// The order the reference searches in, with a role and without one.
#[test]
fn a_file_is_searched_where_the_reference_searches() {
    let role = Origin {
        file_dir: PathBuf::from("/pb/roles/r/tasks"),
        role_dir: Some(PathBuf::from("/pb/roles/r")),
        parent_roles: Vec::new(),
        depth: 0,
        inherited: None,
    };
    let pb = Path::new("/pb");
    assert_eq!(
        search_paths(&role, pb, "files", "a.txt"),
        [
            "/pb/roles/r/files/a.txt",
            "/pb/roles/r/a.txt",
            "/pb/roles/r/tasks/files/a.txt",
            "/pb/roles/r/tasks/a.txt",
            "/pb/files/a.txt",
            "/pb/a.txt",
        ]
        .map(PathBuf::from)
    );
    let play = Origin {
        file_dir: PathBuf::from("/pb"),
        ..Origin::default()
    };
    assert_eq!(
        search_paths(&play, pb, "files", "files/a.txt"),
        ["/pb/files/a.txt", "/pb/files/a.txt"].map(PathBuf::from)
    );
    assert_eq!(
        search_paths(&play, pb, "files", "/etc/a.txt"),
        [PathBuf::from("/etc/a.txt")]
    );
    let searched = [pb.join("files").join("a.txt"), pb.join("a.txt")]
        .map(|path| path.display().to_string())
        .join("\n\t");
    assert_eq!(
        not_found("a.txt", &search_paths(&play, pb, "files", "a.txt")),
        format!(
            "Could not find or access 'a.txt'\nSearched in:\n\t{searched}\n\t{searched} on the Ansible Controller.
If you are using a module and expect the file to exist on the remote, see the remote_src option"
        )
    );
}

/// A controller file is read whole up to the disk line and left on disk past it, unless it is
/// vaulted: its plain text is nowhere else.
#[test]
fn a_file_past_the_disk_line_stays_on_disk_unless_vaulted() {
    let tmp = tempfile::tempdir().unwrap();
    let small = tmp.path().join("small");
    std::fs::write(&small, b"x").unwrap();
    let payload = Payload::read(&small).unwrap();
    assert_eq!(payload, Payload::Bytes(b"x".to_vec()));
    let blob = payload.clone().blob().unwrap();
    assert_eq!(blob.body, BlobBody::Bytes(Arc::new(b"x".to_vec())));
    assert_eq!(blob.hash, blake3::hash(b"x").to_hex().to_string());
    assert_eq!(payload.sha1().unwrap(), sha1_hex(b"x"));

    let big = tmp.path().join("big");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(ON_DISK_LEN + 1)
        .unwrap();
    let payload = Payload::read(&big).unwrap();
    assert_eq!(payload, Payload::Disk(big.clone()));
    let zeros = vec![0u8; usize::try_from(ON_DISK_LEN + 1).unwrap()];
    assert_eq!(payload.sha1().unwrap(), sha1_hex(&zeros));
    assert_eq!(
        payload.blob().unwrap().hash,
        blake3::hash(&zeros).to_hex().to_string()
    );

    let vaulted = tmp.path().join("vaulted");
    let mut text = b"$ANSIBLE_VAULT;1.1;AES256\n".to_vec();
    text.resize(usize::try_from(ON_DISK_LEN + 1).unwrap(), b'0');
    std::fs::write(&vaulted, &text).unwrap();
    assert_eq!(Payload::read(&vaulted).unwrap(), Payload::Bytes(text));
}

/// What each mode does with a name a managed host chose, and with one it did not. `<pb>` is the
/// playbook directory, which holds a role `r`.
#[rstest::rstest]
#[case::allow_takes_any_path(HostNamedPaths::Allow, "/etc/passwd", Ok(()))]
#[case::allow_takes_a_tilde(HostNamedPaths::Allow, "~/x", Ok(()))]
#[case::allow_takes_a_climb(HostNamedPaths::Allow, "../x", Ok(()))]
#[case::refuse_takes_none(
    HostNamedPaths::Refuse,
    "a.txt",
    Err("a controller file a host chose is never sent")
)]
#[case::contained_plain(HostNamedPaths::Contained, "a.txt", Ok(()))]
#[case::contained_missing(HostNamedPaths::Contained, "nothing.txt", Ok(()))]
#[case::contained_nested(HostNamedPaths::Contained, "sub/dir/a.txt", Ok(()))]
#[case::contained_dot(HostNamedPaths::Contained, "./a.txt", Ok(()))]
#[case::contained_with_its_directory(HostNamedPaths::Contained, "files/a.txt", Ok(()))]
#[case::contained_in_the_playbook_files(HostNamedPaths::Contained, "p.txt", Ok(()))]
#[case::contained_beside_the_playbook(
    HostNamedPaths::Contained,
    "secret.txt",
    Err("is not inside the files or templates")
)]
#[case::contained_in_the_role_root(
    HostNamedPaths::Contained,
    "meta.yml",
    Err("is not inside the files or templates")
)]
#[case::contained_in_tasks(
    HostNamedPaths::Contained,
    "main.yml",
    Err("is not inside the files or templates")
)]
#[case::contained_tilde(
    HostNamedPaths::Contained,
    "~/a.txt",
    Err("is not inside the files or templates")
)]
#[case::contained_tilde_user(
    HostNamedPaths::Contained,
    "~root/a.txt",
    Err("is not inside the files or templates")
)]
#[case::contained_climbs(
    HostNamedPaths::Contained,
    "../a.txt",
    Err("is not inside the files or templates")
)]
#[case::contained_climbs_from_below(
    HostNamedPaths::Contained,
    "sub/../a.txt",
    Err("is not inside the files or templates")
)]
#[case::contained_climbs_back_in(
    HostNamedPaths::Contained,
    "<pb>/roles/r/files/../files/a.txt",
    Err("is not inside the files or templates")
)]
#[case::contained_absolute_in_files(HostNamedPaths::Contained, "<pb>/roles/r/files/a.txt", Ok(()))]
#[case::contained_absolute_in_templates(HostNamedPaths::Contained, "<pb>/roles/r/templates/t.j2", Ok(()))]
#[case::contained_absolute_in_playbook_files(HostNamedPaths::Contained, "<pb>/files/p.txt", Ok(()))]
#[case::contained_absolute_in_tasks(
    HostNamedPaths::Contained,
    "<pb>/roles/r/tasks/main.yml",
    Err("is not inside the files or templates")
)]
#[case::contained_absolute_in_playbook(
    HostNamedPaths::Contained,
    "<pb>/secret.txt",
    Err("is not inside the files or templates")
)]
#[case::contained_absolute_outside(
    HostNamedPaths::Contained,
    "/etc/passwd",
    Err("is not inside the files or templates")
)]
#[case::contained_absolute_with_a_variable(
    HostNamedPaths::Contained,
    "<pb>/files/$EMPTY/a.txt",
    Err("is not inside the files or templates")
)]
#[case::contained_sibling_of_the_playbook(
    HostNamedPaths::Contained,
    "<pb>2/files/a.txt",
    Err("is not inside the files or templates")
)]
fn a_name_a_host_chose_is_read_as_the_mode_says(
    #[case] mode: HostNamedPaths,
    #[case] name: &str,
    #[case] expected: Result<(), &str>,
) {
    let tmp = crate::testing::scratch();
    let pb = tmp.path().join("pb");
    for file in [
        "roles/r/files/a.txt",
        "roles/r/templates/t.j2",
        "roles/r/meta.yml",
        "roles/r/tasks/main.yml",
        "files/p.txt",
        "secret.txt",
    ] {
        crate::testing::write(&pb, file, "x\n");
    }
    // The role's `tasks/main.yml` is also found by the bare name, as `main.yml`, beside the task.
    let origin = Origin {
        file_dir: pb.join("roles/r/tasks"),
        role_dir: Some(pb.join("roles/r")),
        parent_roles: Vec::new(),
        depth: 0,
        inherited: None,
    };
    let name = name.replace("<pb>", &pb.display().to_string());
    let untrusted: BTreeSet<String> = ["src".to_string()].into();
    let got = check_host_named(mode, &untrusted, "src", &name, "files", &origin, &pb);
    match (got, expected) {
        (Ok(()), Ok(())) => {}
        (Err(msg), Err(says)) => {
            assert!(
                msg.starts_with("the 'src' of this task was named by a managed host, and "),
                "{msg}"
            );
            assert!(msg.contains(says), "{msg}");
        }
        (got, expected) => panic!("{name}: got {got:?}, expected {expected:?}"),
    }
    // A name no host chose is the author's, whatever the mode.
    assert_eq!(
        check_host_named(mode, &BTreeSet::new(), "src", &name, "files", &origin, &pb),
        Ok(())
    );
}

/// A template is looked for under `templates`, the other plugins under `files`.
#[test]
fn the_subdirectory_is_the_plugin_s_own() {
    let tmp = crate::testing::scratch();
    let pb = tmp.path().join("pb");
    crate::testing::write(&pb, "roles/r/templates/t.j2", "x\n");
    crate::testing::write(&pb, "t.j2", "bare\n");
    let origin = Origin {
        file_dir: pb.join("roles/r/tasks"),
        role_dir: Some(pb.join("roles/r")),
        ..Origin::default()
    };
    let untrusted: BTreeSet<String> = ["src".to_string()].into();
    let read = |dir: &str| {
        check_host_named(
            HostNamedPaths::Contained,
            &untrusted,
            "src",
            "t.j2",
            dir,
            &origin,
            &pb,
        )
    };
    assert_eq!(read("templates"), Ok(()));
    // Looked for under `files`, the name is found beside the playbook, outside `files`.
    assert!(read("files").is_err());
}

/// A refusal of the contained mode names the argument and the value, so the operator can find
/// the task.
#[test]
fn the_contained_refusal_names_the_value() {
    let untrusted: BTreeSet<String> = ["cmd".to_string()].into();
    assert_eq!(
        check_host_named(
            HostNamedPaths::Contained,
            &untrusted,
            "cmd",
            "../up.sh",
            "files",
            &Origin::default(),
            Path::new("/pb"),
        ),
        Err("the 'cmd' of this task was named by a managed host, and '../up.sh' is not inside the files or templates directories of the playbook or the role (host_named_paths = contained)".into())
    );
}

/// Bytes past one frame that are in hand, rendered or decrypted, are staged as the very buffer
/// they were in: a base64 copy of them, and the decoded one before sending, tripled them.
#[test]
fn bytes_past_one_frame_are_staged_as_they_are() {
    let bytes = vec![b'x'; usize::try_from(ON_DISK_LEN).unwrap() + 1];
    let at = bytes.as_ptr();
    let BlobBody::Bytes(staged) = Payload::Bytes(bytes).blob().unwrap().body else {
        panic!("a large payload is staged from memory")
    };
    assert_eq!(staged.as_ptr(), at);
}
