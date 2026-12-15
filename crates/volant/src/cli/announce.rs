// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::PathBuf;

use super::args::PlaybookArgs;
use super::plays::Plays;
use super::python_callbacks::{Wanted, python_callbacks};
use crate::config::Config;
use crate::inventory::Source;
use crate::playbook;
use crate::render::{Aggregate, Junit, Profile, Renderer, StdoutCallback};

/// What `--version` prints: Volant's own version and the ansible-core release it matches.
pub(super) fn version_line() -> String {
    format!(
        "volant {} (ansible-core {} compatible)",
        crate::VERSION,
        crate::vars::ansible_version()["full"]
            .as_str()
            .unwrap_or_default()
    )
}

/// The configuration file the run reads, made absolute.
pub(super) fn config_path() -> Option<PathBuf> {
    let path = crate::config::locate()?;
    Some(std::path::absolute(&path).unwrap_or(path))
}

/// The `-v` line about the configuration file.
pub(super) fn config_line() -> String {
    match config_path() {
        Some(path) => format!("Using {} as config file", path.display()),
        None => "No config file found; using defaults".to_string(),
    }
}

/// The lines the reference prints before it reads an inventory: the version block at `-vv`, the
/// configuration file at `-v`, and at `-vvvv` the plugin set-up.
pub(super) fn announce(out: &mut Renderer, run: Option<&PlaybookArgs>) {
    if out.verbose_at(2) {
        if let Some(args) = run {
            let program = if args.adhoc_pattern.is_some() {
                "ansible"
            } else {
                "ansible-playbook"
            };
            out.verbose(2, &super::version::block(program, &module_path_dirs(args)));
        } else {
            out.plain(2, &version_line());
        }
    }
    if out.verbose_at(1) {
        out.verbose(1, &config_line());
    }
    out.verbose(4, "setting up inventory plugins");
    // The reference's own line, trailing space included: it names the directory its collection
    // loader found `ansible.builtin` in, and the built-in plugins live in no directory here.
    out.verbose(4, "Loading collection ansible.builtin from ");
}

/// What the pinned community.general (13.4.0) says of its `yaml` callback, which `yaml` routes to.
const YAML_REMOVED: &str = "The 'community.general.yaml' callback plugin has been removed. The plugin has been superseded by the option `result_format=yaml` in callback plugin ansible.builtin.default from ansible-core 2.13 onwards. This feature was removed from collection 'community.general' version 12.0.0.";

/// The `result_format` and `pretty_results` options of `default` and `minimal`, the first checked
/// against its choices when the callback loads: `Err` is the exit code of a value it refuses,
/// already said. An empty value is not a choice either (measured: exit 5).
fn result_format(config: &Config, stdout: StdoutCallback, out: &mut Renderer) -> Result<(), i32> {
    let yaml = match config.callback_result_format.as_deref() {
        None | Some("json") => false,
        Some("yaml") => true,
        Some(other) => {
            let origin = if std::env::var_os("ANSIBLE_CALLBACK_RESULT_FORMAT").is_some() {
                "env: ANSIBLE_CALLBACK_RESULT_FORMAT".to_string()
            } else {
                config_path().unwrap_or_default().display().to_string()
            };
            eprintln!(
                "[ERROR]: Config 'result_format' for '{}' callback plugin from '{origin}' has an invalid value '{other}'. Valid values are: json, yaml.",
                stdout.name()
            );
            return Err(5);
        }
    };
    out.set_result_format(yaml, config.callbacks.pretty_results);
    Ok(())
}

