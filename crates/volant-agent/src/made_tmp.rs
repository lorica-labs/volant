// SPDX-License-Identifier: GPL-3.0-or-later
//! Whether this agent's upload made its `remote_tmp`, and the warning the reference's module
//! gives for that.
//!
//! In ansible-core 2.19.12 a module that runs as the `become` user and needs a temporary
//! directory makes that user's `remote_tmp` when it is missing, and warns. It does so when it was
//! handed no temporary directory: with pipelining, and for every `become_user` but root. Nothing
//! else makes that directory, so the first such module warns and the next ones find it. Here the
//! upload makes it before any module runs, and leaves [`MADE_TMP_MARKER`] behind. The agent takes
//! the marker when it starts, and the first module that would have made the directory gives the
//! warning.
//!
//! The login user's own `remote_tmp` is left out: the reference also makes it, without a word,
//! for a task that copies a file, so whether a module finds it missing depends on the tasks
//! before it.

use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Map, Value};
use volant_protocol::modules::MADE_TMP_MARKER;

static PENDING: AtomicBool = AtomicBool::new(false);

/// Takes the marker the upload left beside this program, when the agent runs for a `become`
/// user. A marker the login user's agent finds is removed all the same.
pub fn claim() {
    let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
    else {
        return;
    };
    if std::fs::remove_file(dir.join(MADE_TMP_MARKER)).is_ok() && escalated() {
        PENDING.store(true, Ordering::Relaxed);
    }
}

/// Whether the agent runs as another user than the one who logged in: `sudo` names who started
/// it in `SUDO_UID`, and the controller's escalated commands name the login user in
/// `VOLANT_LOGIN_UID`.
fn escalated() -> bool {
    let me = uid();
    ["SUDO_UID", "VOLANT_LOGIN_UID"]
        .iter()
        .filter_map(|name| std::env::var(name).ok()?.trim().parse::<u32>().ok())
        .any(|login| login != me)
}

#[cfg(unix)]
fn uid() -> u32 {
    // SAFETY: `getuid` reads the calling process's own credentials and cannot fail.
    unsafe { libc::getuid() }
}

#[cfg(not(unix))]
fn uid() -> u32 {
    0
}

/// The warning a module gives if it needs a temporary directory, when the reference's module
/// would have made `remote_tmp` for it. `pipelined` is the task's
/// [`volant_protocol::modules::MODULE_TMP_ARG`].
pub fn warning(remote_tmp: &str, pipelined: bool) -> Option<String> {
    (PENDING.load(Ordering::Relaxed) && (pipelined || uid() != 0)).then(|| {
        format!(
            "Module remote_tmp {remote_tmp} did not exist and was created with a mode of 0700, \
             this may cause issues when running as another user. To avoid this, create the \
             remote_tmp dir with the correct permissions manually"
        )
    })
}

/// The user the reference makes a missing `remote_tmp` as, without a word, before the module runs:
/// the one who logged in, whom an absolute one has to serve without `become` too. `None` when it
/// leaves that to the module: with pipelining, and for a `become_user` that is not root.
pub fn maker(pipelined: bool) -> Option<u32> {
    if pipelined || (uid() != 0 && escalated()) {
        return None;
    }
    let login = std::env::var("VOLANT_LOGIN_UID").ok();
    Some(login.and_then(|id| id.trim().parse().ok()).unwrap_or(uid()))
}

/// Clears the claim once the module's result carries `warning`: the reference's next module
/// finds the directory.
pub fn settle(run: &crate::modules::Run, warning: Option<&str>) {
    if let (crate::modules::Run::Done(result), Some(warning)) = (run, warning) {
        given(&result.0, warning);
    }
}

fn given(result: &Map<String, Value>, warning: &str) {
    let warned = result
        .get("warnings")
        .and_then(Value::as_array)
        .is_some_and(|all| all.iter().any(|said| said.as_str() == Some(warning)))
        // A large result is not parsed here: the sentence is looked for in its text.
        || result
            .get(crate::python::AS_TEXT)
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains(warning));
    if warned {
        PENDING.store(false, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first module that gives the warning settles it; a module that gave none leaves it.
    #[test]
    fn the_warning_is_given_once() {
        assert_eq!(warning("/root/.ansible/tmp", true), None);
        PENDING.store(true, Ordering::Relaxed);
        let text = warning("/root/.ansible/tmp", true).unwrap();
        assert!(text.starts_with("Module remote_tmp /root/.ansible/tmp did not exist"));
        given(&Map::new(), &text);
        assert!(warning("/root/.ansible/tmp", true).is_some());
        let mut result = Map::new();
        result.insert("warnings".into(), Value::from(vec![text.clone()]));
        given(&result, &text);
        assert_eq!(warning("/root/.ansible/tmp", true), None);
    }
}
