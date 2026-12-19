// SPDX-License-Identifier: GPL-3.0-or-later
//! Ansible Vault: the 1.1 and 1.2 formats of ansible-core 2.19.12, read and written, and the
//! secrets a run is given for them. A secret lives in memory only: it is never logged, never
//! passed to a child process and never sent to an agent.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use crate::playbook::Origin;
use std::sync::{Arc, LazyLock, Mutex, RwLock};

mod format;
mod load;
mod policy;

pub use format::{decrypt, encrypt, encrypt_with_salt, label_of};
pub use load::{Request, absolute, load, load_labelled, normalize};
pub(crate) use load::{exit_number, is_executable};

const HEADER: &[u8] = b"$ANSIBLE_VAULT";

/// What went wrong with vault data, in the reference's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultError(pub String);

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for VaultError {}

/// The passwords of a run, each with its label. Every one is tried on every piece of data,
/// whatever its label, unless `vault_id_match` is set.
#[derive(Default, Clone)]
pub struct Secrets(Vec<(String, Vec<u8>)>);

impl Secrets {
    /// Passwords given no label: they take `vault_identity`.
    #[cfg(test)]
    pub fn new(passwords: Vec<Vec<u8>>) -> Self {
        let identity = &policy::policy().identity;
        Self(
            passwords
                .into_iter()
                .map(|p| (identity.clone(), p))
                .collect(),
        )
    }

    pub fn labelled(secrets: Vec<(String, Vec<u8>)>) -> Self {
        Self(secrets)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The first secret, the one the `vault` filter and `encrypt` use when none is named.
    #[cfg(test)]
    pub fn first(&self) -> Option<&[u8]> {
        self.0.first().map(|(_, secret)| secret.as_slice())
    }
}

impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Secrets({} redacted)", self.0.len())
    }
}

type RunSecrets = RwLock<Option<Arc<Secrets>>>;

#[cfg(not(test))]
fn run_slot() -> &'static RunSecrets {
    static RUN_SECRETS: RunSecrets = RwLock::new(None);
    &RUN_SECRETS
}

/// Each test thread has its own secrets, so that one test's vault password is not another's.
#[cfg(test)]
fn run_slot() -> &'static RunSecrets {
    thread_local!(static SLOT: &'static RunSecrets = Box::leak(Box::default()));
    SLOT.with(|slot| *slot)
}

/// Makes the secrets of this run readable by the templating and file loading. A later call
/// replaces the earlier set.
pub fn install(secrets: Secrets) {
    *run_slot().write().expect("secrets lock") = Some(Arc::new(secrets));
    REVEALED.lock().expect("revealed lock").clear();
}

type Revealed = HashMap<String, Result<String, String>>;

/// What each `!vault` value of the run decrypted to, so a value read by every task of every host
/// pays for its key derivation once. Held in memory only, like the secrets.
static REVEALED: LazyLock<Mutex<Revealed>> = LazyLock::new(Mutex::default);

/// The text of one vaulted value under the run's secrets, or the reference's reason it cannot be
/// read.
pub fn reveal(ciphertext: &str) -> Result<String, String> {
    if let Some(done) = REVEALED.lock().expect("revealed lock").get(ciphertext) {
        return done.clone();
    }
    let done = decrypt(ciphertext.as_bytes(), &run_secrets())
        .map_err(|e| e.0)
        .and_then(|plain| {
            String::from_utf8(plain).map_err(|_| "the decrypted value is not valid UTF-8".into())
        });
    // Masked in everything the run displays from here on: `VaultedValue._decrypt`.
    if let Ok(plain) = &done {
        crate::secrets::register(plain);
    }
    REVEALED
        .lock()
        .expect("revealed lock")
        .insert(ciphertext.to_string(), done.clone());
    done
}

/// The secrets of this run; empty when none were given.
pub fn run_secrets() -> Arc<Secrets> {
    run_slot()
        .read()
        .expect("secrets lock")
        .clone()
        .unwrap_or_default()
}

/// The reason as a sentence of the reference's: its `AnsibleError`s end in a period, the format
/// errors it raises from the cipher do not.
pub fn sentence(reason: &str) -> String {
    if reason.starts_with("Vault format") || reason.starts_with("Vault vaulttext format") {
        reason.to_string()
    } else {
        format!("{}.", reason.trim_end_matches('.'))
    }
}

