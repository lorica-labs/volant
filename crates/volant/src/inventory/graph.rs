// SPDX-License-Identifier: GPL-3.0-or-later
//! The group graph: adding members and children, walking a group's hosts and its parents, and the
//! order groups layer in.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};

use crate::value::Value;

use super::{Group, Host, Inventory, implicit_localhost};
use crate::tags::Tagged;

impl Inventory {
    /// Adds `host` to `group`, creating the group: what `add_host` and `group_by` do mid-run.
    pub fn add_member(&mut self, host: &str, group: &str) {
        let key = BuildHasherDefault::<DefaultHasher>::default().hash_one(host);
        let group = self.group_mut(group);
        if group.seen.insert(key) || !group.hosts.iter().any(|h| h == host) {
            group.hosts.push(host.to_string());
        }
    }

    /// Adds a host to the list and to the index of names.
    pub(super) fn push_host(&mut self, host: Host) {
        self.host_index.insert(host.name.clone(), self.hosts.len());
        self.hosts.push(host);
    }

    /// Builds the index of names again after hosts were taken out.
    pub(super) fn reindex_hosts(&mut self) {
        self.host_index = self
            .hosts
            .iter()
            .enumerate()
            .map(|(i, h)| (h.name.clone(), i))
            .collect();
    }

    /// `host` joined `group` while the play runs. Measured on ansible-core 2.19.12 with
    /// `group_by`: a host some group now holds leaves `ungrouped`, and the hosts that joined a
    /// group this way follow the ones it already had in the inventory's order, whichever host got
    /// there first.
    pub fn joined_at_run_time(&mut self, host: &str, group: &str, joined: &HashSet<String>) {
        if group != "ungrouped"
            && let Some(ungrouped) = self.groups.iter_mut().find(|g| g.name == "ungrouped")
        {
            ungrouped.hosts.retain(|h| h != host);
        }
        let rank: HashMap<String, usize> = self
            .hosts
            .iter()
            .enumerate()
            .map(|(i, h)| (h.name.clone(), i))
            .collect();
        let group = self.group_mut(group);
        let (mut late, early): (Vec<String>, Vec<String>) =
            group.hosts.drain(..).partition(|h| joined.contains(h));
        late.sort_by_key(|h| rank.get(h).copied().unwrap_or(usize::MAX));
        group.hosts = early;
        group.hosts.extend(late);
    }

    /// Makes `child` a child group of `parent`, creating both. A group is never its own child.
    pub fn add_child(&mut self, parent: &str, child: &str) {
        if parent == child {
            return;
        }
        self.group_mut(child);
        let parent = self.group_mut(parent);
        if !parent.children.iter().any(|c| c == child) {
            parent.children.push(child.to_string());
        }
    }

    /// Adds a host, or merges `vars` into the one of that name.
    pub fn add_host(&mut self, name: &str, vars: crate::value::Map<String, Value>) {
        match self.host_index.get(name) {
            Some(&i) => {
                self.unsafe_vars
                    .retain(|(h, v), _| h != name || !vars.contains_key(v));
                self.hosts[i].vars.extend_untagged(&vars);
            }
            None => self.push_host(Host {
                name: name.to_string(),
                vars: vars.into(),
            }),
        }
    }

    /// The groups, each with its own hosts and child groups, and the hosts: what the helper
    /// rebuilds the inventory from to run the vars plugins.
    pub fn plugin_view(&self) -> Value {
        let groups: Vec<Value> = self
            .groups
            .iter()
            .map(
                |g| crate::value::json!({"name": g.name, "hosts": g.hosts, "children": g.children}),
            )
            .collect();
        let hosts: Vec<&str> = self.hosts.iter().map(|h| h.name.as_str()).collect();
        crate::value::json!({"groups": groups, "hosts": hosts})
    }

    /// Lays `vars` over what the inventory gives a group, or a host, as the reference merges what
    /// a vars plugin answers at the inventory stage. `all` is there even when no source wrote it.
    pub fn merge_vars(&mut self, group: bool, name: &str, vars: &Tagged) {
        let target = if group && name == "all" {
            Some(&mut self.group_mut("all").vars)
        } else if group {
            self.groups
                .iter_mut()
                .find(|g| g.name == name)
                .map(|g| &mut g.vars)
        } else {
            self.hosts
                .iter_mut()
                .find(|h| h.name == name)
                .map(|h| &mut h.vars)
        };
        if let Some(target) = target {
            target.extend(vars);
        }
    }

    pub(super) fn group_mut(&mut self, name: &str) -> &mut Group {
        if let Some(pos) = self.groups.iter().position(|g| g.name == name) {
            return &mut self.groups[pos];
        }
        self.groups.push(Group {
            name: name.to_string(),
            ..Group::default()
        });
        self.groups.last_mut().expect("just pushed")
    }

