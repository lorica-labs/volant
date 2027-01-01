// SPDX-License-Identifier: GPL-3.0-or-later
//! `collection init` and `role init`: a new collection or role, as `GalaxyCLI.execute_init` of
//! ansible-core 2.22.1 writes it, from ansible-core's own skeleton or from a skeleton directory.

mod role;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::tags::{TagMap, Tagged};
use crate::value::{Map, Value, json};
use regex::Regex;

use super::Failure;
use crate::template::Templar;

/// ansible-core 2.19.12's default collection skeleton. `galaxy.yml` is the file it renders from
/// its own metadata for the default values, with the collection's name left to fill in.
const GALAXY_YML: &str = include_str!("skeleton/galaxy.yml.j2");
const README: &str = include_str!("skeleton/README.md.j2");
const PLUGINS_README: &str = include_str!("skeleton/plugins_README.md.j2");
const RUNTIME: &str = include_str!("skeleton/runtime.yml");

/// What `init` is given.
pub struct Init<'a> {
    pub name: &'a str,
    /// `--type` of a role, `default` without it; none for a collection.
    pub role_type: Option<&'a str>,
    pub init_path: &'a str,
    pub force: bool,
    /// `--collection-skeleton` or `--role-skeleton`, else the setting of the same name;
    /// ansible-core's own when neither.
    pub skeleton: Option<&'a str>,
    /// `GALAXY_*_SKELETON_IGNORE`, read for a skeleton directory only.
    pub ignore: &'a [String],
    /// With their tags: a template written in one is rendered where a skeleton reads it.
    pub extra_vars: Tagged,
}

/// `init` as the command line gives it, with the settings of `ansible.cfg` and the
/// environment: `(--init-path, --*-skeleton)`, `--force`, `--extra-vars` and a role's `--type`.
pub fn given(
    (name, role_type): (&str, Option<&str>),
    (init_path, skeleton): (Option<&str>, Option<&str>),
    force: bool,
    extra_vars: &[String],
    config: &crate::config::Config,
) -> Result<i32, Failure> {
    let env = |name: &str| std::env::var(name).ok();
    let settings = super::settings::Settings::new(&config.galaxy, &env);
    let (configured, ignore) = if role_type.is_some() {
        (settings.role_skeleton(), settings.role_skeleton_ignore())
    } else {
        (
            settings.collection_skeleton(),
            settings.collection_skeleton_ignore(),
        )
    };
    let cwd = std::env::current_dir().map_err(|e| io(&e))?;
    let extra_vars = crate::vars::parse_extra_vars(extra_vars, &cwd)
        .map_err(|e| Failure::error(format!("{e:#}")))?;
    create(&Init {
        name,
        role_type,
        init_path: init_path.unwrap_or("./"),
        force,
        skeleton: skeleton.or(configured.as_deref()),
        ignore: &ignore,
        extra_vars,
    })
}

/// Writes the collection under `<init path>/<namespace>/<name>`, or the role under
/// `<init path>/<name>`, and says so.
pub fn create(init: &Init) -> Result<i32, Failure> {
    let (kind, noun, root, data) = if let Some(role_type) = init.role_type {
        let root = Path::new(init.init_path).join(init.name);
        ("Role", "role", root, role_data(init.name, role_type))
    } else {
        let Some((namespace, name)) = init
            .name
            .split_once('.')
            .filter(|_| super::requirements::is_collection_name(init.name))
        else {
            return Err(Failure::error(format!(
                "Invalid collection name '{}', name must be in the format <namespace>.<collection>. \nPlease make sure namespace and collection name contains characters from [a-zA-Z0-9_] only.",
                init.name
            )));
        };
        (
            "Collection",
            "collection",
            Path::new(init.init_path).join(namespace).join(name),
            inject_data(namespace, name),
        )
    };
    if root.exists() {
        if root.is_file() {
            return Err(Failure::error(format!(
                "- the path {} already exists, but is a file - aborting",
                root.display()
            )));
        }
        if !init.force {
            return Err(Failure::error(format!(
                "- the directory {} already exists. You can use --force to re-initialize this directory,\nhowever it will reset any main.yml files that may have\nbeen modified there already.",
                root.display()
            )));
        }
        // The contents go and the directory stays, in case it is the working directory.
        empty(&root).map_err(|e| io(&e))?;
    }
    let skeleton = init
        .skeleton
        .map(|s| crate::config::expand_home(s, Path::new("")));
    if let Some(dir) = skeleton.as_deref().filter(|dir| !dir.exists()) {
        return Err(Failure::error(format!(
            "- the skeleton path '{}' does not exist, cannot init {noun}",
            dir.display()
        )));
    }
    // ansible-core fails here on the path of a skeleton it does not have.
    let builtin = match init.role_type.filter(|_| skeleton.is_none()) {
        Some(role_type) => Some(role::files(role_type).ok_or_else(|| {
            Failure::error(format!(
                "- the role type '{role_type}' has no skeleton, cannot init role (use default, container, apb or network)"
            ))
        })?),
        None => None,
    };
    let mut vars = Tagged::new(data, TagMap::default());
    vars.overlay(&init.extra_vars);
    std::fs::create_dir_all(&root).map_err(|e| io(&e))?;
    let written = match &skeleton {
        Some(dir) => {
            let ignore = patterns(init.ignore)?;
            let walk = Walk {
                skeleton: dir,
                root: &root,
                ignore: &ignore,
                vars: &vars,
                role: init.role_type.is_some(),
            };
            walk.dir(Path::new(""))
        }
        None => match builtin {
            Some(files) => role_skeleton(&root, files, &vars),
            None => default_skeleton(&root, &vars),
        },
    };
    if let Err(failed) = written {
        return Err(match failed {
            Written::Io(e) => io(&e),
            Written::Link(path) => Failure::error(format!(
                "- refusing to write {} through a symbolic link of the skeleton",
                path.display()
            )),
            Written::Template(source, e) => {
                let _ = std::fs::remove_dir_all(&root);
                Failure::error(format!(
                    "Failed to create {kind} {}. Templating {} failed with the error: {e}",
                    init.name,
                    source.display()
                ))
            }
        });
    }
    println!("- {kind} {} was created successfully", init.name);
    Ok(0)
}

