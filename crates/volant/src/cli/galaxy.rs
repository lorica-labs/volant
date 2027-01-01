// SPDX-License-Identifier: GPL-3.0-or-later
//! The `galaxy` command: the options of `ansible-galaxy` 2.19.12, its install directories, the
//! checks it makes before any work, then the subcommand. The commands that need a Galaxy
//! account are refused.

mod args;

pub use args::GalaxyArgs;
use args::{Collection, Kind, Role};

use crate::config::Config;
use crate::galaxy::api::servers::{Servers, pins};
use crate::galaxy::api::{Files, Server};
use crate::galaxy::build::Source;
use crate::galaxy::requirements::{self, Requirements};
use crate::galaxy::settings::{self, Settings};
use crate::galaxy::{self, Failure};
use crate::galaxy::{download, install, inventory, role};

/// The arguments after the program name, with `role` put first when they name no kind, as
/// `GalaxyCLI.parse` does: `ansible-galaxy install -r requirements.yml` installs roles.
pub fn implicit_role(mut args: Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    let named = args.iter().any(|a| a == "role" || a == "collection");
    let asks = args
        .first()
        .is_some_and(|a| a == "-h" || a == "--help" || a == "--version");
    if !args.is_empty() && !named && !asks {
        args.insert(0, "role".into());
    }
    args
}

/// Runs `args` and returns the exit code.
#[must_use]
pub fn galaxy(args: GalaxyArgs) -> i32 {
    if args.version {
        println!("{}", super::version::block("ansible-galaxy", &[]));
        return 0;
    }
    let Some(kind) = args.kind else {
        return super::program::missing_subcommand("galaxy", "TYPE", "TYPE");
    };
    if args.verbose >= 2 {
        crate::render::print_verbose(&super::version::block("ansible-galaxy", &[]));
    }
    if args.verbose >= 1 {
        crate::render::print_verbose(&super::announce::config_line());
    }
    match run(&kind, args.verbose) {
        Ok(code) => code,
        Err(failure) => {
            eprintln!("[ERROR]: {}", failure.shown());
            failure.code
        }
    }
}

