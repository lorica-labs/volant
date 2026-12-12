// SPDX-License-Identifier: GPL-3.0-or-later
//! What one host's driver carries from one step to the next.

use tokio::sync::{mpsc, watch};

use super::super::coordinator::{Event, Progress};
use crate::compile::{Compiled, cleanup_before, rescue_start};
use crate::executor::prepare::PlayPlan;

/// Everything one host's driver carries from one step to the next: who it is, what it is
/// walking, and the watches every wait below opens on.
///
/// What a wait needs of this host is the same at every step, so it lives here rather than
/// travelling through each of them. Only `cleanup` moves underneath it.
pub(super) struct Driver<'a> {
    /// Where every word this host owes the coordinator, and every line it shows, goes.
    pub(super) tx: &'a mpsc::Sender<Event>,
    pub(super) name: &'a str,
    pub(super) plan: &'a PlayPlan,
    /// The batch's shared progress, written by the coordinator alone.
    pub(super) progress: watch::Receiver<Progress>,
    pub(super) stop: watch::Receiver<bool>,
    /// Set once the stop watch's sender is gone, so a dropped sender is never read as an
    /// interrupt and the selects below stop polling a branch that would otherwise resolve
    /// immediately forever.
    pub(super) stop_broken: bool,
    /// The index the `always` section this host is draining ends at, when it is draining one.
    /// The one index it carries that sits past a splice point, so the one a splice moves.
    pub(super) cleanup: Option<usize>,
    /// The block whose `rescue` takes the failure this host is draining inner `always`
    /// sections for, with the end of the `always` it was draining before that failure, if any.
    /// The block id never moves; the end moves with every splice, as `cleanup` does.
    pub(super) rescue: Option<(usize, Option<usize>)>,
    /// The `any_errors_fatal` step another host failed at, found when this host finished it. Read
    /// at the top of the host's loop, where it becomes a failure at that step.
    pub(super) peer_fatal: Option<usize>,
    /// The host's place in the batch's queue for forks, when it takes one step by step in the
    /// play's host order (`linear` with fewer forks than hosts).
    pub(super) place: Option<usize>,
}

impl Driver<'_> {
    /// Whether the run has been interrupted.
    pub(super) fn stopped(&self) -> bool {
        *self.stop.borrow()
    }

    /// At the flush point `at` closing the section a failed host walks for its handlers alone:
    /// whether the play or batch ended before it, which forgives the failure. Past it, nothing
    /// can: an end another host already reached in a later section does not count.
    pub(super) fn forgives(&self, forgivable: &mut bool, at: usize) -> bool {
        std::mem::take(forgivable) && self.progress.borrow().ending.range(..at).next().is_some()
    }

    /// Moves every index this host carries past a splice point by what the splice grew.
    pub(super) fn grow(&mut self, grown: usize) {
        if let Some(end) = self.cleanup.as_mut() {
            *end += grown;
        }
        if let Some((_, Some(end))) = self.rescue.as_mut() {
            *end += grown;
        }
    }

    /// Forgets the failure this host was leaving through: no section left to drain, no rescue
    /// waiting behind one.
    pub(super) fn recovered(&mut self) {
        self.cleanup = None;
        self.rescue = None;
    }

    /// Takes a failure at `index` into the rescue of block `id`: through the `always` of every
    /// block in between first, innermost first, then that rescue. Answers where the host goes
    /// next, or `None` when the run was interrupted on the way.
    pub(super) async fn enter_rescue(
        &mut self,
        c: &Compiled,
        index: usize,
        id: usize,
    ) -> Option<usize> {
        // The `always` this host was draining before this failure, which a failure inside an
        // inner `always` on the way to the same rescue does not change.
        let outer = match self.rescue {
            Some((pending, outer)) if pending == id => {
                self.rescue = None;
                outer
            }
            _ => self.cleanup,
        };
        let drain = cleanup_before(c, index, Some(id));
        let next = drain.map_or_else(|| rescue_start(c, index, id), |(next, _)| next);
        let grown = self.stepped_over(index + 1..next).await?;
        match drain {
            Some((_, end)) => {
                self.cleanup = Some(end + grown);
                self.rescue = Some((id, outer.map(|end| end + grown)));
            }
            // A rescue written **inside** the `always` this host was draining leaves the drain
            // where it is, moved by whatever the splices grew in front of its end; one written
            // outside ends it. Measured: `rest of the always` runs behind a rescued block
            // written in a cleanup, and stops as soon as an include between the failure and
            // that rescue grows the list.
            None => {
                self.cleanup = match outer {
                    Some(end) if next < end => Some(end + grown),
                    _ => None,
                };
            }
        }
        Some(next + grown)
    }
}
