// SPDX-License-Identifier: GPL-3.0-or-later
//! How a link escalates through `sudo`: the command forms and the exchange that precedes the agent.

use super::super::defaults::{ConnectError, Escalation};
use super::super::shell::single_quoted;

/// Which `sudo` form a remote link uses. The escalation probe settles it and the link itself then
/// uses the same one, so the two can never disagree about whether a password is offered.
///
/// `-n` is the form for a `sudo` that will not ask for anything: it never reads stdin, so
/// nothing may be written to a link opened this way. That covers a `NOPASSWD` rule as much as
/// an authentication still cached, and neither can be told from the other before asking.
///
/// `-k -S -p ''` is the form for a `sudo` that does ask, and `-k` there is not optional.
/// Measured on `sudo` 1.9.15p5 and `sudo-rs` 0.2.13: while a previous authentication is still
/// cached, `-S` does not read stdin at all, and the password written there would be read by the
/// agent as the first bytes of its first frame. `-k` drops that cached authentication, so `-S`
/// always consumes exactly the one line written for it.
///
/// `-S -p <prompt>` is the form of a link opened in one `ssh` with a password to offer, before
/// anything is known of the host's `sudo`. Its prompt is [`sudo_prompt`], which `sudo` writes on
/// stderr when, and only when, it reads a password; the controller writes the password once it
/// sees that prompt, and a `sudo` that needs none starts the command without a word. A second
/// prompt is the first password refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::transport) enum SudoForm {
    NoPrompt,
    ReadStdin,
    Prompted,
}

impl SudoForm {
    fn flags(self) -> Vec<&'static str> {
        match self {
            SudoForm::NoPrompt => vec!["-n"],
            SudoForm::ReadStdin => vec!["-k", "-S", "-p", ""],
            SudoForm::Prompted => vec!["-S", "-p", sudo_prompt()],
        }
    }

    /// The form a link opened in one `ssh` starts with: it asks for the password it has to offer.
    pub(in crate::transport) fn in_one(escalation: &Escalation) -> SudoForm {
        match escalation.password {
            Some(_) => SudoForm::Prompted,
            None => SudoForm::NoPrompt,
        }
    }
}

/// The prompt of [`SudoForm::Prompted`]: a word no host prints by chance, the same for the whole
/// run, without the `%` that `sudo` would expand.
pub(in crate::transport) fn sudo_prompt() -> &'static str {
    static PROMPT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PROMPT.get_or_init(|| become_success().replacen("BECOME-SUCCESS", "SUDO-PROMPT", 1))
}

/// One escalation and the `sudo` form settled for it, or `None` for a link that does not
/// escalate at all.
type Escalated<'a> = Option<(&'a Escalation, SudoForm)>;

/// The `sudo` password, as the bytes written to the child before any frame. Built here and
/// nowhere else, so the only thing that ever holds it is a `Vec<u8>` on its way to a pipe.
///
/// Nothing is written for the form that never reads stdin. A `sudo` that needs no
/// authentication leaves the line on the pipe, where the agent reads it as its first frame
/// header and then never answers; [`SudoForm::Prompted`] writes it only after `sudo` asked.
pub(in crate::transport) fn preamble(escalated: Escalated<'_>) -> Option<Vec<u8>> {
    let (escalation, form) = escalated?;
    if form == SudoForm::NoPrompt {
        return None;
    }
    Some(password_line(escalation.password.as_ref()?))
}

/// The line a password is written as: the password up to its first line end, then one `\n`.
/// `sudo` and `su` stop reading at the first `\r` or `\n`, so whatever followed it, such as
/// the `\n` after a password read from a file with CRLF line ends, would be left on the pipe
/// for the agent to read as the start of its first frame.
pub(super) fn password_line(password: &str) -> Vec<u8> {
    let line = password.split(['\r', '\n']).next().unwrap_or_default();
    format!("{line}\n").into_bytes()
}

/// `sudo`'s words up to `-u`: `become_exe` or `sudo`, then `become_flags` or `-H`, then the
/// probed form's own. The reference's default flags are `-H -S -n`; the last two are what the
/// probed form decides here, so only `-H` stands in for them.
///
/// The form that writes a password drops `-n` from `become_flags` first, as the reference does
/// when it has a password to send: a `sudo` told never to ask refuses the line it is given.
fn sudo_words(escalation: &Escalation, form: SudoForm) -> Vec<String> {
    let mut words = if escalation.exe.is_empty() {
        vec!["sudo".to_string()]
    } else {
        escalation.exe.clone()
    };
    match &escalation.flags {
        None => words.push("-H".to_string()),
        Some(flags) if form != SudoForm::NoPrompt => {
            words.extend(flags.iter().filter_map(|flag| interactive(flag)));
        }
        Some(flags) => words.extend(flags.iter().cloned()),
    }
    words.extend(form.flags().into_iter().map(ToString::to_string));
    words
}

