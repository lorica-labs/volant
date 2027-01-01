// SPDX-License-Identifier: GPL-3.0-or-later
//! What one item of an include statement brought in for one host.

use crate::compile::{Compiled, IncludeParams};

/// One expansion a host asked for at an include step.
pub(in crate::executor) struct IncludeGroup {
    /// What two hosts have to agree on to share one `included:` line. See
    /// [`crate::compile::IncludeRequest::key`].
    pub(in crate::executor) key: String,
    /// What that line names: the file's absolute path, or the role's bare name.
    pub(in crate::executor) what: String,
    /// The loop item's label, for the `=> (item=...)` the line carries.
    pub(in crate::executor) label: Option<String>,
    /// What the statement hands down to everything it brought in.
    pub(in crate::executor) params: IncludeParams,
    /// The steps, blocks, roles and handlers the statement brought in, numbered from zero.
    /// Boxed: a `Compiled` is a few kilobytes, and a looped include holds one group per item in
    /// every list and map the coordinator sorts them through.
    pub(in crate::executor) expanded: Box<Compiled>,
    /// For a role, which instance it is, and whether the statement said `allow_duplicates:
    /// false`. The coordinator keeps what each host has run, so it decides which hosts the
    /// expansion is spliced in for.
    pub(in crate::executor) role_id: Option<String>,
    pub(in crate::executor) unique: bool,
    /// Whether the host failed at the statement, for another item of its loop.
    pub(in crate::executor) failed: bool,
    /// The `[ERROR]` of each file the items right behind this one could not load, which the
    /// reference prints after this one's `included:` line.
    pub(in crate::executor) refused: Vec<crate::render::ErrorBlock>,
    /// The warnings behind that line for the reserved names its loop variables take.
    pub(in crate::executor) reserved: Vec<String>,
}