/// The callback `name` enables beside the stdout one, when this engine prints it: `tree` writes its
/// files through the renderer and returns nothing, `timer` and `profile_tasks` load from
/// ansible.posix when the controller has that collection. `None` for any other name.
fn aggregate(config: &Config, name: &str, out: &mut Renderer) -> Option<Result<Aggregate, String>> {
    let posix = |plugin: &str| {
        let file = format!("ansible/posix/plugins/callback/{plugin}.py");
        crate::runtime::collections::after(
            config.collections_path.clone(),
            crate::runtime::collections::active_dir(),
        )
        .iter()
        .any(|path| {
            path.join("ansible_collections").join(&file).is_file() || path.join(&file).is_file()
        })
    };
    let option = |env: &str, key: &str| config.callbacks.option(env, "callback_profile_tasks", key);
    // The short names are ansible-core's redirects to ansible.posix, said at `-vv`.
    if matches!(name, "timer" | "profile_tasks") && posix(name) {
        out.verbose(
            2,
            &format!("redirecting (type: callback) ansible.builtin.{name} to ansible.posix.{name}"),
        );
    }
    match name {
        "tree" | "ansible.builtin.tree" => {
            let dir = config
                .callbacks
                .option("ANSIBLE_CALLBACK_TREE_DIR", "callback_tree", "directory")
                .unwrap_or_else(|| "~/.ansible/tree".to_string());
            let cwd = std::env::current_dir().unwrap_or_default();
            out.enable_tree(crate::config::expand_home(&dir, &cwd));
            None
        }
        "junit" | "ansible.builtin.junit" => {
            Some(Junit::new().map(|junit| Aggregate::Junit(Box::new(junit))))
        }
        "timer" | "ansible.posix.timer" if posix("timer") => {
            Some(Ok(Aggregate::Timer(std::time::Instant::now())))
        }
        "profile_tasks" | "ansible.posix.profile_tasks" if posix("profile_tasks") => Some(
            Profile::new(|key| match key {
                "output_limit" => option("PROFILE_TASKS_TASK_OUTPUT_LIMIT", "task_output_limit"),
                "sort_order" => option("PROFILE_TASKS_SORT_ORDER", "sort_order"),
                "summary_only" => option("PROFILE_TASKS_SUMMARY_ONLY", "summary_only"),
                "datetime_format" => option("PROFILE_TASKS_DATETIME_FORMAT", "datetime_format"),
                _ => None,
            })
            .map(|profile| Aggregate::Profile(Box::new(profile))),
        ),
        _ => None,
    }
}

/// Sets up the enabled callbacks this engine has, and returns the names left for ansible-core.
/// `volant.compat.record` records ansible-core's runs for this engine, which has nothing to
/// record, so an `ansible.cfg` both share enables it without a word here.
fn enabled_callbacks(config: &Config, out: &mut Renderer) -> Result<Vec<String>, i32> {
    let mut aggregates = Vec::new();
    let mut python = Vec::new();
    for enabled in &config.callbacks.enabled {
        match aggregate(config, enabled, out) {
            Some(Ok(aggregate)) => aggregates.push(aggregate),
            Some(Err(why)) => {
                eprintln!("[ERROR]: {why}");
                return Err(1);
            }
            None if StdoutCallback::named(enabled).is_none() && !enabled.starts_with("volant.") => {
                python.push(enabled.clone());
            }
            None => {}
        }
    }
    out.set_aggregates(aggregates);
    Ok(python)
}

/// The notice of the deprecated stdout callback `name`, as ansible-core 2.22.1 words it, with
/// where the setting that chose it was read; `None` for a command-line option.
pub(super) fn deprecated_callback(name: &str, origin: Option<(String, Option<String>)>) {
    let (origin, quoted) = origin.unwrap_or_else(|| ("<unknown>".into(), Some(name.into())));
    let quoted = quoted.map_or_else(String::new, |q| format!("\n\n{q}"));
    playbook::print_deprecation(&format!(
        "{name} has been deprecated. Use another callback plugin, or vendor and/or move the {name} callback to a collection. This feature will be removed from ansible-core version 2.23.\nOrigin: {origin}{quoted}"
    ));
}

