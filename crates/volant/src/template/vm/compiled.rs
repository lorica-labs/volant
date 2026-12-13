// SPDX-License-Identifier: GPL-3.0-or-later
//! Templates and expressions compiled once and kept by their text.
//!
//! A render rewrote its text four times, lexed it, parsed it and generated its code before
//! running it, and a play renders the same texts for every host and every task: on a thousand
//! hosts, compiling took more time than running. The code depends on the text alone, so it is
//! kept with the text it borrows from, and a render of a known text only runs it.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

use minijinja::AutoEscape;
use minijinja::machinery::{
    CodeGenerator, CompiledTemplate, Instructions, TemplateConfig, parse_expr,
};
use minijinja::syntax::SyntaxConfig;

use super::{
    closure, embedded, internal_filter, literals, mutates, no_panic, raw, route_calls, statements,
    unary,
};

/// What a table may hold, counted with [`ENTRY`] per entry. The oldest entries go first: a play
/// renders a text for its hosts close together in time, so what is still in use is recent.
const BUDGET: usize = 16 << 20;

/// What a kept entry of compiled code costs besides its text: minijinja starts each code buffer
/// at 256 instructions, with room for 128 lines and 128 spans, about 12 KB however short the
/// text.
const ENTRY: usize = 12 << 10;

/// The text a template was compiled from, and its name, which the code borrows.
pub(in crate::template) struct Source {
    name: String,
    text: String,
}

/// A template's code, and whether it captures what its calls print.
pub(in crate::template) struct Code<'s> {
    pub(super) template: CompiledTemplate<'s>,
    pub(super) captures: bool,
}

self_cell::self_cell!(
    /// A compiled template, with the text it was compiled from.
    pub(in crate::template) struct Template {
        owner: Source,
        #[covariant]
        dependent: Code,
    }
);

self_cell::self_cell!(
    /// A compiled expression, with the text it was compiled from.
    pub(in crate::template) struct Expression {
        owner: String,
        #[covariant]
        dependent: Instructions,
    }
);

/// Compiles `source` under `syntax_config`: the text's rewrites, then minijinja's compiler, then
/// the checks and the routing of calls a render needs.
pub(super) fn template(
    name: &str,
    source: &str,
    syntax_config: SyntaxConfig,
) -> Result<Template, minijinja::Error> {
    let inlined = embedded::inline_lookup_terms(source, false, syntax_config.clone());
    let signed = unary::without_unary_plus(&inlined, false, syntax_config.clone());
    let enclosed = closure::with_includes_enclosed(&signed, syntax_config.clone());
    let unfolded = literals::unfold_comparisons(&enclosed, false, syntax_config.clone());
    let unfolded = raw::raw_newline_kept(&unfolded, syntax_config.clone());
    let unfolded = statements::rewritten(&unfolded, syntax_config.clone());
    literals::no_infinite_literal(&unfolded, false, syntax_config.clone())?;
    literals::no_repeated_keyword(&unfolded, false, syntax_config.clone())?;
    let config = TemplateConfig {
        syntax_config,
        // Never by file name: measured on ansible-core 2.19.12, `index.html.j2` holding
        // `{{ "<b>" }}` writes `<b>`.
        default_auto_escape: Arc::new(|_| AutoEscape::None),
    };
    let owner = Source {
        name: name.to_string(),
        text: unfolded.into_owned(),
    };
    Template::try_new(owner, |owner| {
        let mut compiled = no_panic(|| CompiledTemplate::new(&owner.name, &owner.text, &config))?;
        internal_filter(
            std::iter::once(&compiled.instructions).chain(compiled.blocks.values()),
            Some(source),
        )?;
        let mutating = mutates(&compiled.instructions) || compiled.blocks.values().any(mutates);
        let mut captures = route_calls(&mut compiled.instructions, mutating);
        for block in compiled.blocks.values_mut() {
            captures |= route_calls(block, mutating);
        }
        Ok(Code {
            template: compiled,
            captures,
        })
    })
}

/// Compiles the expression `expr`, written without its braces.
pub(super) fn expression(expr: &str) -> Result<Expression, minijinja::Error> {
    crate::profile::count(crate::profile::Counter::Compile, 1);
    let inlined = embedded::inline_lookup_terms(expr, true, SyntaxConfig::default());
    let signed = unary::without_unary_plus(&inlined, true, SyntaxConfig::default());
    let unfolded = literals::unfold_comparisons(&signed, true, SyntaxConfig::default());
    literals::no_infinite_literal(&unfolded, true, SyntaxConfig::default())?;
    literals::no_repeated_keyword(&unfolded, true, SyntaxConfig::default())?;
    Expression::try_new(unfolded.into_owned(), |unfolded| {
        let ast = no_panic(|| parse_expr(unfolded))?;
        let mut codegen = CodeGenerator::new("<expression>", unfolded);
        codegen.compile_expr(&ast);
        let (mut instructions, _) = codegen.finish();
        // A one-expression template reaches here without its braces.
        internal_filter([&instructions], Some(&format!("{{{{ {} }}}}", expr.trim())))?;
        let mutating = mutates(&instructions);
        let _ = route_calls(&mut instructions, mutating);
        Ok(instructions)
    })
}

