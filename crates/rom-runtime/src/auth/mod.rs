//! Auth, pairing, DPoP, scopes, and guest shares.
//!
//! The environment issues its own sessions and enforces their capabilities:
//!
//! - [`EnvironmentAuthService`] owns pairing links, session validation, WebSocket tickets, and
//!   per-RPC/HTTP authorization. Pairing is narrowing only, and a raw credential leaves the server
//!   exactly once, in the creation response.
//! - [`dpop`] binds a credential to a client proof key. An invalid proof fails; it never falls back
//!   to bearer auth.
//! - [`oauth`] is MCP's own audience: stateless client registration, PKCE S256, and access-level
//!   tokens whose subject is `mcp-client`. Every non-`/mcp` route rejects that audience.
//! - [`guest`] issues HMAC share tokens that are not sessions at all, so no RPC, WebSocket, or MCP
//!   route can accept one.
//! - [`dev_auth`] is the optional development-only reusable credential, ignored by desktop and
//!   production servers.
//!
//! Cloud identity and relay credentials are a separate trust boundary: a relay token is never an
//! environment login.

pub mod dev_auth;
pub mod dpop;
pub mod guest;
pub mod identity;
pub mod oauth;
pub mod service;

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, SecondsFormat, Utc};
use hmac::{Hmac, Mac};
use rom_protocol::AuthEnvironmentScope;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub use dev_auth::{
    DEV_AUTH_TOKEN_ENV, REUSABLE_DEV_SESSION_EXPIRES_AT, ReusableDevCredential, ServerMode,
};
pub use dpop::{
    DPOP_HEADER_NAME, DPOP_MAX_CLOCK_SKEW_SECONDS, DPOP_TYP, DpopFailure, DpopFailureReason,
    DpopJwk, DpopProofInput, DpopProofVerifier, DpopVerifiedProof, compute_access_token_hash,
    compute_jwk_thumbprint, normalize_htu,
};
pub use guest::{
    GUEST_SHARE_TOKEN_PREFIX, GuestShareClaim, GuestShareState, GuestShareStatus, GuestShareTokens,
    normalize_hostname, validate_guest_hostname,
};
pub use identity::{ENVIRONMENT_ID_FILE, EnvironmentIdentity};
pub use oauth::{
    AccessTokenGrant, ApprovedAuthorization, AuthorizationRequest, ClientMetadata,
    MCP_ACCESS_TOKEN_TTL_SECONDS, MCP_CLIENT_SUBJECT, MCP_OAUTH_SIGNING_SECRET_NAME,
    McpOAuthService, McpOAuthTokenClaims, PEER_LINK_SOFTWARE_ID, RegisteredClient, TokenRequest,
    VerifiedAuthorization, pkce_challenge_s256, verify_pkce_s256,
};
pub use service::{
    AuthRequest, AuthenticatedSession, CreatePairingLink, CredentialKind,
    DEFAULT_PAIRING_TTL_SECONDS, DEFAULT_SESSION_TTL_SECONDS, EnvironmentAuthService,
    ExchangePairingCredential, HttpRoute, IssuedSession, PairingClientMetadata, PairingCredential,
    PairingLinkSummary, SessionSummary, WS_TICKET_TTL_SECONDS, WsTicket, public_session_id,
};

/// Name of the browser session cookie.
pub const SESSION_COOKIE_NAME: &str = "t3_session";

/// Session `method` values this crate writes.
///
/// The value names how a session was created, not which header it arrives in; the value is
/// persisted, so the strings are wire facts.
pub mod session_methods {
    /// A paired client, from a scoped pairing link.
    pub const PAIRING: &str = "pairing";
    /// A session created on this machine.
    pub const LOCAL: &str = "local";
    /// The standalone `rom` CLI.
    pub const CLI: &str = "cli";
    /// The desktop app's own sidecar.
    pub const DESKTOP: &str = "desktop";
    /// A T3 Connect device.
    pub const CONNECT: &str = "connect";
    /// An outside MCP client, through PKCE OAuth.
    pub const MCP_CLIENT: &str = "mcp-client";
    /// The development-only reusable credential.
    pub const DEV: &str = "dev";
}

/// A set of scopes, ordered the way `auth.ts` declares them.
pub type ScopeSet = BTreeSet<AuthEnvironmentScope>;

/// Every scope, including the retired read-only one.
pub fn all_scopes() -> ScopeSet {
    AuthEnvironmentScope::ALL.into_iter().collect()
}

/// Every scope a grant may carry, which excludes `review:write`.
pub fn all_grantable_scopes() -> ScopeSet {
    AuthEnvironmentScope::GRANTABLE.into_iter().collect()
}

/// Reads a stored grant.
///
/// Milestone 1 writes a JSON array. Older or hand-edited rows may hold a comma- or space-separated
/// list, and an unknown scope name is dropped rather than failing the whole credential, matching
/// the token exchange's backward-compatible scope evolution.
pub fn parse_scopes(raw: &str) -> ScopeSet {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ScopeSet::new();
    }
    if trimmed.starts_with('[')
        && let Ok(names) = serde_json::from_str::<Vec<String>>(trimmed)
    {
        return names
            .iter()
            .filter_map(|name| AuthEnvironmentScope::from_str(name).ok())
            .collect();
    }
    trimmed
        .split([',', ' ', '\n', '\t'])
        .filter(|name| !name.is_empty())
        .filter_map(|name| AuthEnvironmentScope::from_str(name).ok())
        .collect()
}

