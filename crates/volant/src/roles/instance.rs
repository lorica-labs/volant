// SPDX-License-Identifier: GPL-3.0-or-later
//! One compiled role instance: its variables and the names it goes by.

use std::path::Path;

/// How a role instance came into the play, in the order ansible-core 2.19.12 lists them in
/// `ansible_play_role_names`, measured: the play's `roles:` entries, then every `import_role` in
/// the order the play was read, then each `include_role` once it ran. A `meta/main.yml`
/// dependency is in `ansible_dependent_role_names` instead.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum RoleKind {
    #[default]
    Entry,
    Import,
    Include,
    Dependency,
}

/// One compiled role instance: the variables its own steps sit on, and the ones it lends to the
/// rest of the play.
#[derive(Debug, Clone, Default)]
pub struct RoleVars {
    pub name: String,
    /// The role's own name and collection, as ansible-core's `Role` holds them (see
    /// [`identity`]): what `role_name`, `ansible_role_name` and `ansible_collection_name` read.
    pub role_name: String,
    pub collection: Option<String>,
    /// How this instance came into the play: which of the play's role lists names it.
    pub kind: RoleKind,
    pub defaults: crate::tags::Tagged,
    pub vars: crate::tags::Tagged,
    /// The role's own parameters over those of the roles whose `meta/main.yml` pulled it in,
    /// outermost first: ansible-core's `Role.get_role_params` along the dependency chain.
    pub params: crate::tags::Tagged,
    /// What a role inherits along its dependency chain, laid between what the play lends and the
    /// role's own values: for the defaults, its dependencies' and then its parents', outermost
    /// first (`Role.get_default_vars`); for the vars, its parents' and then its dependencies'
    /// (`Role.get_vars`). Measured on ansible-core 2.19.12 with the `roles_var_inheritance` and
    /// `var_precedence` targets.
    pub inherited_defaults: crate::tags::Tagged,
    pub inherited_vars: crate::tags::Tagged,
    /// Whether this instance lends `defaults` and `vars` to the rest of the play.
    pub public: bool,
    /// What the coordinator's `roles_run` records once a host has run this instance: `role ...`
    /// for a `roles:` entry or a dependency whose role does not allow duplicates, which a
    /// dependency an include brings in is compared with, and `include ...` for an `import_role`,
    /// which an `include_role` that says `allow_duplicates: false` is compared with.
    pub dedup: Option<String>,
    /// Whether a host that has completed `dedup` leaves this instance out: its role does not
    /// allow duplicates, or the `import_role` that brought it in said `allow_duplicates: false`.
    pub unique: bool,
    /// What the role itself says, set aside when the rest of the play's values were first laid
    /// under it, so that a variable another role publishes later can be laid under it again.
    pub own: Option<Box<OwnVars>>,
    /// What the play and the role entries around it say, for the handlers of a role that a file
    /// it includes, or a role it includes, imports.
    pub keywords: Option<std::sync::Arc<crate::playbook::PlayTask>>,
}

impl RoleVars {
    /// `ansible_role_name`: the name with its collection in front, `Role.get_name()`.
    pub fn full_name(&self) -> String {
        match &self.collection {
            Some(collection) => format!("{collection}.{}", self.role_name),
            None => self.role_name.clone(),
        }
    }
}

/// A role's own name and its collection, from the directory it was found in and the name it was
/// asked for by, as ansible-core's `RoleDefinition` works them out: a role found under
/// `ansible_collections/<namespace>/<collection>/roles/<role>` is `<role>` of
/// `<namespace>.<collection>`, one named by a path is the last part of that path, and any other
/// is the name as written (`geerlingguy.postgresql`).
pub fn identity(path: &Path, asked: &str) -> (String, Option<String>) {
    let parts: Vec<&str> = path
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    if let [
        ..,
        "ansible_collections",
        namespace,
        collection,
        "roles",
        role,
    ] = parts[..]
    {
        return (role.to_string(), Some(format!("{namespace}.{collection}")));
    }
    let name = if asked.contains(['/', std::path::MAIN_SEPARATOR]) {
        Path::new(asked)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(asked)
    } else {
        asked
    };
    (name.to_string(), None)
}

/// The `defaults` and `vars` a role directory holds, before anything was laid under them.
#[derive(Debug, Clone, Default)]
pub struct OwnVars {
    pub defaults: crate::tags::Tagged,
    pub vars: crate::tags::Tagged,
    /// What the other roles of the same statement lend: its dependencies, which see each other
    /// and the role that asked for them whether or not the statement is public.
    pub group_defaults: crate::tags::Tagged,
    pub group_vars: crate::tags::Tagged,
}
