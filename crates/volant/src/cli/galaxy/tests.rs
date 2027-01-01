// SPDX-License-Identifier: GPL-3.0-or-later

/// `role` goes first only when no kind is named and the arguments are not a plain question.
#[test]
fn an_unnamed_kind_is_a_role() {
    let run = |args: &[&str]| -> Vec<String> {
        super::implicit_role(args.iter().map(Into::into).collect())
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    };
    assert_eq!(
        run(&["install", "-r", "r.yml"]),
        ["role", "install", "-r", "r.yml"]
    );
    assert_eq!(run(&["collection", "list"]), ["collection", "list"]);
    assert_eq!(run(&["-v", "role", "list"]), ["-v", "role", "list"]);
    assert_eq!(run(&["--version"]), ["--version"]);
    assert!(run(&[]).is_empty());
}