/// The checks the reference makes before the subcommand's work, then that work.
#[expect(clippy::too_many_lines)]
fn run(kind: &Kind, verbose: u8) -> Result<i32, Failure> {
    let config = Config::load().map_err(|e| Failure::error(e.to_string()))?;
    match kind {
        Kind::Collection(Collection::Install(install)) => {
            collection_install(install, &config, verbose)
        }
        Kind::Collection(Collection::Download {
            common,
            cache,
            no_deps,
            download_path,
            requirements,
            pre,
            collection,
        }) => {
            let options = install::Options {
                no_deps: *no_deps,
                pre: *pre,
                ..install::Options::default()
            };
            let cache = (cache.no_cache, cache.clear_response_cache);
            collection_download(
                common,
                (collection, requirements.as_deref()),
                download_path.as_deref(),
                (options, cache),
                &config,
                verbose,
            )
        }
        Kind::Collection(Collection::Verify {
            common,
            collections_path,
            ignore_errors,
            offline,
            requirements,
            collection_name,
            ..
        }) => {
            let flags = (*offline, *ignore_errors);
            collection_verify(
                common,
                collections_path,
                requirements.as_deref(),
                collection_name,
                flags,
                &config,
                verbose,
            )
        }
        Kind::Collection(Collection::Init {
            force,
            init_path,
            collection_skeleton,
            extra_vars,
            collection_name,
            ..
        }) => {
            let paths = (init_path.as_deref(), collection_skeleton.as_deref());
            let name = (collection_name.as_str(), None);
            galaxy::init::given(name, paths, *force, extra_vars, &config)
        }
        Kind::Collection(Collection::Build {
            force,
            output_path,
            collection,
            ..
        }) => collection_build(collection, output_path.as_deref(), *force, verbose),
        Kind::Collection(Collection::List {
            collections_path,
            format,
            collection,
            ..
        }) => {
            let given: Vec<_> = collections_path
                .iter()
                .map(|p| galaxy::resolve(p))
                .collect();
            inventory::list(
                &given,
                &configured_collections(&config),
                collection.as_deref(),
                format.as_deref().unwrap_or("human"),
                verbose,
            )
        }
        Kind::Role(Role::Install {
            common,
            force,
            roles_path,
            ignore_errors,
            no_deps,
            force_with_deps,
            requirements,
            keep_scm_meta,
            role_name,
        }) => {
            let options = role::Options {
                force: *force,
                force_with_deps: *force_with_deps,
                no_deps: *no_deps,
                ignore_errors: *ignore_errors,
                keep_scm_meta: *keep_scm_meta,
                ignore_certs: false,
                verbose,
            };
            role_install(
                common,
                (role_name, requirements.as_deref()),
                roles_path.as_deref(),
                options,
                &config,
            )
        }
        Kind::Role(Role::List {
            roles_path, role, ..
        }) => {
            let paths = galaxy::roles_paths(roles_path.as_deref(), &config.roles_path);
            role::list(&paths, role.as_deref())
        }
        // `--offline` asks for what is always so: `init` asks no server.
        Kind::Role(Role::Init {
            force,
            init_path,
            role_skeleton,
            role_type,
            extra_vars,
            role_name,
            ..
        }) => {
            let role_type = role_type.as_deref().unwrap_or("default");
            let paths = (init_path.as_deref(), role_skeleton.as_deref());
            let name = (role_name.as_str(), Some(role_type));
            galaxy::init::given(name, paths, *force, extra_vars, &config)
        }
        Kind::Role(Role::Remove {
            roles_path, role, ..
        }) => {
            let paths = galaxy::roles_paths(roles_path.as_deref(), &config.roles_path);
            role::remove(role, &paths.first().cloned().unwrap_or_default())
        }
        Kind::Collection(Collection::Publish { .. }) => Err(refused("collection publish")),
        Kind::Role(Role::Delete { .. }) => Err(refused("role delete")),
        Kind::Role(Role::Search { .. }) => Err(refused("role search")),
        Kind::Role(Role::Import { .. }) => Err(refused("role import")),
        Kind::Role(Role::Setup { .. }) => Err(refused("role setup")),
        Kind::Role(Role::Info { .. }) => Err(refused("role info")),
    }
}

/// `role install`: the roles named or listed, into the first roles path
/// (`_execute_install_role`).
fn role_install(
    common: &args::Common,
    (names, requirements): (&[String], Option<&str>),
    roles_path: Option<&str>,
    options: role::Options,
    config: &Config,
) -> Result<i32, Failure> {
    let (wanted, only) = match galaxy::one_of_roles_requirements(names, requirements)? {
        Some(file) => (requirements_of(&file, true, options.verbose)?.roles, names),
        None => (
            names
                .iter()
                .map(|name| requirements::role(&crate::value::Value::from(name.trim())))
                .collect::<Result<_, _>>()?,
            &[][..],
        ),
    };
    if wanted.is_empty() {
        println!("Skipping install, no requirements found");
        return Ok(0);
    }
    let paths = galaxy::roles_paths(roles_path, &config.roles_path);
    let options = role::Options {
        ignore_certs: ignore_certs(common, config),
        ..options
    };
    let mut servers = servers(
        common,
        (false, false),
        config,
        (options.verbose, false),
        &[],
    )?;
    role::install(&wanted, only, &paths, &mut servers, options)
}

