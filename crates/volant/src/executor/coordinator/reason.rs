// SPDX-License-Identifier: GPL-3.0-or-later
//! The marks the reason of an unreachable host carries on its way to the coordinator.

/// Leads the reason of a host an action plugin returned unreachable rather than lost: measured on
/// ansible-core 2.19.12, it prints no error block and registers `"failed": false`.
pub(in crate::executor) const RETURNED: &str = "\u{0}returned:";

/// Ends the reason of a host the helper found unreachable through a chain of causes, which the
/// error block prints behind `<<< caused by >>>`: the causes follow it, split by NUL.
pub(in crate::executor) const CAUSED: &str = "\u{0}caused:";

/// The reason without [`RETURNED`] and [`CAUSED`], and whether [`RETURNED`] led.
pub(in crate::executor) fn returned(msg: &str) -> (bool, &str) {
    let msg = msg.split_once(CAUSED).map_or(msg, |(msg, _)| msg);
    msg.strip_prefix(RETURNED)
        .map_or((false, msg), |msg| (true, msg))
}

/// The causes [`CAUSED`] carries in a reason, if any.
pub(in crate::executor) fn caused(msg: &str) -> Vec<&str> {
    msg.split_once(CAUSED)
        .map(|(_, causes)| causes.split('\0').collect())
        .unwrap_or_default()
}
