// SPDX-License-Identifier: GPL-3.0-or-later
//! The process behind a link: a child of this controller, or on Windows an `ssh` the keeper of
//! kept links relays (see `transport::keeper`).

use std::io;
use std::process::ExitStatus;

use tokio::process::Child;

pub(crate) enum Process {
    Child(Box<Child>),
    #[cfg(windows)]
    Kept(crate::transport::Lent),
}

impl From<Child> for Process {
    fn from(child: Child) -> Self {
        Process::Child(Box::new(child))
    }
}

impl Process {
    pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        match self {
            Process::Child(child) => child.try_wait(),
            #[cfg(windows)]
            Process::Kept(lent) => Ok(lent.try_wait()),
        }
    }

    pub(crate) async fn wait(&mut self) -> io::Result<ExitStatus> {
        match self {
            Process::Child(child) => child.wait().await,
            #[cfg(windows)]
            Process::Kept(lent) => Ok(lent.wait().await),
        }
    }

    pub(super) fn start_kill(&mut self) -> io::Result<()> {
        match self {
            Process::Child(child) => child.start_kill(),
            #[cfg(windows)]
            Process::Kept(lent) => {
                lent.start_kill();
                Ok(())
            }
        }
    }
}

impl super::AgentLink {
    /// Ends the link: the agent stops once its input closes, and is killed if it is still
    /// running two seconds later. A link the keeper relays whose agent is idle and well is
    /// handed back to it instead, which keeps the agent for the next run.
    pub async fn shutdown(mut self) {
        #[cfg(windows)]
        if let Process::Kept(lent) = &mut self.child
            && self.ready
            && self.batch.is_none()
            && !self.died
            && !self.tty
        {
            return lent.hand_back(self.stdin.take()).await;
        }
        drop(self.stdin.take());
        if self.tty {
            let _ = self.child.start_kill();
        }
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), self.child.wait()).await;
        let _ = self.child.start_kill();
    }
}
