//! The optional reusable development credential.
//!
//! A web development server can accept one fixed token across worktrees and ports on a hostname, so
//! a browser reload keeps working while the server restarts. It is administrative, and it is
//! ignored outside development: desktop and production servers resolve it to nothing at all.
//!
//! The token itself is never stored. Its SHA-256 hash names the session, so the database holds a
//! value that cannot be spent, and normal credentials always win: a rejected normal credential is
//! an error, never a reason to try this one.

use std::fmt;

use subtle::ConstantTimeEq;

use crate::error::RuntimeResult;

use super::{ScopeSet, all_grantable_scopes, parse_iso8601, session_methods, sha256};

/// Environment variable a development server may read the token from.
pub const DEV_AUTH_TOKEN_ENV: &str = "T3CODE_DEV_AUTH_TOKEN";

/// Prefix of the session the token resolves to.
pub const REUSABLE_DEV_SESSION_PREFIX: &str = "dev-auth-";

/// Expiry recorded for a configured token that has no ordinary session lifetime.
///
/// The schema requires an expiry, and a development session is meant to outlive every reload.
pub const REUSABLE_DEV_SESSION_EXPIRES_AT: &str = "9999-12-31T23:59:59.999Z";

/// Which kind of server is starting, which decides whether a dev token may be honored at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ServerMode {
    /// The Tauri desktop sidecar: never honors a dev token.
    Desktop,
    /// A packaged or production web server: never honors a dev token.
    Production,
    /// A browser-facing development server, which honors one when it also has a dev URL.
    Web,
}

impl ServerMode {
    /// Whether this mode may honor the reusable credential.
    pub const fn allows_dev_auth(self) -> bool {
        matches!(self, Self::Web)
    }
}

/// A resolved development credential, holding only the hash of the token it stands for.
#[derive(Clone, PartialEq, Eq)]
pub struct ReusableDevCredential {
    token_hash: String,
    session_id: String,
    cookie_name: String,
}

impl ReusableDevCredential {
    /// Resolves the credential a server started with `mode`, `dev_url`, and `token` would honor.
    ///
    /// Returns `None` for every non-development server, for a server without a dev URL, and for an
    /// empty token, which is how a blank environment variable is ignored.
    pub fn from_config(
        mode: ServerMode,
        dev_url: Option<&str>,
        token: Option<&str>,
    ) -> Option<Self> {
        if !mode.allows_dev_auth()
            || dev_url
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .is_none()
        {
            return None;
        }
        let token = token?.trim();
        if token.is_empty() {
            return None;
        }
        let token_hash = hex::encode(sha256(token.as_bytes()));
        Some(Self {
            session_id: format!("{REUSABLE_DEV_SESSION_PREFIX}{token_hash}"),
            cookie_name: format!("t3_dev_session_{token_hash}"),
            token_hash,
        })
    }

    /// The session id the credential resolves to, which embeds the token hash.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// The cookie a browser uses for this credential, kept separate from ordinary sessions.
    pub fn cookie_name(&self) -> &str {
        &self.cookie_name
    }

    /// The stored hash of the token, which is what the database records.
    pub fn token_hash(&self) -> &str {
        &self.token_hash
    }

    /// The session expiry a development session is recorded with.
    pub fn expires_at(&self) -> &'static str {
        REUSABLE_DEV_SESSION_EXPIRES_AT
    }

    /// The same expiry as an instant.
    pub fn expires_at_instant(&self) -> RuntimeResult<chrono::DateTime<chrono::Utc>> {
        parse_iso8601(REUSABLE_DEV_SESSION_EXPIRES_AT, "dev session expiry")
    }

    /// Every grantable scope: this credential is administrative.
    pub fn scopes(&self) -> ScopeSet {
        all_grantable_scopes()
    }

    /// How the session is recorded.
    pub fn method(&self) -> &'static str {
        session_methods::DEV
    }

    /// Compares a presented credential with the configured token in constant time.
    ///
    /// A credential that is not the dev token hashes to something else, so this cannot turn an
    /// invalid normal credential into a development session.
    pub fn matches(&self, presented: &str) -> bool {
        let presented_hash = hex::encode(sha256(presented.as_bytes()));
        presented_hash
            .as_bytes()
            .ct_eq(self.token_hash.as_bytes())
            .into()
    }
}

impl fmt::Debug for ReusableDevCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReusableDevCredential")
            .field("token", &"[REDACTED]")
            .field("session_id", &self.session_id)
            .field("cookie_name", &self.cookie_name)
            .finish()
    }
}
