// SPDX-License-Identifier: GPL-3.0-or-later
//! Where each host of a batch stands, and the two figures a publish reads from it over the live
//! hosts, kept up to date as reports arrive instead of counted again at every report.
//!
//! A publish runs once per report, one per host per step. Counting the live lists and the lowest
//! frontier over every host at each one made a step cost the square of the batch's size: three
//! thousand local hosts ran six times slower than a thousand.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Default)]
pub(in crate::executor::coordinator) struct Frontier {
    /// The index each host has finished every step through.
    at: HashMap<String, usize>,
    /// The two live lists, and the failed and removed sets they were cut with.
    lists: Option<Lists>,
    /// The lowest frontier among the live hosts, and how many of them stand at it.
    low: Option<Low>,
}

struct Lists {
    lost: HashSet<String>,
    removed: HashSet<String>,
    live: Arc<[String]>,
    left: Arc<[String]>,
}

struct Low {
    /// The live list it was counted over: another list counts again.
    hosts: Arc<[String]>,
    /// `None` while a live host has reported nothing, which sorts below every index.
    min: Option<usize>,
    count: usize,
}

impl Frontier {
    pub(in crate::executor::coordinator) fn get(&self, host: &str) -> Option<&usize> {
        self.at.get(host)
    }

    /// Sets a host's frontier outright, which may lower it: the low mark is counted again.
    pub(in crate::executor::coordinator) fn insert(&mut self, host: String, index: usize) {
        self.at.insert(host, index);
        self.low = None;
    }

    /// Moves a host's frontier forward. A host that stood at the low mark leaves it, and the
    /// mark is counted again only once nobody stands there. A host that is not live may lower
    /// the count by mistake, which only counts again sooner.
    pub(in crate::executor::coordinator) fn advance(&mut self, host: &str, index: usize) {
        let old = self.at.insert(host.to_string(), index);
        if let Some(low) = &mut self.low
            && low.min == old
        {
            low.count = low.count.saturating_sub(1);
            if low.count == 0 {
                self.low = None;
            }
        }
    }

    /// The live lists for these failed and removed hosts: the ones built for the same two sets
    /// last time, or what `build` makes of them.
    pub(in crate::executor::coordinator) fn lists(
        &mut self,
        lost: &HashSet<String>,
        removed: &HashSet<String>,
        build: impl FnOnce() -> (Arc<[String]>, Arc<[String]>),
    ) -> (Arc<[String]>, Arc<[String]>) {
        if let Some(lists) = &self.lists
            && lists.lost == *lost
            && lists.removed == *removed
        {
            return (Arc::clone(&lists.live), Arc::clone(&lists.left));
        }
        let (live, left) = build();
        self.lists = Some(Lists {
            lost: lost.clone(),
            removed: removed.clone(),
            live: Arc::clone(&live),
            left: Arc::clone(&left),
        });
        (live, left)
    }

    /// The lowest frontier among `live`, `None` while one of them has reported nothing.
    pub(in crate::executor::coordinator) fn completed_through(
        &mut self,
        live: &Arc<[String]>,
    ) -> Option<usize> {
        if let Some(low) = &self.low
            && Arc::ptr_eq(&low.hosts, live)
        {
            return low.min;
        }
        let min = live.iter().map(|h| self.at.get(h).copied()).min().flatten();
        let count = live
            .iter()
            .filter(|h| self.at.get(*h).copied() == min)
            .count();
        self.low = Some(Low {
            hosts: Arc::clone(live),
            min,
            count,
        });
        min
    }
}

impl super::Coordinator<'_> {
    /// Files one finished step and moves that host's frontier: the index it has finished every
    /// step through, which is the only figure a barrier may open on.
    ///
    /// The frontier is not the highest index a host has mentioned. A driver collecting a batch
    /// decides where it goes next before the batch has run, and tells the coordinator about the
    /// steps it stepped over there and then, so a report for step 9 can arrive while step 7 is
    /// still on the wire. Counting the highest would open another host's `hostvars` barrier on
    /// work this one has not started. A gap closes when the batch reports; a gap that never
    /// closes belongs to a host that failed or went unreachable, and such a host is out of the
    /// live set, so nothing waits on it.
    pub(in crate::executor::coordinator) fn finished(
        &mut self,
        done: &mut HashSet<(String, usize)>,
        host: &str,
        index: usize,
    ) {
        done.insert((host.to_string(), index));
        let mut next = self.frontier.get(host).map_or(0, |reached| reached + 1);
        let mut reached = None;
        while done.contains(&(host.to_string(), next)) {
            reached = Some(next);
            next += 1;
        }
        if let Some(reached) = reached {
            self.frontier.advance(host, reached);
        }
    }

    /// Forgets what was kept about a step the run is past. Kept to the end of the play, it grew
    /// with every task a host ran. A step a host's frontier has not reached stays marked done.
    pub(in crate::executor::coordinator) fn retire(
        &self,
        index: usize,
        hosts: &[String],
        done: &mut HashSet<(String, usize)>,
        started: &mut HashMap<usize, HashSet<String>>,
        names: &mut HashMap<(String, usize), String>,
    ) {
        started.remove(&index);
        for host in hosts {
            let key = (host.clone(), index);
            names.remove(&key);
            if self
                .frontier
                .get(host)
                .is_some_and(|&reached| reached >= index)
            {
                done.remove(&key);
            }
        }
    }
}
