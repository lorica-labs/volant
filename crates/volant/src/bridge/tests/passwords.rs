// SPDX-License-Identifier: GPL-3.0-or-later
//! What an action plugin reads of the passwords of the link its task runs over, against the
//! controller's ansible-core: skipped without one, and never skipped under `VOLANT_PYTHON`.

use std::time::{Duration, Instant};

use crate::bridge::{ActionCall, Bridge, Reply};
use crate::value::{Value, json};

const LOGIN: &str = r#"
from ansible.plugins.action import ActionBase


class ActionModule(ActionBase):
    def run(self, tmp=None, task_vars=None):
        return {
            "connection": self.get_connection_option("password") == "conn",
            "become": self.get_become_option("become_pass") == "esc",
            "user": self.get_become_option("become_user", default="nobody"),
            "unknown": self.get_become_option("no_such_option", default="kept"),
        }
"#;

/// Measured on ansible-core 2.22.1: a plugin reads both passwords with `get_connection_option`
/// and `get_become_option`, the second only on a task that escalates.
#[rstest::rstest]
#[case::escalated(
    json!({"connection": "ssh", "password": "conn", "become": true, "become_method": "sudo",
           "become_user": "root", "become_pass": "esc"}),
    json!({"connection": true, "become": true, "user": "root", "unknown": "kept"}),
)]
#[case::not_escalated(
    json!({"connection": "ssh", "password": "conn"}),
    json!({"connection": true, "become": false, "user": "nobody", "unknown": "kept"}),
)]
fn a_plugin_reads_the_passwords_of_its_link(#[case] play_context: Value, #[case] want: Value) {
    let mut env = crate::testing::Env::hold();
    if let Err(why) = crate::python::PythonBuilder::start() {
        assert!(
            std::env::var_os("VOLANT_PYTHON").is_none(),
            "VOLANT_PYTHON cannot start the helper: {why:#}"
        );
        eprintln!("skipped: {why:#}");
        return;
    }
    let dir = crate::testing::scratch();
    crate::testing::write(dir.path(), "action_plugins/login.py", LOGIN);
    env.set("ANSIBLE_LOCAL_TEMP", dir.path().join("local"));
    let value = Bridge::new(vec![dir.path().to_path_buf()])
        .run_action(
            &ActionCall {
                name: "login",
                task: &json!({"_volant_action": "login", "args": {}}),
                task_vars: &json!({"inventory_hostname": "h1"}),
                play_context: &play_context,
                link: None,
            },
            Instant::now() + Duration::from_secs(120),
            &mut |ask| Reply::Error(format!("the plugin asked the controller: {ask:?}")),
        )
        .expect("the action ran");
    for (key, want) in want.as_object().unwrap() {
        assert_eq!(&value[key.as_str()], want, "{key}: {value:#}");
    }
}