/// Loads the run's callbacks, before the first playbook: the stdout one from `stdout_callback`,
/// the enabled ones from `callbacks_enabled`, as ansible-core 2.19.12's `load_callbacks` does.
/// `Err(code)` ends the run: a stdout callback this engine does not have, or a `result_format`
/// the callback refuses.
///
/// The ad hoc command loads `oneline` for `-o`, and otherwise `minimal` unless
/// `bin_ansible_callbacks` is on and `stdout_callback` names another.
pub(super) fn load_callbacks(
    config: &Config,
    args: &PlaybookArgs,
    plays: &Plays<'_>,
    out: &mut Renderer,
) -> Result<(), i32> {
    let adhoc = match plays {
        Plays::Adhoc(adhoc) => Some(*adhoc),
        Plays::Files | Plays::Replay(_) => None,
    };
    let configured = config.callbacks.stdout.as_deref().unwrap_or("default");
    let loads = adhoc.is_none() || config.callbacks.adhoc_loads;
    let name = match adhoc {
        Some(adhoc) if adhoc.callbacks().0 => "oneline",
        Some(_) if loads && configured != "default" => configured,
        Some(_) => "minimal",
        None => configured,
    };
    if matches!(
        name,
        "yaml" | "ansible.builtin.yaml" | "community.general.yaml"
    ) {
        eprintln!("[ERROR]: {YAML_REMOVED}");
        return Err(1);
    }
    let stdout = StdoutCallback::named(name);
    let python_enabled = if loads {
        enabled_callbacks(config, out)?
    } else {
        Vec::new()
    };
    let wanted = Wanted {
        stdout: stdout.is_none().then_some(name),
        enabled: python_enabled,
        additional: loads,
        adhoc_dir: adhoc.and_then(|adhoc| adhoc.dir()),
    };
    match python_callbacks(config, args, &wanted) {
        Ok(Some(python)) => out.set_python_callbacks(python, stdout.is_none()),
        Ok(None) => {}
        Err(why) if stdout.is_none() => {
            eprintln!("[ERROR]: {why}");
            return Err(1);
        }
        // No interpreter: what the run named is what it cannot load, as ansible-core would say.
        Err(why) if wanted.enabled.is_empty() => {
            out.warning(&format!("Python callback plugins not loaded: {why}"), false);
        }
        Err(_) => {
            for enabled in &wanted.enabled {
                out.warning(
                    &format!("Skipping callback plugin '{enabled}', unable to load"),
                    false,
                );
            }
        }
    }
    if adhoc.is_some() {
        out.hear_playbook(std::path::Path::new("__adhoc_playbook__"));
    }
    let Some(stdout) = stdout else {
        return Ok(());
    };
    if matches!(stdout, StdoutCallback::Default | StdoutCallback::Minimal) {
        result_format(config, stdout, out)?;
    }
    out.set_stdout_callback(stdout);
    if let Some(indent) = config.callbacks.json_indent {
        out.set_json_indent(indent);
    }
    // The ad hoc command prints the notice once its pattern is resolved.
    if adhoc.is_none() && stdout.removed_in().is_some() {
        deprecated_callback(stdout.name(), crate::config::run().stdout_origin);
    }
    let kind = if stdout == StdoutCallback::Tree {
        "aggregate"
    } else {
        "stdout"
    };
    out.verbose(
        4,
        &format!(
            "Loading callback plugin {} of type {kind}, v2.0 from the built-in callback",
            stdout.name()
        ),
    );
    skipped_callbacks(stdout, adhoc.is_some(), out);
    if adhoc.is_some_and(|adhoc| adhoc.callbacks().1) {
        out.verbose(
            4,
            "Loading callback plugin tree of type aggregate, v2.0 from the built-in callback",
        );
    }
    Ok(())
}

/// The stdout callbacks `-vv` says it left alone. A playbook run says it after its imports, so
/// before its first playbook banner, and a listing never does.
fn skipped_callbacks(stdout: StdoutCallback, adhoc: bool, out: &mut Renderer) {
    for skipped in ["default", "minimal", "oneline"] {
        if skipped != stdout.name() {
            let line =
                format!("Skipping callback '{skipped}', as we already have a stdout callback.");
            if adhoc {
                out.verbose(2, &line);
            } else {
                out.before_playbook(line);
            }
        }
    }
}

/// The sources a run reads: every `-i`, else the configuration's, else the reference's
/// `/etc/ansible/hosts`.
pub(super) fn inventory_sources(given: &[String], config: &Config) -> Vec<Source> {
    if !given.is_empty() {
        return given.iter().map(|s| Source::new(s)).collect();
    }
    if !config.inventory.is_empty() {
        return config
            .inventory
            .iter()
            .map(|p| Source::new(&p.to_string_lossy()))
            .collect();
    }
    vec![Source::default_source()]
}

