// SPDX-License-Identifier: GPL-3.0-or-later
//! `Templar`: renders templates, expressions and conditionals against a set of variables.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError, RwLock};

use crate::value::Value;
use minijinja::machinery::{Instruction, Instructions};
use minijinja::{Environment, ErrorKind};

use crate::bridge::{Bridge, PluginKind};

use super::bridged;
use super::context::{Vars, begin, context_of, take_failure};
use super::env::{environment, holds_undefined, truthy, type_name};
use super::missing::{marked, marking, named, omitting, without_undefined};
use super::resolve::Memo;
use super::vm::compiled::{Expression, Kept, Template};
use super::vm::{TemplateReads, convert_error, eval_expr, single_expression, template_reads};
use super::{Tainted, TemplateError, as_expression, inline_conditional};

/// A handle on the environment and the bridge, cheap to clone: a render's context holds one so
/// that a variable whose value is a template can be rendered when a template reads it.
#[derive(Clone)]
pub struct Templar {
    inner: Arc<Shared>,
}

struct Shared {
    env: RwLock<Bridged>,
    bridge: Option<Arc<Bridge>>,
    /// What each template text read, found once: a variable's text is analyzed on every task.
    reads: Kept<Option<Arc<TemplateReads>>>,
    /// What the variables' templates rendered to: see [`Memo`].
    memo: Memo,
    /// The code of each string template and each expression rendered so far.
    templates: Kept<Template>,
    expressions: Kept<Expression>,
}

/// What an entry of `reads` costs besides its text: the names a template reads, a few short
/// strings.
const READS_ENTRY: usize = 256;

impl std::fmt::Debug for Templar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Templar")
    }
}

/// The environment a render runs in, and the filter and test names already looked at.
///
/// A name the engine has no native implementation of is registered here, as a call to the
/// Python helper, the first time a template uses it. The environment is replaced rather than
/// changed under a render that holds it: a render keeps its own `Arc` and takes no lock, so a
/// lookup rendering a template of its own never waits for itself.
struct Bridged {
    env: Arc<Environment<'static>>,
    seen: HashSet<(PluginKind, String)>,
}

impl Templar {
    /// `base_dir` anchors relative paths in lookups such as `lookup('file', ...)`. No Python
    /// helper: a filter, test or lookup the engine lacks is unknown.
    pub fn new(base_dir: PathBuf) -> Self {
        Self::with_bridge(base_dir, None)
    }

    /// The bridge to ansible-core this templar sends what it lacks to, when it has one.
    pub(crate) fn bridge(&self) -> Option<&Arc<Bridge>> {
        self.inner.bridge.as_ref()
    }

    /// [`Templar::new`], sending what the engine lacks to `bridge`: a filter or test the engine
    /// has no native implementation of, a lookup it does not run. A native name never reaches it.
    pub fn with_bridge(base_dir: PathBuf, bridge: Option<Arc<Bridge>>) -> Self {
        Self {
            inner: Arc::new(Shared {
                env: RwLock::new(Bridged {
                    env: Arc::new(environment(base_dir, bridge.as_ref())),
                    seen: HashSet::new(),
                }),
                bridge,
                reads: Kept::with_entry(READS_ENTRY),
                memo: Memo::default(),
                templates: Kept::default(),
                expressions: Kept::default(),
            }),
        }
    }

