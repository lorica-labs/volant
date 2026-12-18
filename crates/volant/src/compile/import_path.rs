// SPDX-License-Identifier: GPL-3.0-or-later
//! The path of an import, rendered while the play compiles.

use crate::tags::Tagged;
use crate::value::Value;
use anyhow::bail;

use crate::playbook::PlayTask;
use crate::template::Templar;

use super::builder::Builder;

impl Builder<'_> {
    /// An import's path, rendered when it holds a template. Measured on ansible-core 2.19.12: it
    /// reads `role_path`, `playbook_dir`, the play's `vars:`, `-e` and the roles' `defaults` and
    /// `vars`, and an inventory variable is undefined there, which stops the run at exit 4.
    ///
    /// The statement's own `vars:` are read over those: measured, `import_tasks: "{{ task_var }}"`
    /// beside `vars: {task_var: other.yml}` imports `other.yml`.
    pub(super) fn import_path(&self, name: &str, own: &Tagged) -> anyhow::Result<String> {
        if !Templar::is_template(name) {
            return Ok(name.to_string());
        }
        let templar = Templar::new(self.file_dir.clone());
        let mut vars = self.compile_vars();
        vars.extend(own);
        match templar.render(name, &vars) {
            Ok(Value::String(path)) => Ok(path.to_string()),
            Ok(other) => Ok(other.to_string()),
            Err(err) => bail!(
                "Error when evaluating variable in import path '{name}': {}",
                err.0
            ),
        }
    }

    /// A step's tags, a template among them rendered against the same variables as an import's
    /// path: measured on ansible-core 2.19.12, `tags: "{{ the_tags }}"` over a play's `vars:`
    /// lists and selects as the tags it renders to. One that cannot be rendered stays as written.
    pub(super) fn rendered_tags(&self, tags: &[String]) -> Vec<String> {
        if !tags.iter().any(|t| Templar::is_template(t)) {
            return tags.to_vec();
        }
        let vars = self.compile_vars();
        let templar = Templar::new(self.file_dir.clone());
        let mut out = Vec::new();
        for tag in tags {
            if !Templar::is_template(tag) {
                out.push(tag.clone());
                continue;
            }
            match templar.render(tag, &vars) {
                Ok(Value::Array(items)) => out.extend(items.iter().map(|i| match i {
                    Value::String(s) => s.to_string(),
                    other => other.to_string(),
                })),
                Ok(Value::String(text)) => out.extend(
                    text.split(',')
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                        .map(str::to_string),
                ),
                Ok(other) => out.push(other.to_string()),
                Err(_) => out.push(tag.clone()),
            }
        }
        out
    }

    /// An `import_role` with its `allow_duplicates`, `public` and `rolespec_validate` rendered
    /// when they hold a template, against the same variables as an import's path: measured on
    /// ansible-core 2.19.12, `allow_duplicates: "{{ False | bool }}"` runs the role once. One that
    /// cannot be rendered stays as written, for the reading to refuse.
    pub(super) fn rendered_flags(&self, task: &PlayTask) -> PlayTask {
        let keys = ["allow_duplicates", "public", "rolespec_validate"];
        let templated = |key: &&str| task.args.get(*key).and_then(Value::as_str);
        if !keys.iter().filter_map(templated).any(Templar::is_template) {
            return task.clone();
        }
        let (vars, templar) = (self.compile_vars(), Templar::new(self.file_dir.clone()));
        let mut task = task.clone();
        for key in keys {
            let Some(Value::String(raw)) = task.args.get(key) else {
                continue;
            };
            if let Ok(value) = templar.render(raw, &vars) {
                task.args.insert(key.to_string(), value);
            }
        }
        task
    }

    /// The argument spec the play's `validate_argspec` names, its template rendered against the
    /// same variables as an import's path.
    pub(super) fn play_spec(
        &self,
        play: &crate::playbook::Play,
    ) -> anyhow::Result<Option<crate::playbook::PlaySpec>> {
        let Some(asked) = &play.validate_argspec else {
            return Ok(None);
        };
        // `omit` renders, to the keyword left out.
        let render = |text: &str| {
            let mut vars = self.compile_vars();
            let omit = crate::vars::omit_token();
            vars.insert("omit".into(), omit.into(), None);
            let value = Templar::new(self.file_dir.clone()).render(text, &vars)?;
            Ok::<_, crate::template::TemplateError>(
                Some(value).filter(|value| value.as_str() != Some(omit)),
            )
        };
        let value = match &asked.value {
            Value::String(text) if Templar::is_template(text) => {
                match render(text).map_err(|err| asked.refused(&err.0))? {
                    Some(value) => value,
                    None => return Ok(None),
                }
            }
            value => value.clone(),
        };
        // `true` stands for the play's name, rendered as well. One that does not render is refused
        // when the play starts.
        let name = match &asked.play {
            Some(name) if Templar::is_template(name) => match render(name) {
                Ok(name) => name.map(|name| {
                    name.as_str()
                        .map_or_else(|| name.to_string(), str::to_string)
                }),
                Err(_) if value == Value::Bool(true) => return Ok(None),
                Err(_) => None,
            },
            name => name.clone(),
        };
        asked.resolve(&value, name.filter(|name| !name.is_empty()))
    }

    /// What a template renders against while the play compiles, before any host: the roles'
    /// `defaults`, the play's `vars:`, the extra variables and `playbook_dir`, the roles' `vars`,
    /// and `role_path`.
    fn compile_vars(&self) -> Tagged {
        let mut vars = Tagged::default();
        for role in &self.roles {
            vars.extend(&role.defaults);
        }
        vars.extend(&self.static_vars);
        for role in &self.roles {
            vars.extend(&role.vars);
        }
        if let Some(dir) = &self.role_dir {
            let dir = Value::String(dir.display().to_string().into());
            vars.insert("role_path".into(), dir, None);
        }
        vars
    }
}