/// The options `-vvvv` lists under each playbook's banner, in the reference's order. As in the
/// reference, an option shows when it holds a value: the ones with a default (`connection`,
/// `become_method`, `tags`, `inventory`, `forks`) always, the rest when the command line gave
/// them. The transfer arguments show though no transfer of this engine uses `scp` or `sftp`.
#[expect(
    clippy::too_many_lines,
    reason = "one line per option, in the reference's order"
)]
pub(super) fn options_dump(args: &PlaybookArgs, config: &Config, forks: usize) -> Vec<String> {
    // A Python tuple's repr: strings with Python's quoting, a lone item keeping its comma.
    let tuple = |items: Vec<String>| {
        let items: Vec<String> = items.iter().map(|i| py_str(i)).collect();
        match items.as_slice() {
            [one] => format!("({one},)"),
            _ => format!("({})", items.join(", ")),
        }
    };
    let tags: Vec<String> = args
        .tags
        .iter()
        .flat_map(|t| crate::config::tag_list(t))
        .collect();
    let skip_tags: Vec<String> = args
        .skip_tags
        .iter()
        .flat_map(|t| crate::config::tag_list(t))
        .collect();
    let inventory: Vec<String> = inventory_sources(&args.hosts.inventory, config)
        .iter()
        .map(|s| s.text().to_string())
        .collect();
    let playbooks: Vec<String> = args
        .playbooks
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    let mut lines = vec![
        format!("Positional arguments: {}", playbooks.join(" ")),
        format!("verbosity: {}", args.verbose),
    ];
    let mut given = |key: &str, value: Option<String>| {
        if let Some(value) = value {
            lines.push(format!("{key}: {value}"));
        }
    };
    let key = args
        .connect
        .private_key
        .clone()
        .or_else(|| config.private_key_file.clone());
    given(
        "private_key_file",
        key.map(|p| std::path::absolute(&p).unwrap_or(p).display().to_string()),
    );
    given(
        "remote_user",
        args.connect
            .user
            .clone()
            .or_else(|| config.remote_user.clone()),
    );
    given(
        "connection",
        Some(
            args.connect
                .connection
                .as_deref()
                .unwrap_or("ssh")
                .to_string(),
        ),
    );
    given("timeout", args.connect.timeout.map(|t| t.to_string()));
    given("ssh_common_args", args.connect.ssh_common_args.clone());
    given("sftp_extra_args", args.connect.sftp_extra_args.clone());
    given("scp_extra_args", args.connect.scp_extra_args.clone());
    given("ssh_extra_args", args.connect.ssh_extra_args.clone());
    let flag = |on: bool| on.then(|| "True".to_string());
    given("force_handlers", flag(args.force_handlers));
    given("become", flag(args.escalation.r#become));
    given(
        "become_method",
        Some(
            args.escalation
                .become_method
                .as_deref()
                .unwrap_or(&config.become_method)
                .to_string(),
        ),
    );
    given("become_user", args.escalation.become_user.clone());
    given(
        "tags",
        Some(tuple(if tags.is_empty() {
            vec!["all".to_string()]
        } else {
            tags
        })),
    );
    given(
        "skip_tags",
        (!skip_tags.is_empty()).then(|| tuple(skip_tags)),
    );
    given("check", flag(args.check));
    given("diff", flag(args.diff));
    given("inventory", Some(tuple(inventory)));
    given("subset", args.hosts.limit.clone());
    given("flush_cache", flag(args.flush_cache));
    given(
        "extra_vars",
        (!args.extra_vars.is_empty()).then(|| tuple(args.extra_vars.clone())),
    );
    given(
        "vault_password_files",
        (!args.vault.vault_password_file.is_empty()).then(|| {
            tuple(
                args.vault
                    .vault_password_file
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect(),
            )
        }),
    );
    given("forks", Some(forks.to_string()));
    let modules: Vec<String> = module_path_dirs(args)
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    given("module_path", (!modules.is_empty()).then(|| tuple(modules)));
    given("step", flag(args.step));
    given("start_at_task", args.start_at_task.clone());
    lines
}

/// The `-M` directories as the reference reads them: each argument split on `:`, empty parts
/// dropped, every path made absolute. A later `-M` goes in front of the earlier ones (the
/// option prepends), and the order inside one argument stays.
pub(super) fn module_path_dirs(args: &PlaybookArgs) -> Vec<PathBuf> {
    args.module_path
        .iter()
        .rev()
        .flat_map(|list| list.split(crate::dirs::LIST_SEPARATOR))
        .filter(|part| !part.is_empty())
        .map(|part| std::path::absolute(part).unwrap_or_else(|_| PathBuf::from(part)))
        .collect()
}

/// A Python `str`'s repr: single quotes unless the text holds one and no double quote.
pub(super) fn py_str(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let body = text
        .replace('\\', r"\\")
        .replace(quote, &format!("\\{quote}"))
        .replace('\n', r"\n")
        .replace('\t', r"\t")
        .replace('\r', r"\r");
    format!("{quote}{body}{quote}")
}

/// The reference reads group_vars and host_vars as the first play starts, so a vaulted file it
/// cannot decrypt stops the run after that play's banner.
pub(super) fn banner_before_vars_refusal(
    out: &mut Renderer,
    err: &anyhow::Error,
    playbooks: &[playbook::Playbook],
) {
    if err
        .downcast_ref::<crate::stats::Refusal>()
        .is_some_and(|r| r.code == 4)
    {
        first_banner(out, playbooks);
    }
}

/// The first play's banner, which the reference prints before the vars plugins run as that
/// play's first task reads its variables.
pub(super) fn first_banner(out: &mut Renderer, playbooks: &[playbook::Playbook]) {
    if let Some(play) = playbooks.iter().flat_map(|pb| &pb.plays).next() {
        out.play_of(play);
    }
}

#[cfg(test)]
mod tests;
