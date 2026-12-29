// SPDX-License-Identifier: GPL-3.0-or-later
//! Volant controller: loads Ansible content and drives agents.

/// The controller allocates on every thread of its runtime for every task of every host. Measured
/// on a thousand local hosts and 20 tasks: the static musl build took 12.2 s with musl's own
/// `malloc` and 3.0 s with this one, and the glibc build 4.3 s with glibc's and 3.0 s with this one.
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// The runtime a run works on. Measured on 50 local hosts running four commands of 170 KB of
/// output each: the run held 26 MiB of live data and 230 MiB of memory, and 104 MiB with these
/// two settings, in the same time.
///
/// Freed pages go back to the system at once: a module's result is decoded on one thread and
/// dropped on another, and the allocator kept what it freed on each thread. And the workers are
/// eight at most: a run is bound by its hosts, not the cores, and each worker's allocator heap
/// holds memory of its own. On a thousand local hosts, eight ran in the time 24 did.
pub(crate) fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    // `mi_option_purge_delay` in the `mi_option_e` of the mimalloc 3 the bindings build; they
    // name no constant for it.
    const PURGE_DELAY: libmimalloc_sys::mi_option_t = 15;
    // SAFETY: sets an integer option, which mimalloc reads on each purge.
    unsafe { libmimalloc_sys::mi_option_set(PURGE_DELAY, 0) };
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .enable_all()
        .build()
}

pub mod action_plugins;
pub mod agent;
pub mod askpass;
pub mod bridge;
pub mod cli;
pub(crate) mod collection;
pub(crate) mod compile;
pub(crate) mod config;
pub(crate) mod dirs;
pub(crate) mod executor;
pub(crate) mod fact_cache;
pub(crate) mod facts_read;
pub(crate) mod galaxy;
pub mod inventory;
pub mod keywords;
pub(crate) mod listing;
pub(crate) mod lock;
#[cfg(windows)]
pub(crate) mod owner_only;
pub mod playbook;
pub mod preflight;
pub(crate) mod profile;
pub(crate) mod prompt;
pub(crate) mod pyjson;
pub(crate) mod python;
pub(crate) mod render;
pub(crate) mod roles;
pub(crate) mod runtime;
pub(crate) mod secrets;
pub mod shadow;
pub(crate) mod spawn;
pub(crate) mod splitter;
pub(crate) mod stats;
pub mod tags;
pub mod template;
#[cfg(test)]
pub(crate) mod testing;
pub mod transport;
pub(crate) mod union_cache;
pub mod value;
pub(crate) mod vars;
pub(crate) mod vault;
pub mod wsl;
pub mod yaml;

/// Version string shown by `--version`: semver, git sha and build date (`debug build` in place of
/// the last two when the build is not a release one).
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("VOLANT_BUILD"), ")");
