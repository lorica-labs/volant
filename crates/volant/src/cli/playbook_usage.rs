// SPDX-License-Identifier: GPL-3.0-or-later
//! The usage errors of `ansible-playbook`: the `usage:` block of the reference, then the error
//! line, exit 2. clap words its own errors differently, so these are printed by hand.

use clap::error::{ContextKind, ContextValue, ErrorKind};

/// What `ansible-playbook --help` prints in ansible-core 2.19.12. Its first paragraph is the
/// `usage:` block every usage error opens with; the rest follows an argparse error only.
const HELP: &str = include_str!("playbook_help.txt");

/// The usage block and `ansible-playbook: error: message` on standard error, and exit code 2. The
/// complete help follows when `with_help` is set, after the single space line the reference
/// prints between them: it does that for the errors argparse raises, not for the ones the
/// command raises once it has parsed.
pub(super) fn refuse(message: &str, with_help: bool) -> i32 {
    let usage = &HELP[..HELP.find("\n\n").expect("the help has a usage paragraph") + 1];
    eprintln!("{usage}ansible-playbook: error: {message}");
    if with_help {
        eprint!(" \n{HELP}");
    }
    2
}

/// The reference's wording and exit code for the usage errors clap would otherwise word itself: a
/// missing playbook, an unknown option, and a forks count that is no number. `None` for any other
/// error, which stays clap's.
#[must_use]
pub fn usage_error(err: &clap::Error) -> Option<i32> {
    let arg = match err.get(ContextKind::InvalidArg) {
        Some(ContextValue::String(arg)) => arg.clone(),
        Some(ContextValue::Strings(args)) => args.join(" "),
        _ => return None,
    };
    match err.kind() {
        ErrorKind::MissingRequiredArgument if arg.contains("<PLAYBOOK>") => Some(refuse(
            "the following arguments are required: playbook",
            true,
        )),
        ErrorKind::UnknownArgument => {
            let name = arg.split(' ').next().unwrap_or_default();
            Some(refuse(&format!("unrecognized arguments: {name}"), true))
        }
        ErrorKind::ValueValidation | ErrorKind::InvalidValue if arg.contains("--forks") => {
            let Some(ContextValue::String(value)) = err.get(ContextKind::InvalidValue) else {
                return None;
            };
            // A count below one is a number, refused by the command after it parsed.
            if value.parse::<i64>().is_ok() {
                return Some(refuse(
                    "The number of processes (--forks) must be >= 1",
                    false,
                ));
            }
            Some(refuse(
                &format!("argument -f/--forks: invalid tag_value value: '{value}'"),
                true,
            ))
        }
        _ => None,
    }
}
