//! OS keyring, file-backed fallback, and `keyring:`/`env:` secret references.
//!
//! Three stores implement [`SecretStore`]:
//!
//! - [`OsKeyringStore`] is the real thing: the platform credential vault under
//!   [`KEYRING_SERVICE`].
//! - [`MemoryKeyringStore`] is deterministic and in-process, for tests and headless fallback.
//! - [`FileBackedKeyringStore`] is an explicit directory of `0600` files, for a server that must
//!   run without a keyring daemon. It never guesses a location: the caller names the directory.
//!
//! Every read model that carries a secret uses [`SecretValue`], whose `Debug` and `Display` print
//! `[REDACTED]`. Nothing in this module serializes a secret: there is deliberately no `Serialize`
//! implementation to reach for by accident.

mod file;
mod os;
mod reference;

use std::collections::BTreeMap;

pub use file::FileBackedKeyringStore;
pub use os::{KEYRING_SERVICE, OsKeyringStore};
pub use reference::{
    ENV_SCHEME, KEYRING_SCHEME, SecretReference, contains_secret_reference,
    requires_providers_manage,
};

use parking_lot::RwLock;
use subtle::ConstantTimeEq;

use crate::error::{RuntimeError, RuntimeResult};

/// Longest secret name either store accepts, in bytes.
pub const MAX_SECRET_NAME_LENGTH: usize = 255;

/// A secret value that refuses to appear in logs.
///
/// The bytes stay reachable through [`SecretValue::expose`] for the two places that need them (the
/// credential vault and an outgoing `Authorization` header), and nowhere else.
#[derive(Clone)]
pub struct SecretValue {
    value: String,
}

impl SecretValue {
    /// Wraps `value`.
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
        }
    }

    /// The secret bytes, for a caller that is about to hand them to a credential sink.
    pub fn expose(&self) -> &str {
        &self.value
    }

    /// Consumes the wrapper and returns the secret.
    pub fn into_inner(self) -> String {
        self.value
    }

    /// True when the secret holds no bytes at all.
    pub fn is_empty(&self) -> bool {
        self.value.is_empty()
    }

    /// Compares two secrets without letting the comparison time leak the prefix length.
    pub fn matches(&self, candidate: &str) -> bool {
        self.value.as_bytes().ct_eq(candidate.as_bytes()).into()
    }
}

impl PartialEq for SecretValue {
    fn eq(&self, other: &Self) -> bool {
        self.matches(&other.value)
    }
}

impl Eq for SecretValue {}

impl std::fmt::Debug for SecretValue {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

impl std::fmt::Display for SecretValue {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

impl From<String> for SecretValue {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<&str> for SecretValue {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

/// Where a secret lives: the OS keyring, an explicit file directory, or process memory.
///
/// The trait is object-safe on purpose, so a service can hold `Arc<dyn SecretStore>` and tests can
/// swap in [`MemoryKeyringStore`] without touching the service.
pub trait SecretStore: Send + Sync + std::fmt::Debug {
    /// Reads `name`, or `None` when the store holds nothing under it.
    fn get(&self, name: &str) -> RuntimeResult<Option<SecretValue>>;

    /// Stores `value` under `name`, replacing what was there.
    fn set(&self, name: &str, value: &SecretValue) -> RuntimeResult<()>;

    /// Forgets `name`. Deleting an absent secret succeeds: the caller asked for its absence.
    fn delete(&self, name: &str) -> RuntimeResult<()>;

    /// Every name the store holds, sorted.
    fn list_keys(&self) -> RuntimeResult<Vec<String>>;

    /// Stores a plain string, the common case.
    fn set_str(&self, name: &str, value: &str) -> RuntimeResult<()> {
        self.set(name, &SecretValue::new(value))
    }
}

/// Rejects names a store cannot persist safely, so a name is never a path or an empty key.
pub fn validate_secret_name(name: &str) -> RuntimeResult<()> {
    if name.is_empty() {
        return Err(RuntimeError::InvalidInput(
            "a secret name cannot be empty".to_owned(),
        ));
    }
    if name.len() > MAX_SECRET_NAME_LENGTH {
        return Err(RuntimeError::InvalidInput(format!(
            "a secret name cannot be longer than {MAX_SECRET_NAME_LENGTH} bytes"
        )));
    }
    if name == "." || name == ".." || name.contains("..") {
        return Err(RuntimeError::InvalidInput(
            "a secret name cannot contain `..`".to_owned(),
        ));
    }
    if !name.chars().all(|character| {
        character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.' | ':')
    }) {
        return Err(RuntimeError::InvalidInput(
            "a secret name may hold only ASCII letters, digits, `-`, `_`, `.` and `:`".to_owned(),
        ));
    }
    Ok(())
}

/// The deterministic in-memory store: tests, headless fallback, and per-boot scratch secrets.
#[derive(Debug, Default)]
pub struct MemoryKeyringStore {
    values: RwLock<BTreeMap<String, SecretValue>>,
}

impl MemoryKeyringStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// How many secrets the store holds.
    pub fn len(&self) -> usize {
        self.values.read().len()
    }

    /// True when the store holds nothing.
    pub fn is_empty(&self) -> bool {
        self.values.read().is_empty()
    }
}

impl SecretStore for MemoryKeyringStore {
    fn get(&self, name: &str) -> RuntimeResult<Option<SecretValue>> {
        validate_secret_name(name)?;
        Ok(self.values.read().get(name).cloned())
    }

    fn set(&self, name: &str, value: &SecretValue) -> RuntimeResult<()> {
        validate_secret_name(name)?;
        self.values.write().insert(name.to_owned(), value.clone());
        Ok(())
    }

    fn delete(&self, name: &str) -> RuntimeResult<()> {
        validate_secret_name(name)?;
        self.values.write().remove(name);
        Ok(())
    }

    fn list_keys(&self) -> RuntimeResult<Vec<String>> {
        Ok(self.values.read().keys().cloned().collect())
    }
}

/// Random bytes from the platform UUID generator, used for credentials and signing keys.
///
/// A v4 UUID carries 122 random bits, so the loop below draws the requested length from a source
/// this crate already depends on, and never from time or a seeded generator.
pub(crate) fn random_bytes(length: usize) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(length + 16);
    while bytes.len() < length {
        bytes.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    }
    bytes.truncate(length);
    bytes
}

/// A URL-safe random token of `byte_length` random bytes.
pub(crate) fn random_token(byte_length: usize) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random_bytes(byte_length))
}

/// Lowercase hex of `byte_length` random bytes.
pub(crate) fn random_hex(byte_length: usize) -> String {
    hex::encode(random_bytes(byte_length))
}

/// Wraps a backend failure as [`RuntimeError::Crypto`], naming the operation and never a secret.
pub(crate) fn crypto_failure(operation: &str, detail: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::Crypto(format!("{operation}: {detail}"))
}
