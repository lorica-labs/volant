// SPDX-License-Identifier: GPL-3.0-or-later
//! What the ad hoc command settles about its host pattern before it runs anything.

use std::collections::HashSet;

use super::super::args::PlaybookArgs;
use super::super::hosts::{limit_names, play_hosts};
use super::Adhoc;
use crate::inventory::{Host, Inventory};
use crate::playbook::{self, Playbook};
use crate::render::Renderer;
use crate::stats::Refusal;

impl Adhoc {
    /// What `--limit` names, and what the reference settles once the pattern is resolved, before
    /// it runs anything. `Err(code)` ends the command. The hosts are listed for `--list-hosts`; a
    /// pattern that leaves no host is a warning, or the error of a `--limit` that leaves none
    /// (exit 1), unless the inventory has no host at all; and a command module with no `-a` is
    /// refused (exit 5).
    pub(in crate::cli) fn settle_hosts(
        &self,
        args: &PlaybookArgs,
        playbooks: &[Playbook],
        inventory: &Inventory,
        out: &mut Renderer,
    ) -> anyhow::Result<Result<Option<HashSet<String>>, i32>> {
        let limit =
            limit_names(args, inventory, out).map_err(|e| Refusal::plain(1, format!("{e:#}")))?;
        let Some(play) = playbooks.first().and_then(|pb| pb.plays.first()) else {
            return Ok(Ok(limit));
        };
        let limit_ref = limit.as_ref();
        Ok(match self.settle(play, inventory, limit_ref, out)? {
            Some(code) => Err(code),
            None => Ok(limit),
        })
    }

    fn settle(
        &self,
        play: &playbook::Play,
        inventory: &Inventory,
        limit: Option<&HashSet<String>>,
        out: &mut Renderer,
    ) -> anyhow::Result<Option<i32>> {
        let found = inventory.resolve_settings(&play.hosts);
        // Measured on ansible-core 2.19.12: with `host_pattern_mismatch = error` and no
        // `--limit`, the ad hoc command's own look at the pattern turns the refusal into a
        // warning, and the play then resolves its hosts itself, a template rendered first: `ansible
        // '{{"localhost"}}'` runs, `ansible nosuch` fails at the play.
        if limit.is_none()
            && !found.unmatched.is_empty()
            && matches!(
                crate::config::run().host_pattern_mismatch,
                crate::config::Mismatch::Error
            )
        {
            out.warning("No hosts matched, nothing to do", false);
            if self.list_hosts {
                println!("  hosts (0):");
                return Ok(Some(0));
            }
            if self.missing_args {
                eprintln!("[ERROR]: No argument passed to {} module", self.module);
                return Ok(Some(5));
            }
            self.deprecate_callbacks(out);
            return Ok(None);
        }
        let reaches = |host: &Host| limit.is_none_or(|allowed| allowed.contains(&host.name));
        let empty = !found.hosts.iter().any(reaches);
        let runs = !empty && !self.list_hosts && !self.missing_args;
        if runs && !out.is_oneline() && self.tree.is_none() {
            return Ok(None);
        }
        // Prints the warnings of the pattern, once: the run's own pass has not happened, and with
        // a callback to load the notices follow them.
        let hosts = play_hosts(inventory, play, limit, out, &mut HashSet::new(), false)?;
        if runs {
            self.deprecate_callbacks(out);
            return Ok(None);
        }
        let bare = inventory.all_host_names().is_empty();
        if empty && !bare && limit.is_some() {
            return Err(Refusal::plain(
                1,
                "Specified inventory, host pattern and/or --limit leaves us with no hosts to target."
                    .into(),
            ));
        }
        if empty && !bare && self.list_hosts {
            out.warning("No hosts matched, nothing to do", false);
        }
        if self.list_hosts {
            println!("  hosts ({}):", hosts.len());
            for host in &hosts {
                println!("    {}", host.name);
            }
            return Ok(Some(0));
        }
        if self.missing_args {
            eprintln!("[ERROR]: No argument passed to {} module", self.module);
            return Ok(Some(5));
        }
        if !bare {
            out.warning("No hosts matched, nothing to do", false);
        }
        self.deprecate_callbacks(out);
        // A template matches no host as it is written, but the play renders it before it runs:
        // measured on ansible-core 2.19.12, `ansible '{{"localhost"}}'` warns twice, then runs
        // on `localhost`.
        if play.hosts.contains("{{") {
            return Ok(None);
        }
        Ok(Some(0))
    }
}