    pub(super) fn group(&self, name: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.name == name)
    }

    /// Hosts of a group and of its descendants, in the order `ansible-inventory` produces: the
    /// group's own hosts first, then each descendant group's own hosts, breadth-first over
    /// `:children`, without duplicates. This is not the inventory's global host order — a group
    /// nested two levels down can list hosts declared earlier in the file than a shallower
    /// sibling, and Ansible's traversal order (not the file's) is what wins.
    pub(super) fn group_hosts(&self, group: &Group) -> Vec<String> {
        if group.name == "all" {
            return self.all_hosts();
        }
        let children: Vec<&Group> = group
            .children
            .iter()
            .filter_map(|c| self.group(c))
            .collect();
        self.hosts_breadth_first(&group.name, &group.hosts, children)
    }

    /// `all`'s children are implicit: `ungrouped` first, then every other group nobody's
    /// `:children` section lists, in the order those groups were first declared.
    fn all_children(&self) -> Vec<&Group> {
        let mut out = Vec::new();
        if let Some(ungrouped) = self.group("ungrouped") {
            out.push(ungrouped);
        }
        if self.detached {
            return out;
        }
        let has_parent: HashSet<&str> = self
            .groups
            .iter()
            .filter(|g| g.name != "all")
            .flat_map(|g| g.children.iter().map(String::as_str))
            .collect();
        // The groups a source put under `all` itself come first, then the ones nobody holds.
        let explicit = self
            .group("all")
            .map(|g| g.children.as_slice())
            .unwrap_or_default();
        out.extend(
            explicit
                .iter()
                .filter(|c| c.as_str() != "ungrouped")
                .filter_map(|c| self.group(c)),
        );
        for g in &self.groups {
            if g.name != "all"
                && g.name != "ungrouped"
                && !has_parent.contains(g.name.as_str())
                && !explicit.contains(&g.name)
            {
                out.push(g);
            }
        }
        out
    }

    /// Every host in the inventory, in `ansible-inventory`'s order for the pattern `all`: not the
    /// order hosts were declared, but a breadth-first walk of the implicit group tree rooted at
    /// `all` (see `all_children`). Measured against the reference: a plain, ungrouped inventory
    /// happens to produce file order, but one with nested `:children` groups does not.
    ///
    /// `all_children` only lists groups no other group's `:children` names, so a group cycle
    /// (every member has a parent, hence none is a root) is invisible to the walk above and its
    /// hosts would otherwise never enter `all` at all. Ansible's own `all` holds every host
    /// unconditionally, so anything the walk missed is appended here, in declaration order,
    /// rather than silently dropped.
    pub(super) fn all_hosts(&self) -> Vec<String> {
        let own_hosts = self
            .group("all")
            .map(|g| g.hosts.clone())
            .unwrap_or_default();
        let mut hosts = self.hosts_breadth_first("all", &own_hosts, self.all_children());
        if self.detached {
            return hosts;
        }
        let reached: HashSet<&str> = hosts.iter().map(String::as_str).collect();
        let missed: Vec<String> = self
            .hosts
            .iter()
            .map(|h| h.name.clone())
            .filter(|n| !reached.contains(n.as_str()))
            .collect();
        hosts.extend(missed);
        hosts
    }

    /// Ansible's `Group._get_hosts`: the root's own hosts, then a breadth-first walk of
    /// `:children`, each group contributing its own hosts (not its descendants') in turn, hosts
    /// deduplicated by first appearance.
    pub(super) fn hosts_breadth_first(
        &self,
        root_name: &str,
        root_hosts: &[String],
        initial_children: Vec<&Group>,
    ) -> Vec<String> {
        let mut ordered_groups: Vec<&Group> = Vec::new();
        let mut seen_groups: HashSet<&str> = HashSet::from([root_name]);
        for g in &initial_children {
            if seen_groups.insert(g.name.as_str()) {
                ordered_groups.push(g);
            }
        }
        let mut frontier = initial_children;
        while !frontier.is_empty() {
            let mut next = Vec::new();
            for g in &frontier {
                for c in g.children.iter().filter_map(|c| self.group(c)) {
                    if seen_groups.insert(c.name.as_str()) {
                        ordered_groups.push(c);
                        next.push(c);
                    }
                }
            }
            frontier = next;
        }
        let mut hosts = Vec::new();
        let mut seen_hosts: HashSet<&str> = HashSet::new();
        for h in root_hosts
            .iter()
            .chain(ordered_groups.iter().flat_map(|g| g.hosts.iter()))
        {
            if seen_hosts.insert(h.as_str()) {
                hosts.push(h.clone());
            }
        }
        hosts
    }

    /// `host_with_vars` for each of `names`, in the order given, and the implicit local host for a
    /// name the inventory does not hold. One walk over the groups serves every name, where asking
    /// for each name separately walks them all again for each: a pattern over a large inventory
    /// then costs the square of its size.
    pub(super) fn hosts_with_vars(&self, names: &[String], settings_only: bool) -> Vec<Host> {
        let layering = self.layering();
        names
            .iter()
            .map(|name| match layering.host(name) {
                Some(host) => Host {
                    name: host.name.clone(),
                    vars: if settings_only {
                        layering.settings_of(name)
                    } else {
                        layering.vars_of(name)
                    },
                },
                None => implicit_localhost(name),
            })
            .collect()
    }

    /// The groups holding `host`, `all` included, in the order the reference layers their
    /// variables (`sort_groups`): shallower first, then lower `ansible_group_priority`, then by
    /// name, so the last one wins.
    pub(super) fn sorted_groups_of(&self, host: &str) -> Vec<&Group> {
        let depth = self.group_depths();
        let mut groups: Vec<&Group> = self
            .groups
            .iter()
            .filter(|g| self.group_hosts(g).iter().any(|h| h == host))
            .collect();
        groups.sort_by_key(|g| {
            (
                depth.get(&g.name).copied().unwrap_or(1),
                g.priority.unwrap_or(1),
                g.name.clone(),
            )
        });
        groups
    }

    /// The groups holding `host` but `all`, in the order their `group_vars` files are layered.
    pub fn layered_groups_of(&self, host: &str) -> Vec<String> {
        self.sorted_groups_of(host)
            .into_iter()
            .filter(|g| g.name != "all")
            .map(|g| g.name.clone())
            .collect()
    }

    /// Whether a source put `host` under `all`: among its hosts, below one of the groups it holds,
    /// or in `ungrouped`, which the reference holds under `all` from the start. Measured on
    /// ansible-core 2.19.12: until every source is read, only such a host has `all` among its
    /// groups.
    pub fn placed_in_all(&self, host: &str) -> bool {
        let all = self.group("all");
        let holds = |g: &Group| self.group_hosts(g).iter().any(|h| h == host);
        all.is_some_and(|g| g.hosts.iter().any(|h| h == host))
            || std::iter::once("ungrouped")
                .chain(
                    all.iter()
                        .flat_map(|g| g.children.iter().map(String::as_str)),
                )
                .filter_map(|name| self.group(name))
                .any(holds)
    }

    /// Distance from the top: `all` sits at depth 0 and is not an implicit parent of anything,
    /// so every other group nobody lists as a child still sits at depth 1, their children at 2.
    pub(super) fn group_depths(&self) -> HashMap<String, usize> {
        let children: HashSet<&str> = self
            .groups
            .iter()
            .flat_map(|g| g.children.iter().map(String::as_str))
            .collect();
        let mut depth = HashMap::new();
        let mut visited = HashSet::new();
        let mut queue: VecDeque<(&Group, usize)> = self
            .groups
            .iter()
            .filter(|g| g.name != "all" && !children.contains(g.name.as_str()))
            .map(|g| (g, 1))
            .collect();
        if let Some(all) = self.group("all") {
            visited.insert(all.name.as_str());
            depth.insert(all.name.clone(), 0);
        }
        while let Some((g, d)) = queue.pop_front() {
            if !visited.insert(g.name.as_str()) {
                // Same guard as `group_hosts`: a cyclic `:children` chain must not requeue.
                continue;
            }
            depth.insert(g.name.clone(), d);
            queue.extend(
                g.children
                    .iter()
                    .filter_map(|c| self.group(c))
                    .map(|c| (c, d + 1)),
            );
        }
        depth
    }

    /// Groups the host belongs to, sorted, without `all`: Ansible's `group_names`.
    pub fn group_names_of(&self, host: &str) -> Vec<String> {
        let mut names: Vec<String> = self
            .groups
            .iter()
            .filter(|g| g.name != "all" && self.group_hosts(g).iter().any(|h| h == host))
            .map(|g| g.name.clone())
            .collect();
        names.sort();
        names
    }

    /// The group names in the reference's order: `all`, `ungrouped`, then each group as the
    /// inventory first named it.
    pub fn group_order(&self) -> Vec<String> {
        let mut names = vec!["all".to_string(), "ungrouped".to_string()];
        names.extend(
            self.groups
                .iter()
                .map(|g| g.name.clone())
                .filter(|name| name != "all" && name != "ungrouped"),
        );
        names
    }

    /// Every group with its member hosts, including `all` and `ungrouped`: Ansible's `groups`.
    pub fn groups(&self) -> BTreeMap<String, Vec<String>> {
        let mut out: BTreeMap<String, Vec<String>> = self
            .groups
            .iter()
            .map(|g| (g.name.clone(), self.group_hosts(g)))
            .collect();
        out.entry("all".to_string())
            .or_insert_with(|| self.all_hosts());
        out.entry("ungrouped".to_string()).or_default();
        out
    }
}
