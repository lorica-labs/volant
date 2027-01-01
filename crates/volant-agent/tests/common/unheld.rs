// SPDX-License-Identifier: GPL-3.0-or-later
use serde_json::{Map, Value};
use volant_protocol::{PythonPayload, Task};

/// A task of the module `module_fqn` names, whose payload the agent does not hold: the Python path
/// would show as that path's own failure.
pub fn task(module_fqn: &str, args: Value) -> Task {
    Task {
        module: module_fqn.rsplit('.').next().unwrap().into(),
        args: args.as_object().unwrap().clone(),
        ignore_errors: true,
        payload: Some(PythonPayload {
            blob: "0".repeat(64),
            module_fqn: module_fqn.into(),
            profile: "legacy".into(),
            rlimit_nofile: 0,
            extensions: Map::new(),
            secrets: Vec::new(),
            interpreter: "/nonexistent/python3".into(),
        }),
        ..Task::default()
    }
}
