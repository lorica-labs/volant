// SPDX-License-Identifier: GPL-3.0-or-later
//! The ansible-core program names the binary answers to, and the subcommand each one runs.

use std::ffi::OsStr;
use std::path::Path;

/// Every ansible-core 2.19.12 program and the `volant` subcommand it behaves as.
pub const TOOLS: [(&str, &str); 9] = [
    ("ansible", "adhoc"),
    ("ansible-config", "config"),
    ("ansible-console", "console"),
    ("ansible-doc", "doc"),
    ("ansible-galaxy", "galaxy"),
    ("ansible-inventory", "inventory"),
    ("ansible-playbook", "playbook"),
    ("ansible-pull", "pull"),
    ("ansible-vault", "vault"),
];

/// The subcommand a program started as `program` (`argv[0]`) behaves as. A name whose subcommand
/// does not exist yet, like any other name, is `None`.
#[must_use]
pub fn subcommand_for(program: &OsStr) -> Option<&'static str> {
    let name = Path::new(program).file_name()?.to_str()?;
    match name {
        "ansible" => Some("adhoc"),
        "ansible-config" => Some("config"),
        "ansible-console" => Some("console"),
        "ansible-doc" => Some("doc"),
        "ansible-galaxy" => Some("galaxy"),
        "ansible-inventory" => Some("inventory"),
        "ansible-playbook" => Some("playbook"),
        "ansible-pull" => Some("pull"),
        "ansible-vault" => Some("vault"),
        _ => None,
    }
}

/// Prints argparse's usage error for `subcommand` started without the word it needs, and returns
/// its exit code. `--version` stands without that word, which clap's `subcommand_required` cannot
/// express. `choices` is how the usage line shows the word, `name` how the error does.
pub(super) fn missing_subcommand(subcommand: &str, choices: &str, name: &str) -> i32 {
    let started = std::env::args_os()
        .next()
        .and_then(|p| {
            Path::new(&p)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .filter(|name| name.starts_with("ansible-"))
        .unwrap_or_else(|| format!("volant {subcommand}"));
    eprintln!(
        "usage: {started} [-h] [--version] [-v] {choices} ...
{started}: error: the following arguments are required: {name}"
    );
    2
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case("ansible-inventory", Some("inventory"))]
    #[case("ansible-playbook", Some("playbook"))]
    #[case("ansible", Some("adhoc"))]
    #[case("/usr/bin/ansible", Some("adhoc"))]
    #[case("/usr/local/bin/ansible-playbook", Some("playbook"))]
    #[case("ansible-vault", Some("vault"))]
    #[case("ansible-doc", Some("doc"))]
    #[case("ansible-console", Some("console"))]
    #[case("ansible-pull", Some("pull"))]
    #[case("ansible-config", Some("config"))]
    #[case("ansible-galaxy", Some("galaxy"))]
    #[case("volant", None)]
    #[case("volant-playbook", None)]
    #[case("ansible-test", None)]
    #[case("ansible-playbook2", None)]
    #[case("", None)]
    fn only_a_name_in_the_table_is_captured(#[case] name: &str, #[case] want: Option<&str>) {
        assert_eq!(subcommand_for(OsStr::new(name)), want);
    }

    #[cfg(unix)]
    #[test]
    fn a_name_that_is_not_utf8_is_not_captured() {
        use std::os::unix::ffi::OsStrExt;
        assert_eq!(
            subcommand_for(OsStr::from_bytes(b"ansible-play\xffbook")),
            None
        );
    }
}
