// SPDX-License-Identifier: GPL-3.0-or-later
//! A task's result as the controller holds it: the protocol's [`volant_protocol::TaskResult`],
//! its values shared.

use serde::{Deserialize, Serialize};

use super::{Map, Value};

/// A module result, in the free-form shape Ansible modules return.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TaskResult(pub Map);

volant_protocol::task_result!(TaskResult);

/// A result the protocol made: the agent's own, or one of its constructors.
impl From<volant_protocol::TaskResult> for TaskResult {
    fn from(result: volant_protocol::TaskResult) -> Self {
        Self(result.0.into_iter().map(|(k, v)| (k, v.into())).collect())
    }
}
