// SPDX-License-Identifier: GPL-3.0-or-later
//! What the callbacks that print every result a task hands over show of an include statement,
//! which the `default` one sums up in its `included:` line.
//!
//! Measured on ansible-core 2.22.1 with `minimal` and `oneline`: the statement's own result
//! comes first, for every host, then a `FAILED!` for each file or role that could not be loaded,
//! for the hosts that asked for it.

use std::sync::atomic::{AtomicBool, Ordering};

use super::error::{ErrorBlock, UNLOADED_KEY};
use super::{Dump, LOOP_RESULTS, Renderer};
use crate::playbook::Origin;
use crate::stats::Outcome;
use crate::value::TaskResult;

/// Marks the statement's own result.
pub(crate) const OWN_KEY: &str = "_volant_include_own";

/// Marks the result of a loop that failed by its files alone: each had its line.
pub(crate) const TOLD_KEY: &str = "_volant_include_told";

/// The items of the statement's loop, on the failure of one file.
pub(crate) const ITEMS_KEY: &str = "_volant_include_items";

/// Whether the stdout callback prints every result.
static EVERY: AtomicBool = AtomicBool::new(false);

/// Whether a driver sends the statement's own result.
pub(crate) fn every_result_shown() -> bool {
    EVERY.load(Ordering::Relaxed)
}

/// A file or a role that could not be loaded, until every host has shown its own result.
pub(super) struct Unloaded {
    host: String,
    outcome: Outcome,
    result: TaskResult,
    censored: bool,
    error: Option<ErrorBlock>,
    origin: Option<Origin>,
}

impl Renderer {
    /// Makes this renderer one that prints every result.
    pub(super) fn show_every_result(&mut self) {
        EVERY.store(true, Ordering::Relaxed);
        self.minimal.get_or_insert_with(String::new);
    }

    /// Prints or keeps the line of an include's `result`, when this callback prints every
    /// result. False for a result that prints as any other.
    pub fn include_line(
        &mut self,
        host: &str,
        outcome: Outcome,
        result: &TaskResult,
        censored: bool,
        error: Option<&ErrorBlock>,
        origin: Option<&Origin>,
    ) -> bool {
        if self.minimal.is_none() {
            return false;
        }
        if result.0.contains_key(OWN_KEY) {
            self.result(host, outcome, result, None, Dump::No, censored, None);
        } else if result.0.contains_key(UNLOADED_KEY) {
            let mut result = result.clone();
            if let Some(items) = result.0.swap_remove(ITEMS_KEY) {
                result.0.insert(LOOP_RESULTS.into(), items);
            }
            self.unloaded.push(Unloaded {
                host: host.to_string(),
                outcome,
                result,
                censored,
                error: error.cloned(),
                origin: origin.cloned(),
            });
        } else {
            return result.0.contains_key(TOLD_KEY);
        }
        true
    }

    /// Prints the files and roles kept by [`Renderer::include_line`], the hosts of each together.
    pub fn show_unloaded(&mut self) {
        let mut left = std::mem::take(&mut self.unloaded);
        while let Some(msg) = left.first().map(|first| first.result.0.get("msg").cloned()) {
            let (those, others): (Vec<_>, Vec<_>) = left
                .into_iter()
                .partition(|one| one.result.0.get("msg") == msg.as_ref());
            left = others;
            for one in those {
                if let Some(error) = &one.error {
                    self.error(error);
                }
                self.failure_path(one.origin.as_ref());
                let (result, censored) = (&one.result, one.censored);
                self.result(
                    &one.host,
                    one.outcome,
                    result,
                    None,
                    Dump::No,
                    censored,
                    None,
                );
            }
        }
    }
}
