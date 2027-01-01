// SPDX-License-Identifier: GPL-3.0-or-later
//! `lookup('template')`: a template file rendered against the caller's variables.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use minijinja::value::Kwargs;
use minijinja::{Error, ErrorKind, State, Value};

use super::{invalid, search_path};
use crate::bridge::Bridge;
use crate::template::{Context, FileRender, Templar, TemplateError, Vars};

/// `<entry>/templates/<name>`, then `<entry>/<name>`, for each entry of the search path.
pub(super) fn find_template(state: &State, name: &str, base_dir: &Path) -> Result<PathBuf, Error> {
    search_path(state, base_dir)
        .into_iter()
        .flat_map(|dir| [dir.join("templates").join(name), dir.join(name)])
        .find(|p| p.exists())
        .ok_or_else(|| {
            invalid(format!(
                "the template file {name} could not be found for the lookup"
            ))
        })
}

thread_local! {
    /// How many `lookup('template')` renders are open on this thread, one inside the other.
    static TEMPLATE_DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// Deeper than this, a template that looks itself up would overflow the stack rather than fail.
pub(super) const MAX_TEMPLATE_DEPTH: usize = 32;

/// The options `lookup('template')` takes: the four delimiters and `trim_blocks`, read the way
/// the reference reads them, and nothing else.
pub(super) fn options(kwargs: &Kwargs) -> Result<FileRender, Error> {
    let mut options = FileRender::default();
    let syntax = &mut options.syntax;
    for (name, field) in [
        ("variable_start_string", &mut syntax.variable_start),
        ("variable_end_string", &mut syntax.variable_end),
        ("comment_start_string", &mut syntax.comment_start),
        ("comment_end_string", &mut syntax.comment_end),
    ] {
        if let Some(value) = kwargs.get::<Option<String>>(name)? {
            *field = value;
        }
    }
    syntax.check_starts().map_err(invalid)?;
    if let Some(trim) = kwargs.get::<Option<bool>>("trim_blocks")? {
        options.trim_blocks = trim;
    }
    Ok(options)
}

/// The file rendered once, with the options of the call (the `template` module's defaults when
/// it gave none), against the variables
/// and the trust of the render that called the lookup. A lookup reaches only the borrowed
/// `Environment` behind its `State`, not a `Templar`, so it builds one: a render per lookup call
/// does not make keeping one worth it.
///
/// Two things the reference's variables have that the calling context's map may not:
///
/// 1. A name the template reads is resolved first when it still holds a template of its own.
///    The reference templates a variable lazily, when it is read; here the lookup can run inside
///    `resolve_vars_tainted`'s pass, whose map still holds `a: "{{ b }}"`, and a single-pass
///    render would write `{{ b }}` into the result, which is then data and never rendered again.
///    A name from a managed host is left as it is: it is data, and rendering it is the hole.
/// 2. `plugins/lookup/template.py` adds `generate_ansible_template_vars(path=term,
///    fullpath=lookupfile, include_ansible_managed='ansible_managed' not in vars)`:
///    `template_path`, `template_fullpath`, and `ansible_managed` only when it is absent, as the
///    `template` action does. They are the controller's own words, so they are trusted.
pub(super) fn render_template(
    state: &State,
    name: &str,
    path: &Path,
    text: &str,
    base_dir: &Path,
    bridge: Option<&Arc<Bridge>>,
    options: &FileRender,
) -> Result<Value, Error> {
    let depth = TEMPLATE_DEPTH.get();
    if depth >= MAX_TEMPLATE_DEPTH {
        return Err(invalid(format!(
            "template lookup: maximum recursion depth exceeded rendering {name}"
        )));
    }
    TEMPLATE_DEPTH.set(depth + 1);
    // The lookup's own search path for includes: the file's directory, then `<p>/templates` and
    // `<p>` for each entry of `ansible_search_path`.
    let mut options = options.clone();
    options.path = Some(path.to_path_buf());
    options.include_path = path.parent().map(Path::to_path_buf).into_iter().collect();
    options
        .include_path
        .extend(crate::template::widened(search_path(state, base_dir)));
    let out = render_template_at(state, name, path, text, base_dir, bridge, &options);
    if let Err(e) = &out
        && crate::template::is_not_found(&e.0)
    {
        super::super::include::note_asked_in(&e.0, path);
    }
    // A read in the file that found nothing is a link of its own, at the file, and so is a
    // failure of the render itself, at its line. A syntax error with no line is a variable's,
    // which has its own place.
    let line = crate::template::failed_line();
    if let Err(e) = &out
        && (names_missing(e)
            || line > 0
            || (e.0.starts_with("Error rendering template: ")
                && !crate::template::is_not_found(&e.0)
                && crate::template::written::inner_origin(&e.0).is_none()))
    {
        super::super::written::set_inner(Some((
            e.0.clone(),
            Some(crate::playbook::Origin {
                path: path.display().to_string().into(),
                line,
                col: 0,
            }),
        )));
    }
    TEMPLATE_DEPTH.set(depth);
    // A template that writes nothing at all, a comment alone say, is `None` there: the engine
    // joins no piece of output into no value, and has no output to give the file's last newline
    // back to. One that prints an empty string is `''`, and plain text is itself.
    out.map(|(s, node)| {
        // Text gets the file's last newline back, and a value of any other type stays that value.
        if let Some(value) = node.filter(|value| value.as_str().is_none()) {
            return value;
        }
        let written = if text.ends_with('\n') {
            s.strip_suffix('\n').unwrap_or(&s)
        } else {
            &s
        };
        let tags = text.contains("{%") || text.contains("{#");
        if written.is_empty() && tags && !text.contains("{{") {
            Value::from(())
        } else {
            Value::from(s)
        }
    })
    .map_err(|e| lookup_error(name, &e))
}

pub(super) fn render_template_at(
    state: &State,
    name: &str,
    path: &Path,
    text: &str,
    base_dir: &Path,
    bridge: Option<&Arc<Bridge>>,
    options: &FileRender,
) -> Result<(String, Option<Value>), TemplateError> {
    let templar = Templar::with_bridge(base_dir.to_path_buf(), bridge.cloned());
    let root = state.lookup(crate::template::CONTEXT_KEY);
    let ctx = root
        .as_ref()
        .and_then(|r| r.downcast_object_ref::<Context>());
    let mut map = ctx.map(Context::flat_vars).unwrap_or_default();
    let hostvars = ctx.and_then(|c| c.hostvars.as_ref());
    let shared = ctx.and_then(|c| c.shared.as_ref());
    let data_lists = ctx.and_then(|c| c.data_lists.as_ref());
    let facts = ctx.and_then(|c| c.facts.as_ref());

    if !map.contains_key("ansible_managed") {
        map.insert("ansible_managed".into(), "Ansible managed".into(), None);
    }
    map.insert("template_path".into(), name.into(), None);
    map.insert(
        "template_fullpath".into(),
        path.display().to_string().into(),
        None,
    );
    // The lookup renders no destination, which the reference leaves `None`.
    map.insert("template_destpath".into(), crate::value::Value::Null, None);
    for (name, value) in crate::template::file_vars(path) {
        map.insert(name.into(), value, None);
    }
    let named = [
        "template_path",
        "template_fullpath",
        "template_destpath",
        "template_host",
        "template_uid",
        "template_mtime",
        "template_run_date",
    ];
    // The names just written beat a gathered fact of the same name, which would otherwise
    // answer first from its own layer.
    let facts = facts.map(|f| {
        if named.iter().any(|k| f.contains_key(*k)) {
            let mut f = crate::value::Map::clone(f);
            named.iter().for_each(|k| {
                f.shift_remove(*k);
            });
            Arc::new(f.into())
        } else {
            Arc::clone(f)
        }
    });
    let vars = Vars {
        map: &map,
        arc: None,
        tags: Some(map.tags()),
        hostvars,
        shared,
        data_lists,
        facts: facts.as_ref(),
        base: None,
        converted: None,
    };
    templar.render_file_node(text, vars, options)
}

/// Whether `e` names what a read did not find (`'x' is undefined`), rather than being the
/// engine's own undefined sentence.
fn names_missing(e: &TemplateError) -> bool {
    e.is_undefined() && !e.0.starts_with(crate::template::UNDEFINED)
}

pub(super) fn lookup_error(name: &str, e: &TemplateError) -> Error {
    // The reference words a read in the file that found nothing as it is.
    if names_missing(e) {
        return crate::template::bridged::raise(e.0.clone());
    }
    // A syntax error of the file, an include the loader did not find or another plugin's failure
    // is not this lookup's: the reference words it as it is.
    if crate::template::is_not_found(&e.0)
        || (e.0.starts_with("The ") && crate::template::is_plugin_failure(&e.0))
        || e.0.starts_with("Syntax error in template: ")
        || e.0.starts_with("Error rendering template: ")
    {
        return crate::template::bridged::raise(e.0.clone());
    }
    if e.is_undefined() {
        // Kept an undefined error, so the caller's own render reports it as one.
        let detail =
            e.0.strip_prefix(crate::template::UNDEFINED)
                .unwrap_or(&e.0)
                .trim_start();
        Error::new(
            ErrorKind::UndefinedError,
            format!("in the template {name}: {detail}"),
        )
    } else {
        invalid(format!("in the template {name}: {e}"))
    }
}
