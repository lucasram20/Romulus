//! Guest shares: HMAC tokens bound to one share, never sessions.
//!
//! A guest link is not a login. Its token is signed claims naming the thread, the share, and the
//! share's generation, and it is never written to `auth_sessions`, so no RPC, WebSocket, or MCP
//! route can accept one: those routes resolve a credential through the session table, and this
//! token is not there.
//!
//! Closing, replacing, or archiving the share invalidates every token for it at once, because the
//! verifier reads the live share state rather than trusting the token. Guest routes also require the
//! configured hostname to still be served, so a spoofed `Host` header alone never admits a guest.

use serde::{Deserialize, Serialize};

use crate::error::{RuntimeError, RuntimeResult};
use crate::keyring::SecretValue;

use super::{AuthSigningKey, is_expired};

/// Version prefix of every guest token.
pub const GUEST_SHARE_TOKEN_PREFIX: &str = "v1";

/// Domain separation, so a guest token can never be replayed as an MCP or desktop MAC.
const TOKEN_DOMAIN: &str = "guest-share:";

/// How long a guest token lives by default, in seconds.
pub const DEFAULT_GUEST_TOKEN_TTL_SECONDS: i64 = 24 * 60 * 60;

/// What a guest token is bound to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestShareClaim {
    /// The thread the share shows.
    pub thread_id: String,
    /// The share's id.
    pub share_id: String,
    /// The share's generation; a replaced share has a new one.
    pub generation: u64,
    /// The hostname the share is served on.
    pub hostname: String,
}

/// What a share currently is, as the thread projection records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GuestShareStatus {
    /// The share is open and its tokens work.
    Active,
    /// The person closed the share.
    Closed,
    /// The share was replaced by a new one, so its tokens are spent.
    Replaced,
    /// The thread was archived.
    Archived,
}

impl GuestShareStatus {
    /// Whether tokens for this share still work.
    pub const fn grants_access(self) -> bool {
        matches!(self, Self::Active)
    }

    /// The status as it appears in diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Closed => "closed",
            Self::Replaced => "replaced",
            Self::Archived => "archived",
        }
    }
}

/// The live facts a guest token is checked against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestShareState {
    /// The share's id.
    pub share_id: String,
    /// The thread the share shows.
    pub thread_id: String,
    /// The share's generation.
    pub generation: u64,
    /// The hostname the share is served on.
    pub hostname: String,
    /// Whether the share is still open.
    pub status: GuestShareStatus,
}

impl GuestShareState {
    /// An active share on `hostname`.
    pub fn active(
        thread_id: impl Into<String>,
        share_id: impl Into<String>,
        generation: u64,
        hostname: impl Into<String>,
    ) -> Self {
        Self {
            share_id: share_id.into(),
            thread_id: thread_id.into(),
            generation,
            hostname: hostname.into(),
            status: GuestShareStatus::Active,
        }
    }

