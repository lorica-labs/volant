// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a run's plays come from: the playbook files of `volant playbook`, or the one play of
//! `volant adhoc`.

use std::path::PathBuf;

use super::adhoc::Adhoc;
use super::args::PlaybookArgs;
use crate::playbook::{self, Playbook, Rendering};

pub(super) enum Plays<'a> {
    /// The playbook files `args.playbooks` names.
    Files,
    /// The one play `volant adhoc` builds, shown through the `minimal` callback.
    Adhoc(&'a Adhoc),
    /// The playbook files, run by `volant shadow replay` with every host answered from the
    /// recording.
    Replay(&'a std::sync::Arc<crate::shadow::replay::Replay>),
}

impl Plays<'_> {
    /// The run's renderer: on stderr for a replay, whose report is what stdout carries.
    pub(super) fn renderer(
        &self,
        choice: anstream::ColorChoice,
        verbosity: u8,
    ) -> crate::render::Renderer {
        let out = crate::render::Renderer::new(choice, verbosity);
        if matches!(self, Plays::Replay(_)) {
            out.on_stderr(choice)
        } else {
            out
        }
    }

    /// The recording a replay answers the hosts from; a replay starts no agent at all.
    pub(super) fn replay(&self) -> Option<std::sync::Arc<crate::shadow::replay::Replay>> {
        match self {
            Plays::Replay(replay) => Some(std::sync::Arc::clone(replay)),
            Plays::Files | Plays::Adhoc(_) => None,
        }
    }

    /// The file of each playbook the command line names; an ad hoc play is written nowhere, and its directory
    /// is `--playbook-dir` or the working one.
    pub(super) fn files(
        &self,
        args: &PlaybookArgs,
        rendering: &Rendering<'_>,
    ) -> anyhow::Result<Vec<PathBuf>> {
        match self {
            Plays::Files | Plays::Replay(_) => rendering.files(&args.playbooks),
            Plays::Adhoc(adhoc) => Ok(vec![adhoc.file()]),
        }
    }

    /// The playbooks of `files`, which [`Plays::files`] returned.
    pub(super) fn load(
        &self,
        files: &[PathBuf],
        rendering: &Rendering<'_>,
        out: &mut crate::render::Renderer,
    ) -> anyhow::Result<Vec<Playbook>> {
        match self {
            Plays::Files | Plays::Replay(_) => {
                rendering.add_plugin_dirs(files)?;
                let playbooks = files
                    .iter()
                    .map(|p| playbook::load_rendering(p, rendering))
                    .collect();
                for warning in rendering.take_warnings() {
                    out.warning(&warning, false);
                }
                for name in files.iter().filter_map(|p| rendering.collection_of(p)) {
                    out.verbose(1, &format!("running playbook inside collection {name}"));
                }
                playbooks
            }
            Plays::Adhoc(adhoc) => Ok(vec![adhoc.playbook()?]),
        }
    }
}

/// Runs the playbooks and returns the process exit code.
pub fn run(mut args: PlaybookArgs) -> i32 {
    if args.version {
        println!("{}", super::announce::version_line());
        return 0;
    }
    let (verbosity, diff) = crate::config::cli_defaults();
    args.verbose = args.verbose.saturating_add(verbosity);
    args.diff |= diff;
    super::run::drive(&args, &Plays::Files)
}

/// Runs the playbooks of `args` with every task that would reach a host answered by `replay`,
/// and returns the process exit code.
pub(crate) fn replay(
    args: &PlaybookArgs,
    replay: &std::sync::Arc<crate::shadow::replay::Replay>,
) -> i32 {
    super::run::drive(args, &Plays::Replay(replay))
}
