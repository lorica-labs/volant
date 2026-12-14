// SPDX-License-Identifier: GPL-3.0-or-later
//! The filters that make or read secrets, as ansible-core 2.22.1 has them: `register_secret` and
//! `mask_secrets` (`plugins/filter/core.py`), `vault` and `unvault` (`plugins/filter/encryption.py`),
//! which register what they are given and what they decrypt.

use minijinja::value::{Kwargs, ValueKind};
use minijinja::{Environment, State, Value};

use super::{add_filter, invalid, truthy_value, undecrypted, vaulted};

/// What a `register_secret` refuses, as the reference words it.
const NOT_TEXT: &str = "Secret must be a string";
const BLANK: &str = "Secret must not be empty after trimming whitespace";

pub(super) fn register(env: &mut Environment<'static>) {
    // `register_secret(secret, validation_action='error')`: the value, unchanged, masked in
    // everything the run displays from here on. A value that is not text, or blank once stripped,
    // fails, warns or is let through, as `validation_action` says.
    add_filter(env, "register_secret", |secret: Value, kwargs: Kwargs| {
        let action: Option<String> = kwargs.get("validation_action")?;
        kwargs.assert_all_used()?;
        let problem = match secret.as_str() {
            None => Some(NOT_TEXT),
            Some(text) if text.trim_matches([' ', '\t', '\r', '\n']).is_empty() => Some(BLANK),
            Some(text) => {
                crate::secrets::register(text);
                None
            }
        };
        match (problem, action.as_deref().unwrap_or("error")) {
            (Some(why), "error") => return Err(invalid(why)),
            (Some(why), "warn") => crate::render::warn_once(&format!("[WARNING]: {why}\n")),
            _ => {}
        }
        Ok(secret)
    });
    // `mask_secrets(value, mask_placeholder='$REDACTED$')`. Something other than text cannot be
    // searched: it fails once a secret is registered, and comes back as it is before.
    add_filter(env, "mask_secrets", |value: Value, kwargs: Kwargs| {
        let placeholder: Option<String> = kwargs.get("mask_placeholder")?;
        kwargs.assert_all_used()?;
        let placeholder = placeholder
            .as_deref()
            .unwrap_or(crate::secrets::PLACEHOLDER);
        match value.as_str() {
            Some(text) => Ok(Value::from(
                crate::secrets::mask_with(text, placeholder).into_owned(),
            )),
            None if crate::secrets::any() && value.is_true() => {
                Err(invalid("secret masking failed"))
            }
            None => Ok(value),
        }
    });
    vault_filters(env);
}

/// `vault(data, secret, salt=None, vault_id='filter_default', wrap_object=False)` and
/// `unvault(vault, secret, vault_id='filter_default')`.
fn vault_filters(env: &mut Environment<'static>) {
    add_filter(
        env,
        "vault",
        |state: &State, data: Value, secret: String, kwargs: Kwargs| {
            // Measured on ansible-core 2.19.12: only a string is vaulted, `1 | vault('pw')` fails.
            // Both are masked from here on, before the data is checked: `do_vault`.
            crate::secrets::register(&secret);
            if let Some(text) = data.as_str() {
                crate::secrets::register(text);
            } else if data.kind() == ValueKind::Number {
                crate::secrets::register(&data.to_string());
            }
            let Some(data) = data.as_str().map(str::to_owned) else {
                let class = match super::super::pymethods::type_of(&data) {
                    "list" => {
                        "ansible._internal._templating._lazy_containers._AnsibleLazyTemplateList"
                    }
                    "dict" => {
                        "ansible._internal._templating._lazy_containers._AnsibleLazyTemplateDict"
                    }
                    other => other,
                };
                return Err(invalid(format!(
                    "Can only vault strings, instead we got <class '{class}'>."
                )));
            };
            let id: Option<String> = kwargs.get("vault_id")?;
            let id = id.unwrap_or_else(|| "filter_default".into());
            // A salt is read as its text, as Python's `to_bytes` reads it: `salt=7` salts with
            // `b'7'`.
            let salt = kwargs
                .get::<Option<Value>>("salt")?
                .filter(|v| !v.is_none())
                .map(|v| v.to_string());
            if salt.as_deref() == Some("") {
                return Err(invalid("Empty or invalid salt passed"));
            }
            let wrap = truthy_value(kwargs.get::<Option<Value>>("wrap_object")?);
            kwargs.assert_all_used()?;
            let ciphertext = match salt {
                Some(salt) => crate::vault::encrypt_with_salt(
                    data.as_bytes(),
                    secret.as_bytes(),
                    Some(&id),
                    salt.as_bytes(),
                ),
                None => crate::vault::encrypt(data.as_bytes(), secret.as_bytes(), Some(&id))
                    .map_err(|_| invalid("Unable to encrypt."))?,
            };
            // `wrap_object=True` returns the vaulted value, plain text otherwise.
            Ok(if wrap {
                vaulted(state, ciphertext.clone(), &ciphertext)
            } else {
                Value::from(ciphertext)
            })
        },
    );
    add_filter(
        env,
        "unvault",
        |state: &State, value: Value, secret: String, kwargs: Kwargs| {
            let id: Option<String> = kwargs.get("vault_id")?;
            kwargs.assert_all_used()?;
            crate::secrets::register(&secret);
            // A `!vault` the run cannot open is opened here with this secret, as the reference
            // opens an `EncryptedString`.
            let taken = super::super::context::take_vault(&value);
            let vault = taken.clone().unwrap_or_else(|| value.to_string());
            // What comes out is masked from here on, plain text as well: `do_unvault`.
            if !crate::vault::is_encrypted(vault.as_bytes()) {
                crate::secrets::register(&vault);
                return Ok(vault);
            }
            let id = id.unwrap_or_else(|| "filter_default".into());
            let secrets = crate::vault::Secrets::labelled(vec![(id, secret.into_bytes())]);
            crate::vault::decrypt(vault.as_bytes(), &secrets)
                .map_err(|e| undecrypted(state, &value, taken.as_deref(), &e.0))
                .map(|plain| {
                    let plain = String::from_utf8_lossy(&plain).into_owned();
                    crate::secrets::register(&plain);
                    plain
                })
        },
    );
}
