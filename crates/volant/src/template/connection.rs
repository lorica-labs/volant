// SPDX-License-Identifier: GPL-3.0-or-later
//! Variables whose template reads a connection name the variables do not set, `ansible_user` of a
//! host connected to with `-u` for one.
//!
//! ansible-core adds these names to the task's variables before anything renders, and its action
//! reads a copy without most of them. So such a variable has one value in an argument and another
//! in a file `template` renders, and it can be neither rendered before the names are there nor
//! kept as it rendered with them: the connection password would reach the action through it. It
//! stays as written, and each template that reads it renders it over its own names.

use std::cell::Cell;

use super::TEMPLATES_ONLY;
use super::context::{Context, Vars};
use crate::value::Value;

/// How a render depends on the connection names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Reach {
    /// It reads none, or one the variables set.
    #[default]
    None,
    /// It reads one that nothing gave a value yet.
    Unset,
    /// It reads one the engine added for the task's templates.
    Added,
}

impl Reach {
    /// Whether the variable `name` that renders so is left as written. The engine reads its own
    /// variables as values, so those render with the names the variables set, as its connection
    /// does in ansible-core, but never with an added one.
    pub(super) fn leaves(self, name: &str) -> bool {
        self == Self::Added || (self == Self::Unset && !name.starts_with("ansible_"))
    }
}

thread_local! {
    /// What the render ahead under way reached, when there is one.
    static REACHED: Cell<Option<Reach>> = const { Cell::new(None) };
}

/// Runs `render`, a render ahead of the template that reads the variable, and says what it
/// reached.
pub(super) fn ahead<T>(render: impl FnOnce() -> T) -> (T, Reach) {
    let outer = REACHED.replace(Some(Reach::None));
    let out = render();
    (out, REACHED.replace(outer).unwrap_or_default())
}

/// Whether the render ahead under way reached a connection name. What it reads from then on is
/// not kept: the next variable that reads it has to reach the name as well.
pub(super) fn reached() -> bool {
    REACHED.get().is_some_and(|reach| reach != Reach::None)
}

/// Notes that the render over `ctx` reads `name`.
pub(super) fn note(ctx: &Context, name: &str) {
    if let Some(so_far) = REACHED.get() {
        let found = reach(name, |name| {
            let shared = || ctx.shared.as_ref()?.get(name);
            let fact = || ctx.facts.as_ref()?.get(name);
            let base = || ctx.base.as_ref()?.get(name);
            shared()
                .or_else(fact)
                .or_else(|| ctx.vars.get(name))
                .or_else(base)
        });
        REACHED.set(Some(so_far.max(found)));
    }
}

/// What a read of `name` over `vars` reaches.
pub(super) fn reach_in(vars: &Vars<'_>, name: &str) -> Reach {
    reach(name, |name| {
        let shared = || vars.shared?.get(name);
        let fact = || vars.facts?.get(name);
        let base = || vars.base?.get(name);
        shared()
            .or_else(fact)
            .or_else(|| vars.map.get(name))
            .or_else(base)
    })
}

fn reach<'a>(name: &str, held: impl Fn(&str) -> Option<&'a Value>) -> Reach {
    if !name.starts_with("ansible_") || !crate::executor::is_connection_name(name) {
        return Reach::None;
    }
    let added = match held(TEMPLATES_ONLY) {
        Some(Value::Array(names)) => names.iter().any(|n| n.as_str() == Some(name)),
        _ => false,
    };
    if added {
        Reach::Added
    } else if held(name).is_none() {
        Reach::Unset
    } else {
        Reach::None
    }
}
