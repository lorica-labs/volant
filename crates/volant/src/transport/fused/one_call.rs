// SPDX-License-Identifier: GPL-3.0-or-later
//! A link opened in one `ssh` where `ssh` shares no connection, as with OpenSSH for Windows: the
//! probe, the upload when the host lacks this controller's agent, and the start, in one command
//! ([`AgentCommands::link_command`]). Each call there is a full handshake, measured at 1.25 s
//! over a VPN, so a link that took two calls for a cached agent and four for a first contact
//! takes one for either.
//!
//! The command speaks first, one line: [`START_MARK`] before the agent starts, or
//! [`UPLOAD_MARK`] and the machine type when it wants the agent sent. The controller reads those
//! lines a byte at a time, so nothing of the agent's frames is taken with them. What the
//! bootstrap refuses, it refuses in the same words; anything this path does not know sends the
//! link the long way.
//!
//! A link with a `sudo` password to offer asks `sudo` for it in the same command
//! ([`SudoForm::Prompted`]): the password goes on stdin once `sudo`'s own prompt shows on stderr,
//! and never when `sudo` starts the command without asking. Without a password to offer, a
//! `sudo` that wants one sends the link the long way, whose probe says so in its own words.

use std::process::Stdio;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::process::Command;

use crate::agent::{AgentLink, AgentSource, Process};
use crate::spawn::SpawnAlone as _;

use super::super::agent_dir::{AgentCommands, START_MARK, UPLOAD_MARK};
use super::super::bootstrap::{
    Captured, EXIT_AGENT_UNRUNNABLE, EXIT_NOT_FUSED, EXIT_UNAME_FAILED, agent_file, cannot_run,
    first_words, not_sent, space_needed_kib, ssh_failed, upload_refused,
};
use super::super::control::not_started;
use super::super::defaults::{
    BecomeMethod, ConnectError, Escalation, INCORRECT_SUDO_PASSWORD, SshTarget,
};
use super::super::escalation::{
    SudoForm, escalated_command, preamble, preparing_for, refused_authentication, sudo_prompt,
    unreachable_message,
};
use super::{Held, expected, lock};

/// The streams of a link's `ssh`, and whether it is one the keeper held from an earlier run,
/// whose agent is running already.
struct Started {
    process: Process,
    stdin: Box<dyn AsyncWrite + Send + Unpin>,
    stdout: Box<dyn AsyncRead + Send + Unpin>,
    stderr: Box<dyn AsyncRead + Send + Unpin>,
    kept: bool,
}

impl SshTarget {
    /// The link, opened in one `ssh`, or `None` when it has to be opened the long way.
    #[expect(clippy::too_many_lines)]
    pub(in crate::transport) async fn open_in_one(
        &self,
        agents: &AgentSource,
        escalation: Option<&Escalation>,
    ) -> Result<Option<AgentLink>, ConnectError> {
        if escalation.is_some_and(|e| e.method != BecomeMethod::Sudo) {
            return Ok(None);
        }
        let key = self.refusal_key(escalation);
        if lock().contains(&key) {
            return Ok(None);
        }
        let Some(expected) = expected(agents).await else {
            return Ok(None);
        };
        let escalated = escalation.map(|e| (e, SudoForm::in_one(e)));
        let mut started = self.spawn_in_one(&expected, escalated).await?;
        // A kept link whose agent no longer answers is let go; the keeper then starts a new one,
        // once it has none left for this link.
        while started.kept {
            let mut link = AgentLink::new_relayed(started.process, started.stdin, started.stdout);
            Held::new(started.stderr).release(true);
            let shook = tokio::time::timeout(self.connect_timeout, link.handshake()).await;
            if matches!(shook, Ok(Ok(()))) {
                return Ok(Some(link));
            }
            started = self.spawn_in_one(&expected, escalated).await?;
        }
        let Started {
            mut process,
            mut stdin,
            mut stdout,
            stderr,
            ..
        } = started;
        let (held, mut prompts) = Held::watching(stderr, sudo_prompt());
        if let Some(password) = preamble(escalated) {
            let past = past_sudo(stdout, &mut stdin, &mut prompts, &held, &password);
            let Ok(past) = tokio::time::timeout(self.escalation_timeout(), past).await else {
                lock().insert(key);
                return Ok(None);
            };
            stdout = past?;
        }
        let mut said = String::new();
        let mut sent = None;
        while let Some(line) = read_line(&mut stdout).await {
            if line == START_MARK {
                held.forget();
                let started = async {
                    let mut link = AgentLink::new_relayed(process, stdin, stdout);
                    let shook = tokio::time::timeout(self.connect_timeout, link.handshake()).await;
                    matches!(shook, Ok(Ok(()))).then_some(link)
                };
                let link = started.await;
                held.release(link.is_some());
                if link.is_none() {
                    lock().insert(key);
                }
                return Ok(link);
            }
            match line
                .strip_prefix(UPLOAD_MARK)
                .and_then(|r| r.strip_prefix(' '))
            {
                Some(arch) if sent.is_none() => {
                    let file = match agent_file(agents, arch.trim()).await {
                        Ok(file) => file,
                        Err(err) => {
                            held.release(false);
                            return Err(preparing_for(err, escalation));
                        }
                    };
                    let size = file.bytes.len() as u64;
                    let header = format!("{size} {}\n", space_needed_kib(size));
                    // A host that gives up early closes the pipe; its exit status says why.
                    let _ = async {
                        stdin.write_all(header.as_bytes()).await?;
                        stdin.write_all(&file.bytes).await?;
                        stdin.flush().await
                    }
                    .await;
                    sent = Some(size);
                }
                _ => {
                    said.push_str(&line);
                    said.push('\n');
                }
            }
        }
        drop(stdin);
        let code = process.wait().await.ok().and_then(|status| status.code());
        let answer = Captured {
            code,
            stdout: said,
            stderr: held.said().await,
        };
        super::super::trace::result(&self.address, &answer);
        if ssh_failed(code) {
            return Err(ConnectError::Unreachable(unreachable_message(
                &answer.stderr,
                escalation.and_then(|e| e.password.as_deref()),
            )));
        }
        if let Some(err) = refused(&answer, sent, *prompts.borrow() > 0, self) {
            return Err(preparing_for(err, escalation));
        }
        lock().insert(key);
        Ok(None)
    }

