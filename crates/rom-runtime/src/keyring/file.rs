//! A `0600` secret directory for hosts without a keyring daemon.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use super::{SecretStore, SecretValue, crypto_failure, validate_secret_name};
use crate::error::{RuntimeError, RuntimeResult};

/// Suffix every secret file carries, so the directory can hold other state.
const SECRET_FILE_SUFFIX: &str = ".secret";

/// Secrets stored as one file per name in an explicit directory.
///
/// This store never invents a location: a caller that needs it names the directory, which keeps a
/// headless server's secrets inside its own state directory instead of the developer's home. On
/// Unix each file is created `0600` and its directory `0700`; elsewhere the platform ACL applies.
#[derive(Debug, Clone)]
pub struct FileBackedKeyringStore {
    directory: PathBuf,
}

impl FileBackedKeyringStore {
    /// Opens (creating when missing) the secret directory at `directory`.
    pub fn open(directory: impl Into<PathBuf>) -> RuntimeResult<Self> {
        let directory = directory.into();
        if directory.as_os_str().is_empty() {
            return Err(RuntimeError::InvalidInput(
                "a file-backed keyring needs a directory".to_owned(),
            ));
        }
        std::fs::create_dir_all(&directory)?;
        restrict_directory(&directory)?;
        Ok(Self { directory })
    }

    /// The directory this store owns.
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    fn path_for(&self, name: &str) -> RuntimeResult<PathBuf> {
        validate_secret_name(name)?;
        let encoded = encode_secret_filename(name);
        Ok(self
            .directory
            .join(format!("{encoded}{SECRET_FILE_SUFFIX}")))
    }
}

impl SecretStore for FileBackedKeyringStore {
    fn get(&self, name: &str) -> RuntimeResult<Option<SecretValue>> {
        let path = self.path_for(name)?;
        match std::fs::read_to_string(&path) {
            Ok(value) => Ok(Some(SecretValue::new(value))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(crypto_failure(
                "read file-backed secret",
                format!("{}: {error}", path.display()),
            )),
        }
    }

    fn set(&self, name: &str, value: &SecretValue) -> RuntimeResult<()> {
        let path = self.path_for(name)?;
        let encoded = encode_secret_filename(name);
        let temporary = self
            .directory
            .join(format!(".{encoded}.{}.tmp", uuid::Uuid::new_v4()));
        let write = (|| -> std::io::Result<()> {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                options.mode(0o600);
            }
            let mut file = options.open(&temporary)?;
            file.write_all(value.expose().as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();
        let write = write
            .and_then(|()| restrict_file(&temporary))
            .and_then(|()| std::fs::rename(&temporary, &path));
        if let Err(error) = write {
            // Best effort: a leftover temp file is harmless, a truncated secret is not.
            let _ = std::fs::remove_file(temporary);
            return Err(crypto_failure(
                "write file-backed secret",
                format!("{}: {error}", path.display()),
            ));
        }
        Ok(())
    }

    fn delete(&self, name: &str) -> RuntimeResult<()> {
        let path = self.path_for(name)?;
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(crypto_failure(
                "delete file-backed secret",
                format!("{}: {error}", path.display()),
            )),
        }
    }

    fn list_keys(&self) -> RuntimeResult<Vec<String>> {
        let entries = std::fs::read_dir(&self.directory).map_err(|error| {
            crypto_failure(
                "list file-backed secrets",
                format!("{}: {error}", self.directory.display()),
            )
        })?;
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| crypto_failure("list file-backed secrets", error))?;
            let file_type = entry
                .file_type()
                .map_err(|error| crypto_failure("list file-backed secrets", error))?;
            if !file_type.is_file() {
                continue;
            }
            let file_name = entry.file_name();
            let Some(file_name) = file_name.to_str() else {
                continue;
            };
            let Some(encoded_name) = file_name.strip_suffix(SECRET_FILE_SUFFIX) else {
                continue;
            };
            let name = decode_secret_filename(encoded_name);
            if validate_secret_name(&name).is_ok() {
                names.push(name);
            }
        }
        names.sort();
        Ok(names)
    }
}

#[cfg(unix)]
fn restrict_directory(directory: &Path) -> RuntimeResult<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700)).map_err(|error| {
        crypto_failure(
            "restrict keyring directory",
            format!("{}: {error}", directory.display()),
        )
    })
}

#[cfg(not(unix))]
fn restrict_directory(_directory: &Path) -> RuntimeResult<()> {
    Ok(())
}

#[cfg(unix)]
fn restrict_file(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn restrict_file(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Encodes `:` so secret names that contain colons remain legal filenames on Windows NTFS.
/// `%` is disallowed by `validate_secret_name`, making this mapping unambiguous and lossless.
fn encode_secret_filename(name: &str) -> String {
    name.replace(':', "%3A")
}

fn decode_secret_filename(encoded: &str) -> String {
    encoded.replace("%3A", ":")
}