/// `collection build`: each source tree, `.` by default, built into `--output-path`, `./` by
/// default (`execute_build`).
fn collection_build(
    sources: &[String],
    output: Option<&str>,
    force: bool,
    verbose: u8,
) -> Result<i32, Failure> {
    let output = galaxy::resolve(output.unwrap_or("./"));
    if output.is_file() {
        return Err(Failure::error(format!(
            "- the output collection directory {} is a file - aborting",
            output.display()
        )));
    }
    std::fs::create_dir_all(&output).map_err(|e| Failure::error(e.to_string()))?;
    let here = [".".to_string()];
    let sources = if sources.is_empty() {
        &here[..]
    } else {
        sources
    };
    for source in sources {
        Source::read(&galaxy::resolve(source))?.build(&output, force, verbose)?;
    }
    Ok(0)
}

/// `collection verify`: the collections named or listed, checked against their manifests or
/// the servers' copies (`execute_verify`).
fn collection_verify(
    common: &args::Common,
    collections_path: &[String],
    requirements: Option<&str>,
    collection_name: &[String],
    (offline, ignore_errors): (bool, bool),
    config: &Config,
    verbose: u8,
) -> Result<i32, Failure> {
    let wanted = match galaxy::one_of_collections_requirements(collection_name, requirements)? {
        Some(file) => requirements_of(&file, false, verbose)?.collections,
        None => collection_name
            .iter()
            .map(|name| requirements::from_string(name))
            .collect::<Result<_, _>>()?,
    };
    let mut paths: Vec<_> = collections_path
        .iter()
        .map(|p| galaxy::resolve(p))
        .collect();
    for path in configured_collections(config) {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    // `verify` has no cache options, and the reference runs it without the response cache.
    let mut servers = servers(common, (true, false), config, (verbose, offline), &wanted)?;
    let options = inventory::Verify {
        paths: &paths,
        offline,
        ignore_errors,
        verbose,
    };
    inventory::verify(&wanted, &mut servers, &options)
}

/// `collection download`: the collections resolved and saved with a `requirements.yml`
/// (`execute_download`).
fn collection_download(
    common: &args::Common,
    (collection, requirements): (&[String], Option<&str>),
    download_path: Option<&str>,
    (options, cache): (install::Options, (bool, bool)),
    config: &Config,
    verbose: u8,
) -> Result<i32, Failure> {
    let wanted = match galaxy::one_of_collections_requirements(collection, requirements)? {
        Some(file) => requirements_of(&file, false, verbose)?.collections,
        None => collection
            .iter()
            .map(|name| requirements::from_string(name))
            .collect::<Result<_, _>>()?,
    };
    let mut servers = servers(common, cache, config, (verbose, false), &wanted)?;
    let (wanted, _clones) =
        install::prepare(&wanted, ignore_certs(common, config), options.no_deps)?;
    let output = galaxy::resolve(download_path.unwrap_or("./collections"));
    std::fs::create_dir_all(&output).map_err(|e| Failure::error(e.to_string()))?;
    download::collections(wanted, &output, &mut servers, options, verbose)
}

/// `collection install`: tarballs and names from Galaxy servers. Directories, URLs, git and
/// signatures are refused until they are native.
fn collection_install(
    install: &args::CollectionInstall,
    config: &Config,
    verbose: u8,
) -> Result<i32, Failure> {
    let wanted = match galaxy::one_of_collections_requirements(
        &install.collection_name,
        install.requirements.as_deref(),
    )? {
        Some(file) => requirements_of(&file, false, verbose)?.collections,
        None => install
            .collection_name
            .iter()
            .map(|name| requirements::from_string(name))
            .collect::<Result<_, _>>()?,
    };
    if wanted.is_empty() {
        println!("Skipping install, no requirements found");
        return Ok(0);
    }
    let not_yet = |what: &str| {
        Failure::error(format!(
            "volant galaxy collection install {what} is not supported yet"
        ))
    };
    if install.signatures.keyring.is_some() || !install.signatures.signatures.is_empty() {
        return Err(not_yet("with signatures"));
    }
    // A `source` is read with the requirements, before a git source is cloned.
    let mut servers = servers(
        &install.common,
        (install.cache.no_cache, install.cache.clear_response_cache),
        config,
        (verbose, install.offline),
        &wanted,
    )?;
    let (wanted, _clones) = install::prepare(
        &wanted,
        ignore_certs(&install.common, config),
        install.no_deps,
    )?;
    // The runtime's own directory, which Volant appends to the search path, is not one the
    // reference would name.
    let runtime = crate::runtime::collections::active_dir();
    let configured: Vec<_> = config
        .collections_path
        .iter()
        .filter(|p| Some(*p) != runtime.as_ref())
        .cloned()
        .collect();
    let path = match &install.collections_path {
        Some(path) => {
            let path = galaxy::resolve(path);
            // Volant searches the runtime's directory, so an install there is picked up.
            if Some(&path) != runtime.as_ref()
                && let Some(warning) = galaxy::collections_path_warning(&path, &configured)
            {
                eprintln!("[WARNING]: {warning}");
            }
            path
        }
        None => configured.first().cloned().unwrap_or_default(),
    };
    let options = install::Options {
        force: install.force,
        force_with_deps: install.force_with_deps,
        ignore_errors: install.ignore_errors,
        upgrade: install.upgrade,
        no_deps: install.no_deps,
        pre: install.pre,
    };
    install::collections(
        wanted,
        &galaxy::collections_root(&path),
        &mut servers,
        options,
        verbose,
    )
}

/// The configured collections paths, without the runtime's own directory, which Volant appends
/// and the reference would not name.
fn configured_collections(config: &Config) -> Vec<std::path::PathBuf> {
    let runtime = crate::runtime::collections::active_dir();
    config
        .collections_path
        .iter()
        .filter(|p| Some(*p) != runtime.as_ref())
        .cloned()
        .collect()
}

/// Whether a git clone skips the certificate check: `--ignore-certs` or the setting, never a
/// server's `validate_certs`, which is about that server's API alone.
fn ignore_certs(common: &args::Common, config: &Config) -> bool {
    let env = |name: &str| std::env::var(name).ok();
    common.ignore_certs || Settings::new(&config.galaxy, &env).ignore_certs()
}

/// The servers a run asks, from the options, the environment and `ansible.cfg`, and the one the
/// `source` of each of `wanted` names. None under `--offline`.
fn servers(
    common: &args::Common,
    (no_cache, clear_cache): (bool, bool),
    config: &Config,
    (verbose, offline): (u8, bool),
    wanted: &[requirements::Collection],
) -> Result<Servers, Failure> {
    let env = |name: &str| std::env::var(name).ok();
    let settings = Settings::new(&config.galaxy, &env);
    let options = settings::Options {
        server: common.server.as_deref(),
        token: common.token.as_deref(),
        ignore_certs: common.ignore_certs,
        timeout: common.timeout,
    };
    let mut list = settings.servers(&options);
    let shared = list.len();
    let pinned = pins(&mut list, wanted, |name, url| {
        settings.explicit(&options, name, url)
    })?;
    if offline {
        return Ok(Servers::new(Vec::new()));
    }
    let cache_dir = settings.cache_dir();
    let token_path = settings.token_path();
    let files = Files {
        cache_dir: (!no_cache).then_some(cache_dir.as_path()),
        clear_cache,
        token_path: &token_path,
    };
    Ok(Servers {
        list: list
            .iter()
            .map(|s| Server::new(s, &files, verbose))
            .collect(),
        pinned,
        shared,
    })
}

/// The requirements file `-r` names, announced at `-vvv` as the reference does.
fn requirements_of(
    file: &std::path::Path,
    old_format: bool,
    verbose: u8,
) -> Result<Requirements, Failure> {
    if verbose >= 3 {
        println!("Reading requirement file at '{}'", file.display());
    }
    requirements::read(file, old_format, verbose)
}

/// A subcommand that needs a Galaxy account or server-side data, which stays out of Volant.
fn refused(name: &str) -> Failure {
    Failure::error(format!("volant galaxy {name} is not supported"))
}

#[cfg(test)]
mod tests;