/// Compiled code by the text it was compiled from. A text that does not compile is compiled
/// again each time, so its error is raised each time.
pub(in crate::template) struct Kept<T> {
    table: Mutex<Table<T>>,
    /// What an entry costs besides its text.
    entry: usize,
}

/// The code of one text, compiled by the first render that asks for it while the others that
/// ask for the same text wait.
type Slot<T> = Arc<Mutex<Option<Arc<T>>>>;

struct Table<T> {
    code: HashMap<Arc<str>, Slot<T>>,
    /// The texts in the order they were kept.
    order: VecDeque<Arc<str>>,
    /// What the kept entries cost, as [`Kept::cost`] counts it.
    bytes: usize,
}

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Self::with_entry(ENTRY)
    }
}

impl<T> Kept<T> {
    /// A table whose entries cost `entry` bytes each besides their text.
    pub(in crate::template) fn with_entry(entry: usize) -> Self {
        Self {
            table: Mutex::new(Table {
                code: HashMap::new(),
                order: VecDeque::new(),
                bytes: 0,
            }),
            entry,
        }
    }

    fn cost(&self, text: &str) -> usize {
        self.entry + 2 * text.len()
    }

    /// The code kept for `text`, or what `compile` makes of it, kept from now on.
    pub(in crate::template) fn get_or_compile(
        &self,
        text: &str,
        compile: impl FnOnce() -> Result<T, minijinja::Error>,
    ) -> Result<Arc<T>, minijinja::Error> {
        let slot = self.slot(text);
        // Compiled under the text's own lock: hosts that start together all ask for the same
        // texts, and each text is then compiled once, while renders of other texts go on.
        let mut code = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(code) = &*code {
            return Ok(Arc::clone(code));
        }
        let compiled = Arc::new(compile()?);
        *code = Some(Arc::clone(&compiled));
        Ok(compiled)
    }

    /// The slot of `text`, a new one if the table has none.
    fn slot(&self, text: &str) -> Slot<T> {
        let mut table = self.table.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(slot) = table.code.get(text) {
            return Arc::clone(slot);
        }
        while table.bytes + self.cost(text) > BUDGET
            && let Some(oldest) = table.order.pop_front()
        {
            table.code.remove(&oldest);
            table.bytes -= self.cost(&oldest);
        }
        let text: Arc<str> = Arc::from(text);
        let slot = Slot::default();
        table.bytes += self.cost(&text);
        table.order.push_back(Arc::clone(&text));
        table.code.insert(text, Arc::clone(&slot));
        slot
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run with more distinct texts than the budget holds keeps the latest ones within it.
    #[test]
    fn a_table_stays_within_its_budget() {
        let kept = Kept::<usize>::default();
        let texts: Vec<String> = (0..2 * BUDGET / ENTRY).map(|i| format!("t{i}")).collect();
        for (i, text) in texts.iter().enumerate() {
            kept.get_or_compile(text, || Ok(i)).unwrap();
        }
        let table = kept.table.lock().unwrap();
        assert!(table.bytes <= BUDGET);
        assert_eq!(table.code.len(), table.order.len());
        assert!(table.code.contains_key(texts.last().unwrap().as_str()));
        assert!(!table.code.contains_key(texts[0].as_str()));
    }

    /// A text being compiled holds only its own slot: another text compiles meanwhile.
    #[test]
    fn a_slow_compile_stalls_no_other_text() {
        let kept = Arc::new(Kept::<usize>::default());
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let slow = {
            let kept = Arc::clone(&kept);
            std::thread::spawn(move || {
                kept.get_or_compile("slow", || {
                    let freed = wait.recv_timeout(std::time::Duration::from_secs(10));
                    Ok(usize::from(freed.is_ok()))
                })
            })
        };
        while kept.table.lock().unwrap().code.is_empty() {
            std::thread::yield_now();
        }
        assert_eq!(*kept.get_or_compile("fast", || Ok(2)).unwrap(), 2);
        go.send(()).unwrap();
        assert_eq!(*slow.join().unwrap().unwrap(), 1);
    }
}