/// Writes a grant the way Milestone 1 stores it: a JSON array of scope names.
pub fn encode_scopes(scopes: &ScopeSet) -> String {
    let names = scopes
        .iter()
        .map(|scope| format!("\"{}\"", scope.as_str()))
        .collect::<Vec<_>>()
        .join(",");
    format!("[{names}]")
}

/// Joins scopes the way an OAuth `scope` field does: space-separated, widest last.
pub fn format_scope_list(scopes: &ScopeSet) -> String {
    scopes
        .iter()
        .map(|scope| scope.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Formats an instant the way every stored timestamp in this crate is written.
pub fn iso8601(instant: DateTime<Utc>) -> String {
    instant.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Reads a stored timestamp, naming the column that held it when it is malformed.
pub fn parse_iso8601(raw: &str, field: &'static str) -> crate::RuntimeResult<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .map(|parsed| parsed.with_timezone(&Utc))
        .map_err(|error| {
            crate::RuntimeError::Internal(format!("could not read {field} as a timestamp: {error}"))
        })
}

/// True when `expires_at` is at or before `now`.
pub fn is_expired(expires_at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    expires_at <= now
}

/// Which trust boundary a credential belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SessionAudience {
    /// A client of this environment; every route accepts it while its scopes allow.
    Environment,
    /// An outside MCP client; only `/mcp` and the read-only relay routes accept it.
    McpClient,
}

impl SessionAudience {
    /// The audience a session `subject` denotes.
    pub fn for_subject(subject: &str) -> Self {
        if subject == MCP_CLIENT_SUBJECT {
            Self::McpClient
        } else {
            Self::Environment
        }
    }

    /// The audience as it appears in diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Environment => "environment",
            Self::McpClient => "mcp-client",
        }
    }
}

/// The key every HMAC in this crate signs with, scoped by caller and never printed.
///
/// Client ids, MCP access tokens, guest share tokens, and the desktop readiness proof all sign with
/// one key derived from a stored secret. `Debug` prints `[REDACTED]`, so an accidental log line
/// cannot hand out the ability to mint credentials.
#[derive(Clone)]
pub struct AuthSigningKey {
    secret: Vec<u8>,
}

impl AuthSigningKey {
    /// Wraps an existing secret.
    pub fn new(secret: impl AsRef<[u8]>) -> Self {
        Self {
            secret: secret.as_ref().to_vec(),
        }
    }

    /// A fresh random key of 32 bytes.
    pub fn random() -> Self {
        Self::new(crate::keyring::random_bytes(32))
    }

    /// Reads `name` from `store`, creating and storing a random key when it is absent.
    ///
    /// This is what a server does on boot: the signing key survives restarts, so tokens minted
    /// before a restart stay valid, and a rotated secret revokes them all at once.
    pub fn from_secret_store(
        store: &dyn crate::keyring::SecretStore,
        name: &str,
        byte_length: usize,
    ) -> crate::RuntimeResult<Self> {
        match store.get(name)? {
            Some(existing) if !existing.is_empty() => {
                // Stored as hex, so a reload restores exactly the bytes the first boot used.
                let material = hex::decode(existing.expose())
                    .unwrap_or_else(|_| existing.expose().as_bytes().to_vec());
                Ok(Self::new(material))
            }
            _ => {
                let generated = Self::new(crate::keyring::random_bytes(byte_length));
                store.set(
                    name,
                    &crate::keyring::SecretValue::new(hex::encode(&generated.secret)),
                )?;
                Ok(generated)
            }
        }
    }

    /// Signs `message` with HMAC-SHA256.
    pub fn sign(&self, message: &[u8]) -> crate::RuntimeResult<Vec<u8>> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret)
            .map_err(|error| crate::RuntimeError::Crypto(format!("hmac key rejected: {error}")))?;
        mac.update(message);
        Ok(mac.finalize().into_bytes().to_vec())
    }

    /// Verifies a signature in constant time.
    pub fn verify(&self, message: &[u8], signature: &[u8]) -> crate::RuntimeResult<bool> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret)
            .map_err(|error| crate::RuntimeError::Crypto(format!("hmac key rejected: {error}")))?;
        mac.update(message);
        Ok(mac.verify_slice(signature).is_ok())
    }

    /// Signs `message`, returning a URL-safe signature.
    pub fn sign_base64url(&self, message: &[u8]) -> crate::RuntimeResult<String> {
        Ok(base64url_encode(self.sign(message)?))
    }

    /// Verifies a URL-safe signature, reporting a malformed one as `false`.
    pub fn verify_base64url(&self, message: &[u8], signature: &str) -> crate::RuntimeResult<bool> {
        let Ok(bytes) = base64url_decode(signature) else {
            return Ok(false);
        };
        self.verify(message, &bytes)
    }
}

impl fmt::Debug for AuthSigningKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

/// SHA-256 of `message`.
pub fn sha256(message: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(message);
    let mut bytes = [0_u8; 32];
    bytes.copy_from_slice(&digest);
    bytes
}

/// URL-safe base64 without padding, as every JOSE-shaped value here uses.
pub fn base64url_encode(bytes: impl AsRef<[u8]>) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes.as_ref())
}

/// Decodes URL-safe base64, accepting padding a client may have added.
pub fn base64url_decode(value: &str) -> Result<Vec<u8>, base64::DecodeError> {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(value)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(value))
}

/// True when any string inside `value` names a secret reference, so a request needs
/// `providers:manage` on top of its method's scope.
pub fn value_requires_providers_manage(value: &Value) -> bool {
    crate::keyring::contains_secret_reference(value)
}
