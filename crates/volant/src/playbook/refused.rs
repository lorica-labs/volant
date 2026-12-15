// SPDX-License-Identifier: GPL-3.0-or-later
//! The refusals of a task file, which an import and a dynamic include report apart.

/// A task file the reference refuses while it loads it: a YAML error, a task it cannot parse.
/// Raised from a dynamic include it ends the run at exit 4 with the statement's banner and no
/// recap; measured on ansible-core 2.19.12, unlike [`NotATaskList`], which fails the host. The
/// flag says the text is an `[ERROR]` block's, printed without `ERROR!`.
#[derive(Debug)]
pub(crate) struct TaskFileRefused(pub String, pub bool);

impl std::fmt::Display for TaskFileRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TaskFileRefused {}

/// A task file whose document is not a list.
#[derive(Debug)]
pub(crate) struct NotATaskList(pub String);

impl NotATaskList {
    /// The refusal at the start of the file, where ansible-core 2.22.1 places it.
    pub(crate) fn located(&self) -> super::Located {
        super::Located {
            help: None,
            message: "included task files must contain a list of tasks".into(),
            origin: super::Origin {
                path: self.0.clone().into(),
                line: 1,
                col: 1,
            },
        }
    }
}

impl std::fmt::Display for NotATaskList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: included task files must contain a list of tasks",
            self.0
        )
    }
}

impl std::error::Error for NotATaskList {}

/// `err` as an `import_tasks` refuses it while the play loads: a file whose document is not a
/// list is placed at its start, with the line it holds.
pub(crate) fn imported_refusal(err: anyhow::Error) -> anyhow::Error {
    match err.downcast::<NotATaskList>() {
        Ok(file) => anyhow::Error::new(file.located()),
        Err(err) => err,
    }
}
