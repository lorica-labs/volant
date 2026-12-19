// SPDX-License-Identifier: GPL-3.0-or-later
//! The variables a render read that the reference deprecates where they are read: `play_hosts`,
//! the `vars` dictionary and, while `inject_facts_as_vars` keeps its default, a fact injected at the top level.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) const PLAY_HOSTS: u8 = 1;
pub(super) const INJECTED_FACT: u8 = 2;
pub(super) const VARS: u8 = 4;

static FACTS_DEPRECATED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static READ: Cell<u8> = const { Cell::new(0) };
}

/// Turns the deprecation of injected facts on: ansible-core 2.22 deprecates them while
/// `inject_facts_as_vars` is true by default rather than by a setting.
pub fn set_facts_deprecated(on: bool) {
    FACTS_DEPRECATED.store(on, Ordering::Relaxed);
}

pub(super) fn facts_deprecated() -> bool {
    FACTS_DEPRECATED.load(Ordering::Relaxed)
}

pub(super) fn note(read: u8) {
    READ.with(|r| r.set(r.get() | read));
}

/// What a watched render read.
#[derive(Clone, Copy, Default)]
pub struct Reads(u8);

impl Reads {
    pub fn play_hosts(self) -> bool {
        self.0 & PLAY_HOSTS != 0
    }

    pub fn injected_fact(self) -> bool {
        self.0 & INJECTED_FACT != 0
    }

    pub fn vars(self) -> bool {
        self.0 & VARS != 0
    }
}

/// Runs `render` and says what it read. A render runs on one thread from start to end, so what
/// it notes is its own; one watched inside another reports to both.
pub fn watch_reads<T>(render: impl FnOnce() -> T) -> (T, Reads) {
    let before = READ.with(|r| r.replace(0));
    let out = render();
    let read = READ.with(|r| {
        let read = r.get();
        r.set(before | read);
        read
    });
    (out, Reads(read))
}
