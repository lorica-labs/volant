// SPDX-License-Identifier: GPL-3.0-or-later
//! A link opened in one `ssh` rather than two: the bootstrap probe and the start of the agent in
//! a single command, tried first and given up without a word when the host is not ready for it.
//!
//! The probe's job is to say whether the cached agent is this controller's build, and, for a link
//! that escalates, which `sudo` form the host takes. Both are known in advance on a host that ran
//! before: the controller holds the build each machine type gets, and `sudo -n` is the form the
//! probe tries first. So the command checks the directory as the probe does, compares the cached
//! agent's `--version --build-id` with the build for this `uname -m`, and starts it under
//! `sudo -n`. Anything else, a missing or other build, a directory the checks refuse, a `sudo` that
//! wants a password, ends the attempt before the handshake, and the probe, the upload and the
//! start run as they always do, with the words they always use.

use std::collections::BTreeSet;
use std::process::Stdio;
use std::sync::Mutex;

use std::io::Write as _;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::{oneshot, watch};

use crate::agent::{AgentLink, AgentSource};
use crate::spawn::SpawnAlone as _;

use super::agent_dir::AgentCommands;
use super::bootstrap::{EXIT_NOT_FUSED, triple_for};
use super::defaults::{BecomeMethod, Escalation, SshTarget};
use super::escalation::{SudoForm, escalated_command};

mod one_call;

/// The machine types the controller ships an agent for, as `case` patterns of `uname -m`, with
/// the name [`triple_for`] knows each by.
const MACHINES: [(&str, &str); 2] = [("x86_64|amd64", "x86_64"), ("aarch64|arm64", "aarch64")];

/// The hosts, users and escalations of this run whose attempt failed for a reason a later link
/// would meet again (a `sudo` that wants a password): they open the long way from then on.
static REFUSED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

impl SshTarget {
    /// The link, opened in one `ssh`, or `None` when it has to be opened the long way.
    pub(super) async fn open_fused(
        &self,
        agents: &AgentSource,
        escalation: Option<&Escalation>,
    ) -> Option<AgentLink> {
        if escalation.is_some_and(|e| e.method != BecomeMethod::Sudo) {
            return None;
        }
        let key = self.refusal_key(escalation);
        if lock().contains(&key) {
            return None;
        }
        let expected = expected(agents).await?;
        let fused = self.fused_command(&expected);
        let escalated = escalation.map(|e| (e, SudoForm::NoPrompt));
        let remote = match escalated {
            None => fused,
            Some(_) => format!("exec {}", escalated_command(escalated, &fused)),
        };
        let mut argv = self.ssh_argv(&remote);
        // The held stderr is forwarded whole once the agent answers.
        super::session::quiet(&mut argv);
        super::trace::exec(self, &argv);
        let mut child = Command::new(&argv[0])
            .args(&argv[1..])
            .envs(self.askpass_environment().ok()?)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn_alone()
            .ok()?;
        let held = Held::new(child.stderr.take()?);
        let mut link = AgentLink::new(child).ok()?;
        if let Ok(Ok(())) = tokio::time::timeout(self.connect_timeout, link.handshake()).await {
            held.release(true);
            return Some(link);
        }
        held.release(false);
        // A build that is missing or another one is mended by the upload; anything else would
        // refuse the next link the same way.
        if link.exit_code().await != Some(EXIT_NOT_FUSED) {
            lock().insert(key);
        }
        None
    }
}

impl SshTarget {
    /// The host, user and escalation an attempt is remembered by in [`REFUSED`].
    fn refusal_key(&self, escalation: Option<&Escalation>) -> String {
        format!(
            "{}:{}:{}:{}",
            self.address,
            self.port.unwrap_or(22),
            self.user.as_deref().unwrap_or(""),
            escalation.map_or("", |e| e.user.as_str())
        )
    }
}

fn lock() -> std::sync::MutexGuard<'static, BTreeSet<String>> {
    REFUSED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The line each machine type's agent answers `--version --build-id` with, for the agents this