    /// The environment as it stands.
    pub(crate) fn env(&self) -> Arc<Environment<'static>> {
        Arc::clone(
            &self
                .inner
                .env
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .env,
        )
    }

    /// The environment to run `code` in: [`Templar::env`], plus a call to the bridge under each
    /// filter and test name `code` uses that the engine has no native implementation of.
    pub(super) fn env_for<'a, 's: 'a>(
        &self,
        code: impl IntoIterator<Item = &'a Instructions<'s>>,
    ) -> Arc<Environment<'static>> {
        let Some(bridge) = &self.inner.bridge else {
            return self.env();
        };
        let mut used = Vec::new();
        for instructions in code {
            // `map('f')`, `select('t')`, `selectattr('a', 't')`...: the filter or test they name
            // is a string constant, so each constant that reads as a name is a candidate.
            let mut by_name = (false, false);
            let mut constants = Vec::new();
            let mut idx = 0;
            while let Some(op) = instructions.get(idx) {
                match op {
                    Instruction::ApplyFilter(name, ..) => {
                        let name = bridged::normalized(name);
                        match bridged::short(&name) {
                            "map" => by_name.0 = true,
                            "select" | "reject" | "selectattr" | "rejectattr" => by_name.1 = true,
                            _ => {}
                        }
                        used.push((PluginKind::Filter, name));
                    }
                    Instruction::PerformTest(name, ..) => {
                        used.push((PluginKind::Test, bridged::normalized(name)));
                    }
                    Instruction::LoadConst(value) => {
                        if let Some(text) = value.as_str().filter(|t| bridged::is_name(t)) {
                            constants.push(text.to_string());
                        }
                    }
                    _ => {}
                }
                idx += 1;
            }
            for text in constants {
                if by_name.0 {
                    used.push((PluginKind::Filter, text.clone()));
                }
                if by_name.1 {
                    used.push((PluginKind::Test, text));
                }
            }
        }
        {
            let current = self
                .inner
                .env
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            if used.iter().all(|name| current.seen.contains(name)) {
                return Arc::clone(&current.env);
            }
        }
        let mut current = self
            .inner
            .env
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let Bridged { env, seen } = &mut *current;
        for (kind, name) in used {
            if seen.contains(&(kind, name.clone())) {
                continue;
            }
            if bridged::sendable_name(kind, &name) && !bridged::native(env, bridge, kind, &name) {
                bridged::register(Arc::make_mut(env), bridge, kind, &name);
            }
            seen.insert((kind, name));
        }
        Arc::clone(env)
    }

    /// Whether the template `text` may read one of `names`: `true` when that cannot be told.
    /// For the profile, so the cache's own counters leave it out.
    pub fn may_read(&self, text: &str, names: &[&str]) -> bool {
        self.may_read_via(text, names, |_| false)
    }

    /// [`Templar::may_read`], counting as well a read of any name `renders` says holds a template
    /// of its own: that one reads further names when it renders.
    pub fn may_read_via(&self, text: &str, names: &[&str], renders: impl Fn(&str) -> bool) -> bool {
        self.reads(text).is_none_or(|reads| {
            reads.dynamic
                || reads
                    .names
                    .iter()
                    .any(|name| names.contains(&name.as_str()) || renders(name))
        })
    }

    pub(super) fn memo(&self) -> &Memo {
        &self.inner.memo
    }

    /// Forgets what the variables' templates rendered to, at the start of a play.
    pub fn forget_renders(&self) {
        self.inner.memo.clear();
    }

    pub(super) fn kept_templates(&self) -> &Kept<Template> {
        &self.inner.templates
    }

    pub(super) fn kept_expressions(&self) -> &Kept<Expression> {
        &self.inner.expressions
    }

    pub(super) fn reads(&self, text: &str) -> Option<Arc<TemplateReads>> {
        let found = self
            .inner
            .reads
            .get_or_compile(text, || Ok(template_reads(text).map(Arc::new)));
        found.ok().and_then(|found| Option::clone(&found))
    }

    /// Renders a string. Exactly one `{{ expression }}` gives the expression's value with its
    /// type; text around or between expressions gives a string.
    pub fn render<'a>(
        &self,
        text: &str,
        vars: impl Into<Vars<'a>>,
    ) -> Result<Value, TemplateError> {
        let (ctx, tainted) = context_of(self, vars.into());
        super::audit::template(Some(text), || self.render_in(text, &ctx, &tainted))
    }

    pub(super) fn render_in(
        &self,
        text: &str,
        ctx: &minijinja::Value,
        tainted: &Tainted,
    ) -> Result<Value, TemplateError> {
        super::unknown::through(|| self.render_known(text, ctx, tainted))
    }

    /// A render happens once: a variable holding a trusted template is rendered when it is read,
    /// so what comes out is a result, and no marker in it is a template.
    fn render_known(
        &self,
        text: &str,
        ctx: &minijinja::Value,
        tainted: &Tainted,
    ) -> Result<Value, TemplateError> {
        // Per string, not per context: `render_value_in` walks a whole structure through one
        // context, and a tainted field must not make the next field data too.
        tainted.store(false, Ordering::Relaxed);
        begin(ctx);
        super::pymethods::bytes::apart(|| self.render_once(text, ctx))
    }

    /// Templates every string inside a value. Mapping keys are left alone.
    pub fn render_value<'a>(
        &self,
        value: &Value,
        vars: impl Into<Vars<'a>>,
    ) -> Result<Value, TemplateError> {
        Ok(self.render_value_tainted(value, vars)?.0)
    }

    /// `render_value`, saying as well whether a string of it read a name from a managed host or a
    /// file at run time.
    pub fn render_value_tainted<'a>(
        &self,
        value: &Value,
        vars: impl Into<Vars<'a>>,
    ) -> Result<(Value, bool), TemplateError> {
        let (ctx, tainted) = context_of(self, vars.into());
        let mut any = false;
        let (out, _) = super::audit::template(value.as_str(), || {
            self.render_value_in(value, &ctx, &tainted, &mut any, None)
        })?;
        Ok((out, any))
    }

    /// `render_value_tainted`, with the tags of the value in place of the answer.
    pub fn render_value_tagged<'a>(
        &self,
        value: &Value,
        vars: impl Into<Vars<'a>>,
    ) -> Result<(Value, bool, Option<crate::tags::TagTree>), TemplateError> {
        let (ctx, tainted) = context_of(self, vars.into());
        let mut any = false;
        let tagging = Some(super::render_map::Tagging { origin: None });
        let (out, tree) = super::audit::template(value.as_str(), || {
            self.render_value_in(value, &ctx, &tainted, &mut any, tagging)
        })?;
        Ok((out, any, tree))
    }

    /// Evaluates one expression and returns its value with its type.
    pub fn evaluate<'a>(
        &self,
        expr: &str,
        vars: impl Into<Vars<'a>>,
    ) -> Result<Value, TemplateError> {
        let (ctx, _) = context_of(self, vars.into());
        super::audit::template(Some(expr), || self.evaluate_in(expr, &ctx))
    }

    /// [`Templar::evaluate`] for an expression a keyword holds with no delimiters around it: its
    /// syntax errors are an expression's.
    pub fn expression<'a>(
        &self,
        expr: &str,
        vars: impl Into<Vars<'a>>,
    ) -> Result<Value, TemplateError> {
        self.evaluate(expr, vars).map_err(|err| {
            let err = as_expression(err);
            match err.0.strip_prefix("Syntax error in template: ") {
                Some(why) if Templar::is_template(expr) => TemplateError(format!(
                    "Syntax error in expression. Template delimiters are not supported in expressions: {why}"
                )),
                Some(why) => TemplateError(format!("Syntax error in expression: {why}")),
                None => err,
            }
        })
    }

    /// `evaluate`, and whether the value is data: a lookup read a file, a command or the
    /// environment, or the expression read a name that came from a managed host.
    pub fn evaluate_tainted<'a>(
        &self,
        expr: &str,
        vars: impl Into<Vars<'a>>,
    ) -> Result<(Value, bool), TemplateError> {
        let (ctx, tainted) = context_of(self, vars.into());
        let value = super::audit::template(Some(expr), || self.evaluate_in(expr, &ctx))?;
        Ok((value, tainted.load(Ordering::Relaxed)))
    }

    /// `evaluate`, with the tags of the value: a string they trust is one a read left as written.
    pub fn evaluate_tagged<'a>(
        &self,
        expr: &str,
        vars: impl Into<Vars<'a>>,
    ) -> Result<(Value, Option<crate::tags::TagTree>), TemplateError> {
        let (ctx, _) = context_of(self, vars.into());
        let value = super::audit::template(Some(expr), || self.evaluate_in(expr, &ctx))?;
        Ok((value, super::tagged::take_result(&ctx)))
    }

    pub(super) fn evaluate_in(
        &self,
        expr: &str,
        ctx: &minijinja::Value,
    ) -> Result<Value, TemplateError> {
        super::unknown::through(|| self.evaluate_known(expr, ctx))
    }

    fn evaluate_known(&self, expr: &str, ctx: &minijinja::Value) -> Result<Value, TemplateError> {
        let omit = omitting();
        let mark = marking();
        let _rendering = super::missing::rendering();
        let value = eval_expr(self, expr, ctx).map_err(|e| {
            super::jinja_syntax(&e, expr).map_or_else(|| convert_error(e), TemplateError)
        });
        // A variable the expression read failed to render: that is the error, whatever the
        // undefined value it was read as did to the expression.
        if let Some(error) = take_failure(ctx) {
            return Err(error);
        }
        let mut value = value.map_err(|e| super::order::tagged(named(e, expr, ctx), expr, ctx))?;
        // A lazy value handed back as it is: what stands in for it here is never read.
        if super::context::pass_lazy(ctx, &value) {
            return Ok(Value::Null);
        }
        // Leaving the template system: a lazy value becomes plain data here, its members read,
        // so that what follows finds and marks an undefined member as in any list or mapping.
        if let Some(plain) = super::context::materialized(&value) {
            value = plain;
        }
        if omit && !value.is_undefined() {
            value = without_undefined(&value);
        }
        // Strict mode only raises on operations that force an undefined value (printing,
        // comparing, ...); an attribute lookup that never gets used stays a lazy Undefined, alone
        // or inside a list or mapping, that serde_json would otherwise turn into `null`. Force
        // the same error here.
        let undefined = holds_undefined(&value);
        // Looking for one renders the members of a lazy value: a failure of one is the answer.
        if let Some(error) = take_failure(ctx) {
            return Err(error);
        }
        if undefined {
            let failed = named(
                convert_error(minijinja::Error::from(ErrorKind::UndefinedError)),
                expr,
                ctx,
            );
            let said = if !mark {
                Vec::new()
            } else if super::missing::undefined_count(&value) == 1 {
                vec![failed.0.clone()]
            } else {
                super::missing::all_reasons(expr, ctx)
            };
            let markers: Vec<String> = (1..)
                .zip(&said)
                .map(|(n, why)| format!("<< error {n} - {why} >>"))
                .collect();
            let kept = mark.then(|| marked(&value, &markers)).flatten();
            let Some(kept) = kept else {
                return Err(failed);
            };
            super::missing::MARKED.with(|m| *m.borrow_mut() = Some(said));
            value = kept;
        }
        super::tagged::set_result(ctx, Some(&value));
        super::audit::answered(ctx, &value);
        let out = super::pymethods::bytes::to_json(&value);
        // The members of a lazy value render as the value is written out: a failure of one is
        // the expression's.
        if let Some(error) = take_failure(ctx) {
            return Err(error);
        }
        out.map_err(|e| TemplateError(super::pymethods::bytes::result_error(&e)))
    }

    /// A `when` clause. Ansible accepts `{{ }}` around it with a warning; the result must be a
    /// boolean, anything else is an error in the reference release.
    ///
    /// A delimited condition that renders to a string is evaluated again as a condition when the
    /// string is trusted as a template, the way the reference treats a string an author wrote
    /// (`healthy: "true"`, `cond: "1 == 1"`). Any other string is data, refused here: compiling it
    /// is how a host would run code on the controller.
    pub fn condition<'a>(
        &self,
        expr: &str,
        vars: impl Into<Vars<'a>>,
    ) -> Result<bool, TemplateError> {
        let vars = vars.into();
        super::audit::template(Some(expr), || self.judge(expr, vars))
    }

    fn judge(&self, expr: &str, vars: Vars<'_>) -> Result<bool, TemplateError> {
        let (ctx, tainted) = context_of(self, vars);
        let delimited = single_expression(expr);
        // Measured on ansible-core 2.19.12: a condition that starts and ends with delimiters is
        // rendered as a template, `{{ 'a' }} == {{ 'b' }}` included, and what it renders to is
        // evaluated only when trusted.
        let whole = delimited.is_none() && crate::playbook::possibly_all_template(expr.trim());
        // A condition written in braces is a template: its syntax errors are a template's.
        let mut value = match delimited {
            Some(inner) => super::as_template(expr, inner, || self.evaluate_in(inner, &ctx))?,
            None if whole => self.render_in(expr.trim(), &ctx, &tainted)?,
            None => self
                .evaluate_in(&inline_conditional(expr), &ctx)
                .map_err(as_expression)?,
        };
        if (delimited.is_some() || whole)
            && let Value::String(text) = &value
        {
            let trusted = super::tagged::take_result(&ctx)
                .is_some_and(|tree| crate::tags::is_trusted(tree.own()));
            if !trusted {
                return Err(TemplateError(super::UNTRUSTED.into()));
            }
            value = self.evaluate_in(single_expression(text).unwrap_or(text.trim()), &ctx)?;
        }
        // Read by the replay, which takes the recorded branch: see `crate::shadow::replay`.
        if let Value::String(text) = &value
            && let Some(reason) = super::unknown::reason_in(text)
        {
            return Err(TemplateError(super::unknown::marker(reason)));
        }
        match value {
            Value::Bool(b) => Ok(b),
            other if super::allow_broken_conditionals() => {
                let held = truthy(&other);
                crate::playbook::print_deprecation(&format!(
                    "Conditional result ({}) was derived from value of type '{}'. Conditionals must have a boolean result. This feature will be removed from ansible-core version 2.23.\n\nBroken conditionals are currently allowed because the `ALLOW_BROKEN_CONDITIONALS` configuration option is enabled.",
                    if held { "True" } else { "False" },
                    type_name(&other),
                ));
                Ok(held)
            }
            other => Err(TemplateError(format!(
                "{}{}) was derived from value of type '{}'. Conditionals must have a boolean result.",
                super::NOT_BOOLEAN,
                if truthy(&other) { "True" } else { "False" },
                type_name(&other)
            ))),
        }
    }
}
