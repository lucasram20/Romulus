//! The platform credential vault.

use std::collections::BTreeSet;

use keyring::Entry;

use super::{
    MAX_SECRET_NAME_LENGTH, SecretStore, SecretValue, crypto_failure, validate_secret_name,
};
use crate::error::RuntimeResult;

/// The service name every Romulus credential registers under.
pub const KEYRING_SERVICE: &str = "com.lucasram20.romulus";

/// Keyring entry name holding the list of stored names.
///
/// The platform vault has no enumeration API, so the store keeps its own index beside the
/// secrets. The index holds names only; a stale entry costs one failed read, never a leaked value.
const INDEX_ENTRY: &str = "__romulus_secret_index_v1";

/// The OS keyring, through the `keyring` crate.
#[derive(Debug, Clone, Copy, Default)]
pub struct OsKeyringStore;

impl OsKeyringStore {
    /// A store over the platform credential vault.
    pub fn new() -> Self {
        Self
    }

    fn entry(name: &str) -> RuntimeResult<Entry> {
        validate_secret_name(name)?;
        Entry::new(KEYRING_SERVICE, name)
            .map_err(|error| crypto_failure("open keyring entry", error))
    }

    /// Reads the name index, treating an absent index as empty.
    fn read_index(&self) -> RuntimeResult<BTreeSet<String>> {
        match Entry::new(KEYRING_SERVICE, INDEX_ENTRY) {
            Ok(entry) => match entry.get_password() {
                Ok(raw) => Ok(raw
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty() && line.len() <= MAX_SECRET_NAME_LENGTH)
                    .map(str::to_owned)
                    .collect()),
                Err(keyring::Error::NoEntry) => Ok(BTreeSet::new()),
                Err(error) => Err(crypto_failure("read keyring index", error)),
            },
            Err(error) => Err(crypto_failure("open keyring index", error)),
        }
    }

    fn write_index(&self, index: &BTreeSet<String>) -> RuntimeResult<()> {
        let entry = Entry::new(KEYRING_SERVICE, INDEX_ENTRY)
            .map_err(|error| crypto_failure("open keyring index", error))?;
        let joined = index.iter().cloned().collect::<Vec<_>>().join("\n");
        entry
            .set_password(&joined)
            .map_err(|error| crypto_failure("write keyring index", error))
    }

    /// Adds or removes one name in the index. A failure only costs a listing entry, so the stored
    /// secret still succeeds; the warning names the entry, never its value.
    fn update_index(&self, name: &str, present: bool) {
        let mut index = match self.read_index() {
            Ok(index) => index,
            Err(error) => {
                tracing::warn!(%error, "could not read the keyring name index");
                return;
            }
        };
        let changed = if present {
            index.insert(name.to_owned())
        } else {
            index.remove(name)
        };
        if changed && let Err(error) = self.write_index(&index) {
            tracing::warn!(%error, "could not update the keyring name index");
        }
    }
}

impl SecretStore for OsKeyringStore {
    fn get(&self, name: &str) -> RuntimeResult<Option<SecretValue>> {
        match Self::entry(name)?.get_password() {
            Ok(value) => Ok(Some(SecretValue::new(value))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(crypto_failure("read keyring secret", error)),
        }
    }

    fn set(&self, name: &str, value: &SecretValue) -> RuntimeResult<()> {
        Self::entry(name)?
            .set_password(value.expose())
            .map_err(|error| crypto_failure("write keyring secret", error))?;
        self.update_index(name, true);
        Ok(())
    }

    fn delete(&self, name: &str) -> RuntimeResult<()> {
        match Self::entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => {}
            Err(error) => return Err(crypto_failure("delete keyring secret", error)),
        }
        self.update_index(name, false);
        Ok(())
    }

    fn list_keys(&self) -> RuntimeResult<Vec<String>> {
        Ok(self
            .read_index()?
            .into_iter()
            .filter(|name| validate_secret_name(name).is_ok())
            .collect())
    }
}
