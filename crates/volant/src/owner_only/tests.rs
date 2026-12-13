// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::testing::scratch;

/// A restricted directory, and a file made in it, pass the check; once everyone may write to the
/// directory it is refused, and the refusal names who may.
#[test]
fn a_private_directory_is_refused_once_someone_else_may_write_to_it() {
    let dir = scratch();
    let private = dir.path().join("private");
    std::fs::create_dir(&private).unwrap();
    restrict(&private).unwrap();
    assert_eq!(entries(&private), 1);
    check(&private).unwrap();
    let file = private.join("password");
    std::fs::write(&file, "x").unwrap();
    check(&file).unwrap();
    check_open(&File::open(&file).unwrap(), &file).unwrap();

    open_to_everyone(&private);
    assert_eq!(entries(&private), 2);
    let err = check(&private).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    assert!(
        err.to_string().contains("may be written by S-1-1-0"),
        "{err}"
    );
    assert!(check_not_public(&private).is_err());
    restrict(&private).unwrap();
    check_not_public(&private).unwrap();
}

/// Links of one run that make the same private directory at once each find it private, even
/// under a directory that lets every account write: one that found it a moment after another
/// made it once saw the access list it had inherited, refused it, and lost its agent.
#[test]
fn a_directory_made_private_is_never_seen_open() {
    use crate::agent::embedded::{check_private, create_private};
    use std::sync::{Arc, Barrier};

    let root = scratch();
    open_to_everyone(root.path());
    for round in 0..20 {
        let dir = root.path().join(round.to_string());
        let barrier = Arc::new(Barrier::new(8));
        let links: Vec<_> = (0..8)
            .map(|_| {
                let (dir, barrier) = (dir.clone(), Arc::clone(&barrier));
                std::thread::spawn(move || {
                    barrier.wait();
                    create_private(&dir).and_then(|()| check_private(&dir))
                })
            })
            .collect();
        for link in links {
            link.join().unwrap().unwrap();
        }
    }
}
