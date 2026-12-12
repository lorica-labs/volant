// SPDX-License-Identifier: GPL-3.0-or-later
//! The three vault settings that change which secret opens what, and how a file is written.

use std::sync::LazyLock;

pub(super) struct Policy {
    /// `vault_id_match`: only the secret labelled like the data is tried.
    pub(super) id_match: bool,
    /// `vault_identity`: the label of a secret given none, and of a header that names none.
    pub(super) identity: String,
    /// `vault_encrypt_salt`: the salt every encryption takes, in place of a random one.
    pub(super) salt: Option<String>,
}

impl Policy {
    /// `setting` reads an environment variable, else a `[defaults]` key.
    pub(super) fn read(setting: impl Fn(&str, &str) -> Option<String>) -> Self {
        Self {
            // The reference gives this one no type, so any text but an empty one turns it on,
            // `0` and `False` included (measured).
            id_match: setting("ANSIBLE_VAULT_ID_MATCH", "vault_id_match")
                .is_some_and(|v| !v.is_empty()),
            identity: setting("ANSIBLE_VAULT_IDENTITY", "vault_identity")
                .unwrap_or_else(|| "default".into()),
            salt: setting("ANSIBLE_VAULT_ENCRYPT_SALT", "vault_encrypt_salt")
                .filter(|v| !v.is_empty()),
        }
    }
}

/// The settings of this process, read once. A variable that is set wins even when empty.
pub(super) fn policy() -> &'static Policy {
    static POLICY: LazyLock<Policy> = LazyLock::new(|| {
        Policy::read(|env, key| {
            std::env::var(env)
                .ok()
                .or_else(|| crate::config::defaults_value(key))
        })
    });
    &POLICY
}
