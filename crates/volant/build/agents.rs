// SPDX-License-Identifier: GPL-3.0-or-later
//! The agents a release controller embeds, by the operating system it is built for. `build.rs`
//! includes this file, and so does the library's test build, which runs the test below.

/// The agents a release carries inside the controller built for `target_os`
/// (`CARGO_CFG_TARGET_OS`): the one it runs local tasks with, and the two it uploads to Linux
/// hosts. A Windows controller runs local tasks with the Linux agent in WSL, so it carries no
/// agent of its own.
pub(crate) fn embedded_agents(target_os: &str) -> Vec<&'static str> {
    (target_os != "windows")
        .then_some("volant-agent")
        .into_iter()
        .chain([
            "volant-agent-x86_64-unknown-linux-musl",
            "volant-agent-aarch64-unknown-linux-musl",
        ])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::embedded_agents;

    #[test]
    fn only_a_windows_controller_goes_without_an_agent_of_its_own() {
        let linux = [
            "volant-agent-x86_64-unknown-linux-musl",
            "volant-agent-aarch64-unknown-linux-musl",
        ];
        for os in ["linux", "macos"] {
            let mut expected = vec!["volant-agent"];
            expected.extend(linux);
            assert_eq!(embedded_agents(os), expected, "{os}");
        }
        assert_eq!(embedded_agents("windows"), linux);
    }
}
