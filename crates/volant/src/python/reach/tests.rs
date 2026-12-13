// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::Reach;

/// Looking for the run's own action plugins takes time in proportion to the plugin folders, one
/// per role, and the distinct module names, not to the tasks: eight times the roles, about eight
/// times as long, where a look per task takes sixty-four. Linux only, as the other growth
/// guards are, and measured up to three times on a busy runner.
#[test]
fn own_actions_are_looked_for_once_per_module_name() {
    let time = |roles: usize| {
        let reach = Reach {
            plugin_dirs: (0..roles)
                .map(|i| PathBuf::from(format!("/nonexistent/role{i}")))
                .collect(),
            modules: (0..roles)
                .flat_map(|_| [("debug".to_string(), 0), ("set_fact".to_string(), 0)])
                .collect(),
            ..Reach::default()
        };
        (0..5)
            .map(|_| {
                let start = Instant::now();
                reach.note_own_actions();
                start.elapsed()
            })
            .min()
            .unwrap()
    };
    let mut last = (Duration::ZERO, Duration::ZERO);
    let linear = (0..3).any(|_| {
        last = (time(200), time(1600));
        last.1 < last.0 * 24
    });
    let (small, large) = last;
    assert!(
        linear,
        "200 roles took {small:?} and 1,600 took {large:?}: more than linear"
    );
}
