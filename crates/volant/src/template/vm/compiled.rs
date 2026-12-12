// SPDX-License-Identifier: GPL-3.0-or-later
//! Templates and expressions compiled once and kept by their text.
//!
//! A render rewrote its text four times, lexed it, parsed it and generated its code before
//! running it, and a play renders the same texts for every host and every task: on a thousand
//! hosts, compiling took more time than running. The code depends on the text alone, so it is
//! kept with the text it borrows from, and a render of a known text only runs it.

use std::collections::HashMap;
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

/// Entries kept before a table starts over. The texts are the playbook's own, so a run stays far
/// below it.
const MAX_KEPT: usize = 8192;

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
    table: Mutex<HashMap<String, Arc<T>>>,
}

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Self {
            table: Mutex::new(HashMap::new()),
        }
    }
}

impl<T> Kept<T> {
    /// The code kept for `text`, or what `compile` makes of it, kept from now on.
    pub(super) fn get_or_compile(
        &self,
        text: &str,
        compile: impl FnOnce() -> Result<T, minijinja::Error>,
    ) -> Result<Arc<T>, minijinja::Error> {
        // Compiled under the lock: hosts that start together all ask for the same texts, and each
        // text is then compiled once, not once per host that missed it.
        let mut table = self.table.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(code) = table.get(text) {
            return Ok(Arc::clone(code));
        }
        let code = Arc::new(compile()?);
        if table.len() >= MAX_KEPT {
            table.clear();
        }
        table.insert(text.to_string(), Arc::clone(&code));
        Ok(code)
    }
}
