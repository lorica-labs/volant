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
