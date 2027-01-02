// SPDX-License-Identifier: GPL-3.0-or-later
//! What the hosts that reached one include step asked for, grouped for the splice.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use crate::compile::{Compiled, Grafted, Section, Step, StepKind};
use crate::executor::include::IncludeGroup;
use crate::render::Renderer;
use crate::roles::RoleKind;
use crate::stats::{Outcome, Stats};

use super::types::Event;

/// One `included:` line.
pub(super) struct Line {
    /// What it names.
    pub what: String,
    /// The hosts that show it.
    pub hosts: Vec<String>,
    /// The item's label.
    pub label: Option<String>,
    /// The files its static imports read, which `-vv` names in front of it.
    pub announced: Vec<String>,
    /// The `[ERROR]` blocks behind it, see [`IncludeGroup::refused`].
    pub refused: Vec<crate::render::ErrorBlock>,
    /// The warnings behind it, see [`IncludeGroup::reserved`].
    pub reserved: Vec<String>,
}

impl Line {
    /// Prints it, once per host under `free`, where each host's include is a result of its own.
    ///
    /// Measured on ansible-core 2.19.12: one `ok` per host per item, so a two-item loop over two
    /// hosts counts four. The statement's own aggregate counts nothing, which is what keeps
    /// `h1 ok=10` at ten.
    pub(super) fn show(&self, free: bool, out: &mut Renderer, stats: &mut Stats) {
        out.statically_imported(&self.announced);
        let together = if free { 1 } else { self.hosts.len().max(1) };
        for those in self.hosts.chunks(together) {
            out.included(&self.what, those, self.label.as_deref());
        }
        self.refused.iter().for_each(|error| out.error(error));
        for warning in &self.reserved {
            crate::render::warn_once(warning);
        }
        for host in &self.hosts {
            stats.record(host, Outcome::Ok, false);
        }
    }
}

/// What was asked for, the hosts that asked, and among them the ones the steps are spliced in
/// for, then the ones that run them in `recovery`. Last, how many items written the same the first
/// host asked for in front of it.
type Group = (IncludeGroup, Vec<String>, [Vec<String>; 2], usize);

pub(super) struct Arrivals {
    /// The hosts that asked, in the order the play lists them.
    pub asking: Vec<String>,
    pub lines: Vec<Line>,
    pub expansions: Vec<Grafted>,
}

/// The requests of every host, grouped so two hosts that asked for the same thing share one
/// `included:` line and one copy of the steps behind it. First appearance decides the order,
/// walked in the play's host order and then in each host's item order, which is the order the
/// reference prints them in.
///
/// A host whose role has already run still shows the `included:` line of an `include_role` that
/// says `allow_duplicates: false`, measured, and the steps behind it are spliced in for the other
/// hosts only. A role counts as run once the host has completed it, see `completion`: an
/// earlier `import_role` or `include_role` of it, not a role of `roles:`.
///
/// `recovery` is the section the steps run in for a host that failed at the include, see
/// [`crate::compile::recovery`].
pub(super) fn arrivals(
    mut arrived: Vec<(String, Vec<IncludeGroup>)>,
    play_hosts: &[String],
    completion: &Completion,
    recovery: Option<Section>,
) -> Arrivals {
    // `usize::MAX` rather than `None` for a host the batch does not hold, which would otherwise
    // sort in front of every rank and take the first line.
    arrived.sort_by_key(|(host, _)| {
        play_hosts
            .iter()
            .position(|h| h == host)
            .unwrap_or(usize::MAX)
    });
    let asking: Vec<String> = arrived.iter().map(|(host, _)| host.clone()).collect();
    let mut order: Vec<String> = Vec::new();
    let mut grouped: HashMap<String, Group> = HashMap::new();
    for (host, groups) in arrived {
        // A host that asks for the same include twice, a loop over `[foo, foo]` say, joins a
        // second group: measured on ansible-core 2.19.12, the file is included once per item.
        let mut seen: HashMap<String, usize> = HashMap::new();
        for mut group in groups {
            let refused = std::mem::take(&mut group.refused);
            let nth = seen.entry(group.key.clone()).or_default();
            let key = format!("{}\0{nth}", group.key);
            let before = std::mem::replace(nth, *nth + 1);
            let runs = match &group.role_id {
                Some(id) => {
                    let ran = completion.completed(&host, id);
                    !(ran && group.unique)
                }
                None => true,
            };
            let recovers = usize::from(group.failed && recovery.is_some());
            let slot = match grouped.entry(key.clone()) {
                Entry::Vacant(slot) => {
                    order.push(key);
                    slot.insert((group, Vec::new(), [Vec::new(), Vec::new()], before))
                }
                Entry::Occupied(slot) => slot.into_mut(),
            };
            slot.0.refused.extend(refused);
            slot.1.push(host.clone());
            if runs {
                slot.2[recovers].push(host.clone());
            }
        }
    }
    let mut lines = Vec::new();
    let mut expansions = Vec::new();
    for key in order {
        let (group, hosts, runners, before) = grouped.remove(&key).expect("a key just inserted");
        let announced = group.expanded.announced.clone();
        lines.push(Line {
            what: group.what,
            hosts,
            label: group.label,
            announced,
            refused: group.refused,
            reserved: group.reserved,
        });
        let mut expanded = group.expanded;
        // The included role completes under the statement's identity, which a later
        // `include_role` of it that says `allow_duplicates: false` is compared with. That one may
        // stand beside it, brought in by the same loop, so it compares again at each step.
        for role in &mut expanded.roles {
            if role.kind == RoleKind::Include {
                role.dedup.clone_from(&group.role_id);
                role.unique = group.unique;
            }
        }
        let mut graft = |expanded, hosts: Vec<String>, section| {
            expansions.push(Grafted {
                expanded,
                params: group.params.clone(),
                hosts: hosts.into(),
                section,
                item: (group.key.clone(), before),
            });
        };
        // One copy of the steps unless the hosts run them in two places.
        match runners {
            [stay, recover] if recover.is_empty() && !stay.is_empty() => {
                graft(expanded, stay, None);
            }
            [stay, recover] if !recover.is_empty() => {
                if !stay.is_empty() {
                    graft(expanded.clone(), stay, None);
                }
                graft(expanded, recover, recovery);
            }
            // Every host has the role behind it. The role is in the play all the same, and its
            // handlers are the last ones, measured on ansible-core 2.22.1.
            _ => {
                expanded.steps.clear();
                expanded.blocks.clear();
                graft(expanded, Vec::new(), None);
            }
        }
    }
    Arrivals {
        asking,
        lines,
        expansions,
    }
}