/// The values ansible-core gives a collection skeleton's templates, before `--extra-vars`.
fn inject_data(namespace: &str, name: &str) -> Map<String, Value> {
    let Value::Object(map) = json!({
        "description": "your collection description",
        "ansible_plugin_list_dir": "https://docs.ansible.com/ansible-core/2.22/plugins/plugins.html",
        "namespace": namespace,
        "collection_name": name,
        "version": "1.0.0",
        "readme": "README.md",
        "authors": ["your name <example@domain.com>"],
        "license": ["GPL-2.0-or-later"],
        "repository": "http://example.com/repository",
        "documentation": "http://docs.example.com",
        "homepage": "http://example.com",
        "issues": "http://example.com/issue/tracker",
        "build_ignore": [],
    }) else {
        unreachable!("a JSON object literal")
    };
    Arc::unwrap_or_clone(map)
}

/// The values ansible-core gives a role skeleton's templates, before `--extra-vars`. Its
/// `min_ansible_version` is the first three characters of its version, `2.2` for 2.22.1.
fn role_data(name: &str, role_type: &str) -> Map<String, Value> {
    let Value::Object(map) = json!({
        "description": "your role description",
        "ansible_plugin_list_dir": "https://docs.ansible.com/ansible-core/2.22/plugins/plugins.html",
        "author": "your name",
        "company": "your company (optional)",
        "license": "license (GPL-2.0-or-later, MIT, etc)",
        "role_name": name,
        "role_type": role_type,
        "issue_tracker_url": "http://example.com/issue/tracker",
        "repository_url": "http://example.com/repository",
        "documentation_url": "http://docs.example.com",
        "homepage_url": "http://example.com",
        "min_ansible_version": "2.2",
        "dependencies": [],
    }) else {
        unreachable!("a JSON object literal")
    };
    Arc::unwrap_or_clone(map)
}

/// ansible-core's own role skeleton: its `.j2` files rendered, the rest written as they are.
fn role_skeleton(root: &Path, files: &[(&str, &str)], vars: &Tagged) -> Result<(), Written> {
    for dir in ["files", "templates"] {
        std::fs::create_dir_all(root.join(dir))?;
    }
    for &(path, text) in files {
        let to = root.join(path.strip_suffix(".j2").unwrap_or(path));
        std::fs::create_dir_all(to.parent().unwrap_or(root))?;
        if path.ends_with(".j2") {
            let rendered =
                render(text, vars).map_err(|e| Written::Template(PathBuf::from(path), e))?;
            std::fs::write(to, rendered)?;
        } else {
            std::fs::write(to, text)?;
        }
    }
    Ok(())
}

/// Why a skeleton was not written: a file operation, a rendered file whose place a link of the
/// skeleton took, or a template and its error.
enum Written {
    Io(std::io::Error),
    Link(PathBuf),
    Template(PathBuf, crate::template::TemplateError),
}

