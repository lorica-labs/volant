// SPDX-License-Identifier: GPL-3.0-or-later
//! The link that stands in for a host that is down.

use anyhow::Context as _;

use super::AgentLink;
use crate::spawn::SpawnAlone as _;

impl AgentLink {
    /// A link whose agent is already gone: the first batch asked over it fails as a lost
    /// connection does, which is what `wait_for_connection` expects of a host that is down.
    pub fn dead() -> anyhow::Result<Self> {
        let child = tokio::process::Command::new("sh")
            .args(["-c", "exit 0"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn_alone()
            .context("could not start the stand-in for a host that is down")?;
        let mut link = Self::new(child)?;
        link.stand_in = true;
        Ok(link)
    }

    /// Whether this link is [`AgentLink::dead`]'s, which no batch may be left to run on.
    pub fn is_stand_in(&self) -> bool {
        self.stand_in
    }
}