// Which role instances each host has completed, the way ansible-core 2.19.12 counts them.
//
// Measured with the `roles` integration target's `role_complete.yml`, and read off
// `StrategyBase._process_pending_results` and the implicit `meta: role_complete` a role ends
// with: a task of a role that came back ok or failed, and not skipped, marks the role as having
// had a task run for that host, and once the host passes the role's last task it has completed
// it. From then on every task of an instance with the same identity is left out for that host
// when that instance does not allow duplicates. A role whose tasks all skipped, or that the host
// could not be reached for, runs again at its next instance.

/// The role identities each host has completed, and the instance it completed each with.
pub(in crate::executor) type Completed = Arc<HashMap<String, HashMap<String, usize>>>;

#[derive(Default)]
pub(in crate::executor) struct Completion {
    /// The role identities a task ran for, per host.
    ran: HashMap<String, HashSet<String>>,
    done: Completed,
    /// The step that ends each role instance, by step index.
    ends: HashMap<usize, usize>,
    /// Each role instance's identity, and whether a host that completed it leaves it out.
    roles: Vec<(Option<String>, bool)>,
    /// The length of the step list `ends` and `roles` were read from.
    read_from: (usize, usize),
}

impl Completion {
    /// Notes a result: a task of a role that was not skipped. A `run_once` result counts for the
    /// host elected to run it alone. Unreachable hosts report no result.
    pub(super) fn result(
        &mut self,
        event: &Event,
        compiled: &Compiled,
        elected: &BTreeMap<usize, String>,
    ) {
        let Event::Result {
            host,
            index,
            outcome,
            counts: true,
            ..
        } = event
        else {
            return;
        };
        let Some(step) = compiled.steps.get(*index) else {
            return;
        };
        if *outcome == Outcome::Skipped
            || step.task.bypasses_host_loop() && elected.get(index) != Some(host)
        {
            return;
        }
        if let Some(id) = identity(compiled, step) {
            self.ran.entry(host.clone()).or_default().insert(id.clone());
        }
    }

    /// A host is done with the step at `index`: past the last step of a role it ran a task of, it
    /// has completed that role.
    pub(super) fn task_done(&mut self, host: &str, index: usize, compiled: &Compiled) {
        self.read(compiled);
        let Some((role, id)) = self
            .ends
            .get(&index)
            .and_then(|r| Some((*r, self.roles.get(*r)?.0.as_ref()?)))
        else {
            return;
        };
        if !self.ran.get(host).is_some_and(|ran| ran.contains(id)) || self.completed(host, id) {
            return;
        }
        let mut done = (*self.done).clone();
        done.entry(host.to_string())
            .or_default()
            .insert(id.clone(), role);
        self.done = Arc::new(done);
    }

    /// What the drivers read, see `already_ran`.
    pub(super) fn done(&self) -> Completed {
        Arc::clone(&self.done)
    }

    pub(super) fn completed(&self, host: &str, id: &str) -> bool {
        self.done
            .get(host)
            .is_some_and(|done| done.contains_key(id))
    }

    /// Whether `host` leaves `step` out, for the election of a `run_once` runner.
    pub(super) fn skips(&self, step: &Step, host: &str) -> bool {
        step.role.is_some_and(|role| {
            self.roles.get(role).is_some_and(|(id, unique)| {
                *unique
                    && !matches!(step.kind, StepKind::Handler(_))
                    && left_out(&self.done, host, id.as_ref(), role)
            })
        })
    }

    fn read(&mut self, compiled: &Compiled) {
        let size = (compiled.steps.len(), compiled.roles.len());
        if self.read_from == size {
            return;
        }
        self.read_from = size;
        let mut last: HashMap<usize, usize> = HashMap::new();
        for (index, step) in compiled.steps.iter().enumerate() {
            if let Some(role) = step.role {
                last.insert(role, index);
            }
        }
        self.ends = last
            .into_iter()
            .map(|(role, index)| (index, role))
            .collect();
        self.roles = compiled
            .roles
            .iter()
            .map(|role| (role.dedup.clone(), role.unique))
            .collect();
    }
}

/// Whether `host` completed the identity `id` with another instance than `role`. An instance never
/// leaves out its own steps: the host is past its last step before the tasks an `include_tasks`
/// standing there brings in are run.
pub(super) fn left_out(done: &Completed, host: &str, id: Option<&String>, role: usize) -> bool {
    id.and_then(|id| done.get(host)?.get(id))
        .is_some_and(|by| *by != role)
}

/// The identity a host completes by running `step`, if `step` belongs to a role.
fn identity<'a>(compiled: &'a Compiled, step: &Step) -> Option<&'a String> {
    compiled.roles.get(step.role?)?.dedup.as_ref()
}