impl From<std::io::Error> for Written {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

fn io(e: &std::io::Error) -> Failure {
    Failure::unexpected(&e.to_string())
}

/// Removes everything under `dir`, as the reference's `os.walk` over it does with `--force`.
fn empty(dir: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() && !path.is_symlink() {
            std::fs::remove_dir_all(&path)?;
        } else {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// `text` rendered with `vars`, as a skeleton's `.j2` file is.
fn render(text: &str, vars: &Tagged) -> Result<String, crate::template::TemplateError> {
    Ok(match Templar::new(PathBuf::from(".")).render(text, vars)? {
        Value::String(s) => s.to_string(),
        other => other.to_string(),
    })
}

/// ansible-core's own skeleton: its `.git_keep` files are left out, so `docs/` and `roles/` stay
/// empty.
fn default_skeleton(root: &Path, vars: &Tagged) -> Result<(), Written> {
    let mut galaxy = vars.clone();
    let name = vars["collection_name"].clone();
    galaxy.insert("name".into(), name, vars.tree("collection_name").cloned());
    for dir in ["docs", "meta", "plugins", "roles"] {
        std::fs::create_dir_all(root.join(dir))?;
    }
    for (path, text, vars) in [
        ("galaxy.yml", GALAXY_YML, &galaxy),
        ("README.md", README, vars),
        ("plugins/README.md", PLUGINS_README, vars),
    ] {
        let rendered = render(text, vars).map_err(|e| Written::Template(PathBuf::from(path), e))?;
        std::fs::write(root.join(path), rendered)?;
    }
    std::fs::write(root.join("meta/runtime.yml"), RUNTIME)?;
    Ok(())
}

/// `GALAXY_COLLECTION_SKELETON_IGNORE` as `re.match` reads each pattern: anchored at the start.
fn patterns(ignore: &[String]) -> Result<Vec<Regex>, Failure> {
    ignore
        .iter()
        .map(|p| Regex::new(&format!("^(?:{p})")).map_err(|e| Failure::error(e.to_string())))
        .collect()
}

/// A skeleton directory copied into the collection or role, as the reference's `os.walk` over it copies
/// it: top-down, symbolic links copied as links and never followed into.
struct Walk<'a> {
    skeleton: &'a Path,
    root: &'a Path,
    ignore: &'a [Regex],
    vars: &'a Tagged,
    role: bool,
}

impl Walk<'_> {
    /// The directory `rel` of the skeleton, empty for its top.
    fn dir(&self, rel: &Path) -> Result<(), Written> {
        let source = self.skeleton.join(rel);
        let (mut dirs, mut files) = (Vec::new(), Vec::new());
        for entry in std::fs::read_dir(&source)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.path().is_dir() {
                dirs.push(name);
            } else {
                files.push(name);
            }
        }
        dirs.retain(|d| !self.ignore.iter().any(|r| r.is_match(d)));
        let parts: Vec<_> = rel.iter().map(|p| p.to_string_lossy()).collect();
        // A role's `templates`, and a collection's `playbooks/*/templates` and
        // `roles/*/templates`, hold templates of their own, copied as they are.
        let top = parts.first().map(AsRef::as_ref);
        let in_templates = if self.role {
            top == Some("templates")
        } else {
            matches!(top, Some("playbooks" | "roles")) && parts.iter().any(|p| p == "templates")
        };
        for file in files {
            // As `os.path.join(rel_root, f)`, with `.` for the top.
            let shown = if rel.as_os_str().is_empty() {
                format!("./{file}")
            } else {
                format!("{}/{file}", rel.display())
            };
            if self.ignore.iter().any(|r| r.is_match(&shown)) {
                continue;
            }
            let from = source.join(&file);
            // As `os.path.splitext`, which sees no extension in `.j2` or `..j2`.
            let stem = file
                .strip_suffix(".j2")
                .filter(|stem| !in_templates && stem.chars().any(|c| c != '.'));
            match stem {
                Some(stem) => {
                    let text = std::fs::read_to_string(&from)?;
                    let rendered =
                        render(&text, self.vars).map_err(|e| Written::Template(from, e))?;
                    let to = self.root.join(rel).join(stem);
                    // A link the skeleton holds under the same name would send the text
                    // wherever it points.
                    if to.is_symlink() {
                        return Err(Written::Link(to));
                    }
                    std::fs::write(to, rendered)?;
                }
                None => copy(&from, &self.root.join(rel).join(&file))?,
            }
        }
        for dir in &dirs {
            let to = self.root.join(rel).join(dir);
            if to.exists() {
                continue;
            }
            let from = source.join(dir);
            if from.is_symlink() {
                copy(&from, &to)?;
            } else {
                std::fs::create_dir(&to)?;
            }
        }
        for dir in dirs {
            if !source.join(&dir).is_symlink() {
                self.dir(&rel.join(dir))?;
            }
        }
        Ok(())
    }
}

/// `shutil.copyfile(from, to, follow_symlinks=False)`: a link is copied as a link.
fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    if from.is_symlink() {
        return std::os::unix::fs::symlink(std::fs::read_link(from)?, to);
    }
    std::fs::copy(from, to).map(drop)
}