/// How the reference opens the failure of a vaulted value it cannot read.
pub const UNDECRYPTABLE: &str = "Attempt to use undecryptable variable: ";

/// Where each `!vault` value of the files this run loaded is written, by its ciphertext.
static WRITTEN_AT: LazyLock<Mutex<HashMap<String, Origin>>> = LazyLock::new(Mutex::default);

/// Where each undecryptable-value failure came from, by its message, since the last
/// [`begin_failures`]. Two values that fail with one message in one render keep the first: a
/// render stops at the first value that fails.
static FAILED_AT: LazyLock<Mutex<HashMap<String, Origin>>> = LazyLock::new(Mutex::default);

pub fn note_origin(ciphertext: &str, origin: Origin) {
    WRITTEN_AT
        .lock()
        .expect("origins lock")
        .insert(ciphertext.to_string(), origin);
}

/// The message of a vaulted value that cannot be read, remembering where that value is written
/// so [`failure_origin`] can say.
pub fn undecryptable(ciphertext: &str, reason: &str) -> String {
    let message = format!("{UNDECRYPTABLE}{}", sentence(reason));
    if let Some(origin) = WRITTEN_AT.lock().expect("origins lock").get(ciphertext) {
        FAILED_AT
            .lock()
            .expect("origins lock")
            .entry(message.clone())
            .or_insert_with(|| origin.clone());
    }
    message
}

/// Remembers that the failure `message` words is about the value written at `origin`, or at the
/// place of the `!vault` of `ciphertext` when `origin` is `None`.
pub fn fail_at(message: &str, origin: Option<Origin>, ciphertext: Option<&str>) {
    let origin = origin.or_else(|| {
        let written = WRITTEN_AT.lock().expect("origins lock");
        ciphertext.and_then(|c| written.get(c).cloned())
    });
    if let Some(origin) = origin {
        FAILED_AT
            .lock()
            .expect("origins lock")
            .entry(message.to_string())
            .or_insert(origin);
    }
}

/// Forgets the failures recorded so far: what fails next is what the render about to start
/// reads. Measured on ansible-core 2.19.12, a task reading two values that fail with one message
/// points at the value it read first.
pub fn begin_failures() {
    FAILED_AT.lock().expect("origins lock").clear();
}

/// The failure of the first `!vault` value still wrapped inside `value`: a list or mapping keeps
/// a member that failed to render as written, and a whole value that is printed reads them all.
pub fn unread(value: &crate::value::Value) -> Option<String> {
    match value {
        crate::value::Value::String(s) => {
            let ciphertext = crate::yaml::vault_text(s)?;
            reveal(&ciphertext)
                .err()
                .map(|reason| undecryptable(&ciphertext, &reason))
        }
        crate::value::Value::Array(items) => items.iter().find_map(unread),
        crate::value::Value::Object(map) => map.values().find_map(unread),
        _ => None,
    }
}

/// Where the value whose failure `message` words is written.
pub fn failure_origin(message: &str) -> Option<Origin> {
    FAILED_AT
        .lock()
        .expect("origins lock")
        .get(message)
        .cloned()
}

/// A YAML file, decrypted first when it is vaulted: every file the reference reads through its
/// loader. Every value of a vaulted one is registered as a secret, as the loader does with
/// `sensitive_source_data`; a text that does not parse is left to the caller to report.
pub fn read_to_string(path: &Path) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    let encrypted = is_encrypted(&bytes);
    let bytes = if encrypted {
        decrypt(&bytes, &run_secrets()).map_err(|e| std::io::Error::other(sentence(&e.0)))?
    } else {
        bytes
    };
    let text = String::from_utf8(bytes).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "stream did not contain valid UTF-8",
        )
    })?;
    if encrypted && let Ok(docs) = crate::yaml::load(&text, &path.display().to_string()) {
        for doc in &docs {
            if let Ok(value) = crate::yaml::to_json(doc) {
                crate::secrets::register_scalars(&value);
            }
        }
    }
    Ok(text)
}

/// Whether `data` starts like vault data.
pub fn is_encrypted(data: &[u8]) -> bool {
    data.starts_with(HEADER)
}

#[cfg(test)]
mod tests;