    /// Closes, replaces, or archives the share, which revokes every token for it.
    #[must_use]
    pub fn with_status(mut self, status: GuestShareStatus) -> Self {
        self.status = status;
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GuestTokenClaims {
    /// Thread id.
    t: String,
    /// Share id.
    s: String,
    /// Share generation.
    g: u64,
    /// Hostname.
    h: String,
    /// Issued at, in Unix seconds.
    i: i64,
    /// Expires at, in Unix seconds.
    x: i64,
}

/// Issues and verifies guest share tokens.
#[derive(Debug, Clone)]
pub struct GuestShareTokens {
    signing: AuthSigningKey,
    ttl_seconds: i64,
}

impl GuestShareTokens {
    /// A signer with the default token lifetime.
    pub fn new(signing: AuthSigningKey) -> Self {
        Self {
            signing,
            ttl_seconds: DEFAULT_GUEST_TOKEN_TTL_SECONDS,
        }
    }

    /// Replaces the token lifetime.
    #[must_use]
    pub fn with_ttl_seconds(mut self, ttl_seconds: i64) -> Self {
        self.ttl_seconds = ttl_seconds;
        self
    }

    /// The lifetime new tokens get, in seconds.
    pub fn ttl_seconds(&self) -> i64 {
        self.ttl_seconds
    }

    /// Mints a token for `claim`.
    pub fn issue(
        &self,
        claim: &GuestShareClaim,
        now: chrono::DateTime<chrono::Utc>,
    ) -> RuntimeResult<SecretValue> {
        if claim.thread_id.trim().is_empty() || claim.share_id.trim().is_empty() {
            return Err(RuntimeError::InvalidInput(
                "a guest share token needs a thread and a share".to_owned(),
            ));
        }
        let hostname = normalize_hostname(&claim.hostname);
        if hostname.is_empty() {
            return Err(RuntimeError::InvalidInput(
                "a guest share token needs the hostname it is served on".to_owned(),
            ));
        }
        if self.ttl_seconds <= 0 {
            return Err(RuntimeError::Internal(
                "a guest share token lifetime must be positive".to_owned(),
            ));
        }
        let expires_at = now.timestamp() + self.ttl_seconds;
        let claims = GuestTokenClaims {
            t: claim.thread_id.clone(),
            s: claim.share_id.clone(),
            g: claim.generation,
            h: hostname,
            i: now.timestamp(),
            x: expires_at,
        };
        let json = serde_json::to_vec(&claims)?;
        let body = super::base64url_encode(json);
        let signature = self.signing.sign_base64url(&domain_message(&body))?;
        Ok(SecretValue::new(format!(
            "{GUEST_SHARE_TOKEN_PREFIX}.{body}.{signature}"
        )))
    }

    /// Verifies `token` against the live share state and the hostnames this server serves.
    ///
    /// Every refusal is [`RuntimeError::Unauthorized`]: a guest learns that the link no longer
    /// works, and nothing about whether the share was closed, replaced, or archived.
    pub fn verify(
        &self,
        token: &str,
        presented_hostname: &str,
        state: &GuestShareState,
        served_hostnames: &[String],
        now: chrono::DateTime<chrono::Utc>,
    ) -> RuntimeResult<GuestShareClaim> {
        let mut parts = token.trim().split('.');
        let (Some(prefix), Some(body), Some(signature)) =
            (parts.next(), parts.next(), parts.next())
        else {
            return Err(unauthorized("the guest token is malformed"));
        };
        if parts.next().is_some() || prefix != GUEST_SHARE_TOKEN_PREFIX {
            return Err(unauthorized("the guest token is malformed"));
        }
        if !self
            .signing
            .verify_base64url(&domain_message(body), signature)?
        {
            return Err(unauthorized("the guest token does not verify"));
        }
        let bytes = super::base64url_decode(body)
            .map_err(|_| unauthorized("the guest token is malformed"))?;
        let claims: GuestTokenClaims = serde_json::from_slice(&bytes)
            .map_err(|_| unauthorized("the guest token is malformed"))?;

        let expires_at = chrono::DateTime::from_timestamp(claims.x, 0)
            .ok_or_else(|| unauthorized("the guest token has no usable expiry"))?;
        if is_expired(expires_at, now) {
            return Err(unauthorized("the guest token has expired"));
        }
        if claims.i > now.timestamp() + 60 {
            return Err(unauthorized("the guest token was issued in the future"));
        }

        // The Host header alone is never enough: the configured hostname must still be served.
        validate_guest_hostname(presented_hostname, served_hostnames)
            .map_err(|_| unauthorized("this hostname no longer serves the guest link"))?;
        let presented = normalize_hostname(presented_hostname);
        if presented != claims.h || presented != normalize_hostname(&state.hostname) {
            return Err(unauthorized(
                "the guest token was issued for another hostname",
            ));
        }
        if !state.status.grants_access() {
            return Err(unauthorized(format!(
                "the guest share is {}",
                state.status.as_str()
            )));
        }
        if claims.s != state.share_id || claims.t != state.thread_id || claims.g != state.generation
        {
            return Err(unauthorized("the guest share was replaced"));
        }

        Ok(GuestShareClaim {
            thread_id: claims.t,
            share_id: claims.s,
            generation: claims.g,
            hostname: claims.h,
        })
    }
}

/// Checks a presented hostname against the hostnames this server serves.
///
/// An empty allow-list refuses everything: a server that cannot name the hostname it serves cannot
/// verify a guest link's hostname at all.
pub fn validate_guest_hostname(hostname: &str, served_hostnames: &[String]) -> RuntimeResult<()> {
    let normalized = normalize_hostname(hostname);
    if normalized.is_empty() {
        return Err(RuntimeError::InvalidInput(
            "a guest request needs a hostname".to_owned(),
        ));
    }
    if served_hostnames.is_empty() {
        return Err(RuntimeError::Forbidden(
            "this server serves no hostname for guest links".to_owned(),
        ));
    }
    if served_hostnames
        .iter()
        .any(|served| normalize_hostname(served) == normalized)
    {
        return Ok(());
    }
    Err(RuntimeError::Forbidden(format!(
        "`{normalized}` is not a hostname this server serves"
    )))
}

/// Lowercases a hostname and drops a numeric port and a trailing root dot.
pub fn normalize_hostname(hostname: &str) -> String {
    let trimmed = hostname.trim().trim_end_matches('.');
    let without_port = match trimmed.rsplit_once(':') {
        Some((name, port))
            if !name.contains(':')
                && !port.is_empty()
                && port.chars().all(|c| c.is_ascii_digit()) =>
        {
            name
        }
        _ => trimmed,
    };
    without_port.trim_end_matches('.').to_ascii_lowercase()
}

fn domain_message(body: &str) -> Vec<u8> {
    let mut message = Vec::with_capacity(TOKEN_DOMAIN.len() + body.len());
    message.extend_from_slice(TOKEN_DOMAIN.as_bytes());
    message.extend_from_slice(body.as_bytes());
    message
}

fn unauthorized(detail: impl Into<String>) -> RuntimeError {
    RuntimeError::Unauthorized(detail.into())
}