/// controller holds. Each file is read and hashed once per run. `None` when there is none, or
/// when an agent the controller holds cannot be found or read: the long way then says why,
/// where leaving that machine type out would only make its host refuse the attempt unexplained.
async fn expected(agents: &AgentSource) -> Option<Vec<(&'static str, String)>> {
    let mut out = Vec::new();
    for (pattern, machine) in MACHINES {
        let Some(path) = agents.held_for_target(triple_for(machine)?).ok()? else {
            continue;
        };
        let agents = agents.clone();
        let file = tokio::task::spawn_blocking(move || agents.read(&path))
            .await
            .ok()?
            .ok()?;
        let line = format!("volant-agent {} {}", env!("CARGO_PKG_VERSION"), file.hash);
        out.push((pattern, line));
    }
    (!out.is_empty()).then_some(out)
}

/// The link's stderr, held back until the handshake says whose it is: the agent's, copied on to
/// the controller's stderr from then on, or a refusing `sudo`'s, dropped unread, or a failed
/// command's, read to its end for the reason it gives.
struct Held(
    oneshot::Sender<Then>,
    tokio::task::JoinHandle<()>,
    std::sync::Arc<Mutex<Vec<u8>>>,
);

/// What becomes of a held stderr.
enum Then {
    Forward,
    Drop,
    Keep,
}

impl Held {
    fn new(pipe: impl AsyncRead + Send + Unpin + 'static) -> Held {
        Held::watching(pipe, "").0
    }

    /// A held stderr, and the count of the times `prompt` appeared on it, [`forget`](Held::forget)
    /// or not. An empty `prompt` is never counted.
    fn watching(
        mut pipe: impl AsyncRead + Send + Unpin + 'static,
        prompt: &'static str,
    ) -> (Held, watch::Receiver<usize>) {
        let (tx, mut rx) = oneshot::channel();
        let (seen, prompts) = watch::channel(0);
        let held = std::sync::Arc::new(Mutex::new(Vec::new()));
        let (kept, forwarded) = (std::sync::Arc::clone(&held), std::sync::Arc::clone(&held));
        // The end of what was read, too short to hold a whole prompt: one split between two reads
        // is still counted once.
        let mut tail = Vec::new();
        let mut keep = move |bytes: &[u8]| {
            kept.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend_from_slice(bytes);
            if prompt.is_empty() {
                return;
            }
            tail.extend_from_slice(bytes);
            let found = tail
                .windows(prompt.len())
                .filter(|w| *w == prompt.as_bytes())
                .count();
            if found > 0 {
                seen.send_modify(|n| *n += found);
            }
            tail.drain(..tail.len().saturating_sub(prompt.len() - 1));
        };
        let task = tokio::spawn(async move {
            let mut chunk = [0u8; 4096];
            let then = loop {
                tokio::select! {
                    decided = &mut rx => break decided.unwrap_or(Then::Drop),
                    read = pipe.read(&mut chunk) => match read {
                        Ok(0) | Err(_) => break (&mut rx).await.unwrap_or(Then::Drop),
                        Ok(n) => keep(&chunk[..n]),
                    },
                }
            };
            match then {
                Then::Drop => return,
                Then::Keep => {
                    while let Ok(n @ 1..) = pipe.read(&mut chunk).await {
                        keep(&chunk[..n]);
                    }
                    return;
                }
                Then::Forward => {}
            }
            let _ = std::io::stderr().write_all(&std::mem::take(&mut *lock_held(&forwarded)));
            while let Ok(n @ 1..) = pipe.read(&mut chunk).await {
                let _ = std::io::stderr().write_all(&chunk[..n]);
            }
        });
        (Held(tx, task, held), prompts)
    }

    /// Drops what was held so far: what `ssh` and the command said before the agent started,
    /// such as a host key added to a known hosts file, which a link that probes first never
    /// shows either.
    fn forget(&self) {
        lock_held(&self.2).clear();
    }

    fn release(self, forward: bool) {
        let _ = self
            .0
            .send(if forward { Then::Forward } else { Then::Drop });
    }

    /// Everything the command wrote on its stderr, once it has ended. A descendant that keeps
    /// the pipe open gets two seconds.
    async fn said(self) -> String {
        let _ = self.0.send(Then::Keep);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), self.1).await;
        String::from_utf8_lossy(&std::mem::take(&mut *lock_held(&self.2))).into_owned()
    }
}

fn lock_held(held: &Mutex<Vec<u8>>) -> std::sync::MutexGuard<'_, Vec<u8>> {
    held.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(all(test, unix))]
mod tests;
