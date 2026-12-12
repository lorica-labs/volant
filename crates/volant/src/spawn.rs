// SPDX-License-Identifier: GPL-3.0-or-later
//! Starting a child process while other threads of the run start theirs.
//!
//! Where the platform has no `pipe2`, macOS among them, the standard library makes a child's
//! pipes with `pipe` and marks them close-on-exec a moment later. A process another thread
//! starts in that moment inherits both ends and keeps them open for as long as it lives. When
//! that process is a host's agent, which lives until the run ends, the first child's output
//! never reaches end of file, and the wait for it lasts the whole run: one host connecting while
//! another starts its agent hung the run. Every start that can happen while hosts connect goes
//! through [`SpawnAlone`], so no start falls inside another's moment.

use std::io;
use std::sync::{Mutex, PoisonError};

static STARTING: Mutex<()> = Mutex::new(());

/// `spawn`, with no other start of this process under way.
pub(crate) trait SpawnAlone {
    type Child;
    fn spawn_alone(&mut self) -> io::Result<Self::Child>;
}

impl SpawnAlone for tokio::process::Command {
    type Child = tokio::process::Child;
    fn spawn_alone(&mut self) -> io::Result<Self::Child> {
        let _alone = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
        self.spawn()
    }
}

impl SpawnAlone for std::process::Command {
    type Child = std::process::Child;
    fn spawn_alone(&mut self) -> io::Result<Self::Child> {
        let _alone = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
        self.spawn()
    }
}
