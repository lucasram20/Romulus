//! `keyring:<name>` and `env:<name>` secret references.
//!
//! A settings field may name a secret instead of holding one: `"keyring:openai-api-key"` reads the
//! OS vault, `"env:OPENAI_API_KEY"` reads the environment. Naming a secret for the server to read
//! is a privilege escalation on its own, so [`contains_secret_reference`] is what
//! [`crate::auth::EnvironmentAuthService::authorize_rpc`] calls to add `providers:manage` to a
//! request that would otherwise only need `settings:write`.

use serde_json::Value;

use super::{SecretStore, SecretValue, validate_secret_name};
use crate::error::{RuntimeError, RuntimeResult};

/// Scheme prefix of a reference into the OS keyring.
pub const KEYRING_SCHEME: &str = "keyring:";

/// Scheme prefix of a reference into the process environment.
pub const ENV_SCHEME: &str = "env:";

/// Where a settings field's secret lives, never the secret itself.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case")]
pub enum SecretReference {
    /// A name in the environment's `SecretStore`.
    Keyring {
        /// Entry name inside the store.
        name: String,
    },
    /// A name in the server process's environment.
    Env {
        /// Environment variable name.
        name: String,
    },
}

impl SecretReference {
    /// Parses `keyring:<name>` or `env:<name>`, rejecting anything else.
    pub fn parse(raw: &str) -> RuntimeResult<Self> {
        let trimmed = raw.trim();
        if let Some(name) = trimmed.strip_prefix(KEYRING_SCHEME) {
            let name = name.trim();
            validate_secret_name(name)?;
            return Ok(Self::Keyring {
                name: name.to_owned(),
            });
        }
        if let Some(name) = trimmed.strip_prefix(ENV_SCHEME) {
            let name = name.trim();
            validate_environment_name(name)?;
            return Ok(Self::Env {
                name: name.to_owned(),
            });
        }
        Err(RuntimeError::InvalidInput(format!(
            "`{trimmed}` is not a secret reference: expected `keyring:<name>` or `env:<name>`"
        )))
    }

    /// The scheme this reference was written with.
    pub fn scheme(&self) -> &'static str {
        match self {
            Self::Keyring { .. } => KEYRING_SCHEME,
            Self::Env { .. } => ENV_SCHEME,
        }
    }

    /// The name the reference points at.
    pub fn name(&self) -> &str {
        match self {
            Self::Keyring { name } | Self::Env { name } => name,
        }
    }

    /// Whether resolving this reference reads the server process's environment.
    pub fn is_environment_variable(&self) -> bool {
        matches!(self, Self::Env { .. })
    }

    /// Resolves the reference, or `None` when nothing is stored under that name.
    pub fn resolve(&self, store: &dyn SecretStore) -> RuntimeResult<Option<SecretValue>> {
        match self {
            Self::Keyring { name } => store.get(name),
            Self::Env { name } => match std::env::var(name) {
                Ok(value) => Ok(Some(SecretValue::new(value))),
                Err(std::env::VarError::NotPresent) => Ok(None),
                Err(std::env::VarError::NotUnicode(_)) => Err(RuntimeError::InvalidInput(format!(
                    "environment variable `{name}` is not valid UTF-8"
                ))),
            },
        }
    }
}

impl std::fmt::Display for SecretReference {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}{}", self.scheme(), self.name())
    }
}

/// Whether `fields` carries the structured Milestone 1 `SecretReference` shape
/// (`{ "provider": "<non-empty>", "reference": "<non-empty>" }`).
fn is_structured_secret_reference(fields: &serde_json::Map<String, Value>) -> bool {
    let has_provider = fields
        .get("provider")
        .and_then(Value::as_str)
        .is_some_and(|value| !value.trim().is_empty());
    let has_reference = fields
        .get("reference")
        .and_then(Value::as_str)
        .is_some_and(|value| !value.trim().is_empty());
    has_provider && has_reference
}

/// Whether any string or structured secret reference inside `value` names a secret for the server
/// to read.
///
/// Walks objects and arrays, so a `keyring:`/`env:` string or structured `{ provider, reference }`
/// object nested in a provider patch or settings patch is still found. Numbers, booleans, and null
/// are never references.
pub fn contains_secret_reference(value: &Value) -> bool {
    match value {
        Value::String(text) => SecretReference::parse(text).is_ok(),
        Value::Array(items) => items.iter().any(contains_secret_reference),
        Value::Object(fields) => {
            is_structured_secret_reference(fields) || fields.values().any(contains_secret_reference)
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

/// The same test as [`contains_secret_reference`], named for the scope it demands.
///
/// `providers:manage` is required on any request that names a secret, whether it is saved in
/// settings or used once, as when a secret request is answered with a reference.
pub fn requires_providers_manage(value: &Value) -> bool {
    contains_secret_reference(value)
}

fn validate_environment_name(name: &str) -> RuntimeResult<()> {
    if name.is_empty() {
        return Err(RuntimeError::InvalidInput(
            "an environment variable reference needs a name".to_owned(),
        ));
    }
    if !name
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || character == '_')
    {
        return Err(RuntimeError::InvalidInput(
            "an environment variable name may hold only ASCII letters, digits and `_`".to_owned(),
        ));
    }
    Ok(())
}
