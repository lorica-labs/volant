// SPDX-License-Identifier: GPL-3.0-or-later
//! What a host pattern selects.

use std::collections::HashSet;

use super::{Inventory, Resolution, split_terms};

impl Inventory {
    /// Ansible's host pattern grammar: terms separated by `,` or `:`; `all` and `*`; shell
    /// wildcards (`*`, `?`, `[abc]`) on host and group names; `!term` removes, `&term` keeps the
    /// intersection; `name[N]`/`name[N:M]` indexes or slices the terms it follows (`M` inclusive,
    /// as Ansible's `--limit` slicing is, unlike a Rust range). A name that is both a host and a
    /// group means the host, as Ansible's own pattern evaluator checks hosts before groups.
    /// Ansible warns about such a homonym once per run regardless of the pattern used, because the
    /// check runs at inventory load time, not at pattern-resolution time; `resolve` matches that.
    /// `localhost` is implicit with a local connection when the inventory does not define it.
    ///
    /// Terms are not applied in the order they appear: Ansible's own `order_patterns`
    /// (`inventory/manager.py`) sorts them into plain terms first, then `&` terms, then `!` terms,
    /// regardless of how they were interleaved in the pattern text, and — measured — when there is
    /// no plain term at all (`!web`, `&web` alone) it prepends an implicit `all` so the exclusion
    /// or intersection has something to start from, rather than starting from nothing.
    pub fn resolve(&self, pattern: &str) -> Resolution {
        let (mut res, selected) = self.select(pattern);
        res.hosts = self.hosts_with_vars(&selected, false);
        res
    }

    /// [`Inventory::resolve`] with each host's `ansible_*` variables alone, which is what a run
    /// reads of a resolved host. A host's other variables live in the store, once: a copy of
    /// them for every host of a play grows with the inventory times its group variables.
    pub fn resolve_settings(&self, pattern: &str) -> Resolution {
        let (mut res, selected) = self.select(pattern);
        res.hosts = self.hosts_with_vars(&selected, true);
        res
    }

    /// What `pattern` selects, by name, and what resolving it said.
    fn select(&self, pattern: &str) -> (Resolution, Vec<String>) {
        let mut res = Resolution::default();
        let group_names: HashSet<&str> = self.groups.iter().map(|g| g.name.as_str()).collect();
        for name in self
            .hosts
            .iter()
            .map(|h| h.name.as_str())
            .filter(|n| group_names.contains(n) || matches!(*n, "all" | "ungrouped"))
        {
            res.warnings
                .push(format!("Found both group and host with same name: {name}"));
        }
        let mut regular: Vec<&str> = Vec::new();
        let mut intersects: Vec<&str> = Vec::new();
        let mut excludes: Vec<&str> = Vec::new();
        for term in split_terms(pattern)
            .into_iter()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            match term.chars().next() {
                Some('!') => excludes.push(term[1..].trim()),
                Some('&') => intersects.push(term[1..].trim()),
                _ => regular.push(term),
            }
        }
        if regular.is_empty() && !pattern.trim().is_empty() {
            // A bare `!term`/`&term` pattern has nothing to start from but `all`, as Ansible's own
            // `order_patterns` inserts, and neither has one of separators alone: measured,
            // `ansible ,, --list-hosts` lists every host. An empty one is a play's `hosts` that
            // rendered to an empty list, which matches nothing.
            regular.push("all");
        }
        let mut selected: Vec<String> = Vec::new();
        let mut chosen: HashSet<String> = HashSet::new();
        for name in regular {
            for h in self.matching(name, &mut res) {
                if chosen.insert(h.clone()) {
                    selected.push(h);
                }
            }
        }
        for name in intersects {
            let keep: HashSet<String> = self.matching(name, &mut res).into_iter().collect();
            selected.retain(|h| keep.contains(h));
        }
        for name in excludes {
            let drop: HashSet<String> = self.matching(name, &mut res).into_iter().collect();
            selected.retain(|h| !drop.contains(h));
        }
        (res, selected)
    }
}