    /// The `ssh` that runs [`AgentCommands::link_command`], as the escalated user when the link
    /// escalates, with its three pipes: through the keeper on Windows when the link is one to
    /// keep between runs, else a child of this controller. A link that offers `sudo` a password
    /// is never kept: the next run would find its agent escalated without being asked for it.
    async fn spawn_in_one(
        &self,
        expected: &[(&str, String)],
        escalated: Option<(&Escalation, SudoForm)>,
    ) -> Result<Started, ConnectError> {
        let script = self.link_command(expected);
        let remote = match escalated {
            None => script,
            Some(_) => format!(
                "{}exec {}",
                self.login_tmp(),
                escalated_command(escalated, &script)
            ),
        };
        let argv = self.ssh_argv(&remote);
        super::super::trace::exec(self, &argv);
        #[cfg(windows)]
        if preamble(escalated).is_none()
            && let Some(relayed) = self.relayed(&argv).await
        {
            let relayed =
                relayed.map_err(|why| ConnectError::Unreachable(format!("starting ssh: {why}")))?;
            return Ok(Started {
                process: Process::Kept(relayed.lent),
                stdin: Box::new(relayed.stdin),
                stdout: Box::new(relayed.stdout),
                stderr: Box::new(relayed.stderr),
                kept: relayed.kept,
            });
        }
        let mut child = Command::new(&argv[0])
            .args(&argv[1..])
            .envs(self.askpass_environment()?)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn_alone()
            .map_err(|e| ConnectError::Unreachable(format!("starting ssh: {}", not_started(&e))))?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(ConnectError::Unreachable(
                "ssh was started without its pipes".to_string(),
            ));
        };
        Ok(Started {
            process: child.into(),
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            stderr: Box::new(stderr),
            kept: false,
        })
    }
}

/// Why a command that ended before the agent started refused the link, in the bootstrap's
/// words; `None` for an answer this path does not know, which sends the link the long way.
/// `sent` is the byte count of the agent sent to it, if one was; `prompted`, whether `sudo` asked
/// for the password, which it then refused when it gave up before the command said a word.
fn refused(
    answer: &Captured,
    sent: Option<u64>,
    prompted: bool,
    target: &SshTarget,
) -> Option<ConnectError> {
    if prompted
        && sent.is_none()
        && answer.stdout.is_empty()
        && refused_authentication(&answer.stderr)
    {
        return Some(ConnectError::Become(INCORRECT_SUDO_PASSWORD.to_string()));
    }
    match (answer.code, sent) {
        (Some(EXIT_UNAME_FAILED), _) => Some(ConnectError::Unreachable(format!(
            "the remote shell failed: {}",
            first_words(&answer.stderr, "'uname -m' said nothing")
        ))),
        (Some(EXIT_AGENT_UNRUNNABLE), Some(_)) => Some(cannot_run(&answer.stderr)),
        (Some(EXIT_NOT_FUSED), Some(_)) => {
            Some(not_sent(answer.stdout.lines().last().unwrap_or("")))
        }
        (_, Some(size)) => upload_refused(target, size, answer),
        (_, None) => None,
    }
}

/// `out` once the command wrote its first byte there, writing `password` to `stdin` when
/// `sudo`'s prompt shows on the held stderr first. What `sudo` said up to its prompt is dropped,
/// as a link that starts is never shown it. A second prompt is the password refused. A `sudo`
/// that asks for something else, such as a second factor, times out and leaves the link to the
/// long way.
async fn past_sudo(
    mut out: Box<dyn AsyncRead + Send + Unpin>,
    stdin: &mut (impl AsyncWrite + Unpin),
    prompts: &mut tokio::sync::watch::Receiver<usize>,
    held: &Held,
    password: &[u8],
) -> Result<Box<dyn AsyncRead + Send + Unpin>, ConnectError> {
    loop {
        tokio::select! {
            first = out.read_u8() => return Ok(match first {
                Ok(first) => Box::new(std::io::Cursor::new([first]).chain(out)),
                Err(_) => out,
            }),
            Ok(()) = prompts.changed() => {
                if *prompts.borrow_and_update() > 1 {
                    return Err(ConnectError::Become(INCORRECT_SUDO_PASSWORD.to_string()));
                }
                held.forget();
                // A `sudo` that gives up closes the pipe; its exit status says why.
                let _ = async {
                    stdin.write_all(password).await?;
                    stdin.flush().await
                }
                .await;
            }
        }
    }
}

/// One line of `out`, without its end, read a byte at a time so nothing after it is taken from
/// the agent's frames. `None` at the end of the stream.
async fn read_line(out: &mut (impl AsyncRead + Unpin)) -> Option<String> {
    let mut line = Vec::new();
    loop {
        match out.read_u8().await {
            Ok(b'\n') => break,
            Ok(byte) => line.push(byte),
            Err(_) if line.is_empty() => return None,
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&line);
    Some(text.strip_suffix('\r').unwrap_or(&text).to_string())
}
