// SPDX-License-Identifier: GPL-3.0-or-later
//! The sentences undefined values were handed out with.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

/// Every sentence an undefined value was handed out with, so the failure it causes still reads
/// as an undefined read: `debug: var=` prints it as `<< error 1 - why >>`.
static SAYINGS: LazyLock<Mutex<Sayings>> = LazyLock::new(Default::default);

/// Sentences in two generations of at most [`Sayings::MAX`] each: a sentence can name a value
/// from the data, so a set of all of them grows with the data. The failure follows its sentence
/// within the render, long before twice that many others are handed out.
#[derive(Default)]
pub(super) struct Sayings {
    current: HashSet<String>,
    previous: HashSet<String>,
}

impl Sayings {
    const MAX: usize = 4096;

    pub(super) fn insert(&mut self, why: String) {
        if self.current.len() >= Self::MAX && !self.current.contains(&why) {
            self.previous = std::mem::take(&mut self.current);
        }
        self.current.insert(why);
    }

    pub(super) fn contains(&self, text: &str) -> bool {
        self.current.contains(text) || self.previous.contains(text)
    }
}

fn sayings() -> MutexGuard<'static, Sayings> {
    SAYINGS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Notes that an undefined value was handed out saying `why`.
pub(super) fn remember(why: String) {
    sayings().insert(why);
}

/// Whether `text` is a sentence an undefined value was handed out with.
pub(super) fn was_said(text: &str) -> bool {
    sayings().contains(text)
}
