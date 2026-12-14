// SPDX-License-Identifier: GPL-3.0-or-later
//! The undefined items a `debug: var` list or mapping keeps, each written as ansible-core 2.19.12
//! writes it: `<< error N - why >>`.

use std::cell::RefCell;

use minijinja::value::ValueKind;

thread_local! {
    /// Set for the next expression this thread evaluates: see
    /// [`super::super::Templar::evaluate_marked`].
    static MARK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the expression that starts now marks the one undefined value inside its result.
pub(in crate::template) fn marking() -> bool {
    MARK.replace(false)
}

/// How many undefined items `value` holds, at any depth.
pub(in crate::template) fn undefined_count(value: &minijinja::Value) -> usize {
    fn count(value: &minijinja::Value) -> usize {
        if value.is_undefined() {
            return 1;
        }
        match value.kind() {
            ValueKind::Seq | ValueKind::Map => value.try_iter().map_or(0, |items| {
                items
                    .map(|key| match value.kind() {
                        ValueKind::Map => value.get_item(&key).map_or(0, |v| count(&v)),
                        _ => count(&key),
                    })
                    .sum()
            }),
            _ => 0,
        }
    }
    count(value)
}

/// `value` with each undefined item, at any depth and in order, replaced by the next of
/// `markers`; `None` when the counts differ, as the engine then cannot tell which is which.
pub(in crate::template) fn marked(
    value: &minijinja::Value,
    markers: &[String],
) -> Option<minijinja::Value> {
    fn replace<'a>(
        value: &minijinja::Value,
        next: &mut impl Iterator<Item = &'a String>,
    ) -> minijinja::Value {
        if value.is_undefined() {
            return next
                .next()
                .map_or_else(minijinja::Value::default, |m| m.as_str().into());
        }
        let Ok(items) = value.try_iter() else {
            return value.clone();
        };
        match value.kind() {
            ValueKind::Seq => {
                minijinja::Value::from(items.map(|i| replace(&i, next)).collect::<Vec<_>>())
            }
            ValueKind::Map => minijinja::Value::from_object(
                items
                    .map(|key| {
                        let item = value.get_item(&key).unwrap_or_default();
                        let kept = replace(&item, next);
                        (key, kept)
                    })
                    .collect::<indexmap::IndexMap<_, _>>(),
            ),
            _ => value.clone(),
        }
    }
    (undefined_count(value) == markers.len()).then(|| replace(value, &mut markers.iter()))
}

impl super::super::Templar {
    /// `evaluate_tagged` of a `debug: var` expression whose value holds undefined items: each
    /// written as `<< error N - why >>`, as ansible-core 2.19.12 keeps it, and what each says, in
    /// order. `None` when the value is undefined itself, or the engine cannot tell its items'
    /// sentences apart.
    pub fn evaluate_marked<'a>(
        &self,
        expr: &str,
        vars: impl Into<super::super::Vars<'a>>,
    ) -> Option<(crate::value::Value, Vec<String>)> {
        MARK.set(true);
        let out = self.evaluate_tagged(expr, vars);
        MARK.set(false);
        let value = out.ok()?.0;
        MARKED
            .with(|m| m.borrow_mut().take())
            .map(|said| (value, said))
    }
}

thread_local! {
    /// What the items [`marked`] replaced said, for [`super::super::Templar::evaluate_marked`].
    pub(in crate::template) static MARKED: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}
