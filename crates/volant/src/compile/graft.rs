// SPDX-License-Identifier: GPL-3.0-or-later
//! What an include brought in, put into the running play.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::roles::RoleVars;

use super::inherit::{extend, lay_under};
use super::model::{BlockSpan, Compiled, Handler, IncludeParams, Section, Step};

/// One expansion on its way into the running play.
pub(crate) struct Grafted {
    pub expanded: Box<Compiled>,
    /// What the statement handed down, for every step of this expansion.
    pub params: IncludeParams,
    /// The hosts whose own statement asked for it.
    pub hosts: Arc<[String]>,
    /// The section of the statement's block its steps run in, when that is not the statement's
    /// own. See [`super::recovery`].
    pub section: Option<Section>,
    /// Which item of the statement it is, see [`super::IncludeRequest::written_key`], and how
    /// many equal ones the host asked for in front of it.
    pub item: (String, usize),
}

/// The number of a statement or of one of its items, inside another. A hash and not a path: every
/// include step of a play carries one.
fn place_in(outer: u64, inner: impl Hash) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    (outer, inner).hash(&mut hasher);
    hasher.finish()
}

/// Puts the expansions of one include step into the running play, at `at`.
///
/// Each group brings its own numbering, so three things are rebased: a step's `block` and `role`,
/// and a span's `parent` and its three ranges. `None` means "whatever the statement itself sat
/// in", which is what puts an included task in the block and the section the include was written
/// in - measured, an `include_tasks` in a block's body whose included task fails is taken by that
/// block's `rescue`.
///
/// The spans are appended **after** [`Compiled::splice`] has run, with their indices already
/// absolute: `splice` grows the ranges that were there before it, and a range it has never seen
/// must not be grown twice.
pub(crate) fn graft(base: &mut Compiled, at: usize, parent: &Step, groups: Vec<Grafted>) {
    // Each step is changed where it sits, and only the pointer moves: a `Step` holds its whole
    // task, and a looped include over 20 000 items grafts 60 000 of them at once.
    let mut steps: Vec<Arc<Step>> = Vec::new();
    let mut spans: Vec<BlockSpan> = Vec::new();
    // The steps in front of the statement are done and never move, so its index names it.
    let statement = parent.include_params.as_ref().and_then(|p| p.place);
    let statement = statement.unwrap_or(at as u64);
    for Grafted {
        expanded: sub,
        mut params,
        hosts,
        section,
        item,
    } in groups
    {
        let mut sub = *sub;
        let block_offset = base.blocks.len() + spans.len();
        let role_offset = base.roles.len();
        let step_offset = at + steps.len();
        let place = place_in(statement, item);
        params.place = Some(place);
        let for_handlers = Arc::new(params.for_handlers());
        let params = Arc::new(params);
        for (nth, mut shared) in sub.steps.into_iter().enumerate() {
            let step = Arc::make_mut(&mut shared);
            if let (None, Some(section)) = (step.block, section) {
                step.section = section;
            }
            step.block = step.block.map(|b| b + block_offset).or(parent.block);
            step.role = step.role.map(|r| r + role_offset).or(parent.role);
            // An `import_role` of the expansion named its parent role already, nearer than any
            // the statement hands down.
            step.include_params = Some(match &step.include_params {
                Some(own) => Arc::new(own.under(&params)),
                None => Arc::clone(&params),
            });
            if let (Some(_), Some(own)) = (step.include_kind(), &mut step.include_params) {
                Arc::make_mut(own).place = Some(place_in(place, nth));
            }
            // A dependency the coordinator narrowed to the hosts that have not run it keeps that.
            step.hosts = Some(step.hosts.take().unwrap_or_else(|| Arc::clone(&hosts)));
            // The tasks a handler's include brought run as handlers of the same flush.
            if let (super::StepKind::Handler(i), super::StepKind::Task) = (parent.kind, step.kind) {
                step.kind = super::StepKind::Handler(i);
            }
            steps.push(shared);
        }
        for mut span in sub.blocks {
            for range in [&mut span.body, &mut span.rescue, &mut span.always] {
                range.start += step_offset;
                range.end += step_offset;
            }
            if let (None, Some(section)) = (span.parent, section) {
                span.section = section;
            }
            span.parent = span.parent.map(|p| p + block_offset).or(parent.block);
            spans.push(span);
        }
        publish_roles(base, &mut sub.roles);
        base.roles.extend(sub.roles);
        // The copy another host got of this statement brought the same handlers in already.
        let held = |h: &Handler| {
            h.include_params
                .as_ref()
                .is_some_and(|p| p.place == Some(place))
        };
        if sub.handlers.is_empty() || base.handlers.iter().any(held) {
            continue;
        }
        // Behind every other one, see [`Compiled::handlers`]. The role a handler belongs to was
        // numbered from zero with the rest of the expansion.
        base.handlers
            .extend(sub.handlers.into_iter().map(|mut handler| {
                handler.role = handler.role.map(|r| r + role_offset);
                handler.include_params = Some(match handler.include_params.take() {
                    own if handler.nested => Arc::new(IncludeParams {
                        place: Some(place),
                        ..own.as_deref().cloned().unwrap_or_default()
                    }),
                    Some(own) => Arc::new(own.under(&for_handlers)),
                    None => Arc::clone(&for_handlers),
                });
                handler
            }));
    }
    base.splice(at, steps);
    base.blocks.extend(spans);
}

/// Settles the variables of the roles one expansion brought in.
///
/// Measured on ansible-core 2.19.12: a role an `include_role` reads sees what the public roles of
/// the play lend, and a public one adds its own `defaults` and `vars` to that for everything
/// that runs after it, the roles the play has already compiled included. `public: true` does not
/// reach back: a task that ran before the statement read nothing of it. The play's own tasks and
/// the roles of other hosts see it as well, because the reference keeps the list in the play and
/// not in the host.
fn publish_roles(base: &mut Compiled, brought: &mut [RoleVars]) {
    let mut group = (
        crate::tags::Tagged::default(),
        crate::tags::Tagged::default(),
    );
    for role in brought.iter() {
        extend(&mut group.0, &role.defaults);
        extend(&mut group.1, &role.vars);
    }
    let mut published = false;
    for role in brought.iter().filter(|role| role.public) {
        extend(&mut base.exported.defaults, &role.defaults);
        published = true;
    }
    for role in brought.iter().filter(|role| role.public) {
        extend(&mut base.exported.vars, &role.vars);
    }
    if published {
        for role in &mut base.roles {
            lay_under(role, &base.exported, None);
        }
    }
    for role in brought {
        lay_under(role, &base.exported, Some(group.clone()));
    }
}