/// One `become_flags` word with its non-interactive switch taken out, the way sudo.py rewrites
/// it: `-n` and `--non-interactive` go, and a cluster of short flags loses its `n`
/// (its `^(-\w*)n(\w*.*)` pattern, whose greedy `\w*` finds the last `n` of the leading run
/// of word characters).
pub(in crate::transport) fn interactive(flag: &str) -> Option<String> {
    if flag == "-n" || flag == "--non-interactive" {
        return None;
    }
    let Some(cluster) = flag.strip_prefix('-').filter(|rest| !rest.starts_with('-')) else {
        return Some(flag.to_string());
    };
    let run = cluster
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(cluster.len());
    Some(match cluster[..run].rfind('n') {
        Some(at) => format!("-{}{}", &cluster[..at], &cluster[at + 1..]),
        None => flag.to_string(),
    })
}

/// One remote command as the escalated user, or unchanged when the link does not escalate.
///
/// The command travels as a single word to an inner `sh -c` rather than straight to `sudo`,
/// because `remote_tmp` starts with `~`: the outer remote shell would expand it to the
/// *connecting* user's home, which is the one directory an unprivileged `become_user` may not
/// be able to enter. Inside the shell `sudo -H` starts, `~` is the escalated user's own home,
/// so the agent is cached where that user can read it and nowhere else.
///
/// A `sudo_chdir` is the inner shell's first move, so the command runs there and a directory that
/// is not there fails it with the shell's own `cd` complaint.
pub(in crate::transport) fn escalated_command(escalated: Escalated<'_>, command: &str) -> String {
    match escalated {
        None => command.to_string(),
        Some((escalation, _)) => {
            let command = match &escalation.chdir {
                Some(dir) => format!("cd {} && {command}", single_quoted(dir)),
                None => command.to_string(),
            };
            format!(
                "{}sh -c {}",
                sudo_prefix(escalated),
                single_quoted(&command)
            )
        }
    }
}

/// `sudo -H ... --`, up to but not including the agent, as shell words for a remote command.
/// Empty without escalation, so one `format!` covers both cases at every call site.
pub(in crate::transport) fn sudo_prefix(escalated: Escalated<'_>) -> String {
    let Some((escalation, form)) = escalated else {
        return String::new();
    };
    let words = sudo_words(escalation, form)
        .iter()
        .map(|word| single_quoted(word))
        .collect::<Vec<_>>()
        .join(" ");
    if escalation.user.is_empty() {
        return format!("{words} -- ");
    }
    format!("{words} -u {} -- ", single_quoted(&escalation.user))
}

/// Who a bootstrap command runs as: the connecting user, or the escalated one through `sudo`
/// in its settled form, both over plain pipes; or the escalated one through `su`, over a
/// terminal.
#[derive(Clone, Copy)]
pub(in crate::transport) enum RunAs<'a> {
    Direct(Escalated<'a>),
    Su(&'a Escalation),
}

/// A bootstrap failure on an escalated link, said to be about that user's agent.
pub(in crate::transport) fn preparing_for(
    err: ConnectError,
    escalation: Option<&Escalation>,
) -> ConnectError {
    match (err, escalation) {
        (ConnectError::Unreachable(msg), Some(e)) => {
            ConnectError::Unreachable(format!("preparing the agent for user {}: {msg}", e.user))
        }
        (err, _) => err,
    }
}

/// The line the command behind `su` prints once `su` has let it in and its terminal is raw:
/// everything before it is `su` talking, everything after it is the command's own. A fresh one
/// for every `su`, like the reference's `BECOME-SUCCESS-<random>`, so nothing printed before
/// `su` lets the command in can pass for it.
pub(in crate::transport) fn become_success() -> String {
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seed = format!(
        "{:?} {} {}",
        std::time::SystemTime::now(),
        std::process::id(),
        COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    format!(
        "VOLANT-BECOME-SUCCESS-{}",
        &blake3::hash(seed.as_bytes()).to_hex()[..32]
    )
}
