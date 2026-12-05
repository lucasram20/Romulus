//! The environment auth service: pairing links, sessions, WebSocket tickets, and authorization.
//!
//! Every credential this module issues is scoped, single-use where it should be, and never widened:
//!
//! - Pairing delegates `access:write` holders' own scopes, and only a subset of them.
//! - A consumed pairing credential cannot be exchanged twice, because the consumption and the
//!   session insert share one transaction.
//! - A DPoP-bound credential must present a valid proof on every request; a failed proof is a
//!   failed request, never a bearer fallback.
//! - WebSocket tickets keep long-lived tokens out of socket URLs, and stay proof-key bound.
//! - Per-RPC authorization reads the shared guard table, then adds `providers:manage` when the
//!   request names a secret and `orchestration:operate` when it saves a project script.

use std::collections::{BTreeSet, HashMap};
use std::fmt;

use chrono::{DateTime, TimeDelta, Utc};
use parking_lot::Mutex;
use rom_protocol::AuthEnvironmentScope;
use rom_protocol::scopes::client_rpc_required_scopes;
use rom_storage::StorageEngine;
use rom_storage::stores::auth::{self as auth_store, AuthSession, PairingLink};
use serde_json::Value;
use subtle::ConstantTimeEq;

use crate::error::{RuntimeError, RuntimeResult};
use crate::keyring::{SecretValue, random_hex, random_token};

use super::{
    AuthSigningKey, DpopProofInput, DpopProofVerifier, EnvironmentIdentity, ReusableDevCredential,
    ScopeSet, SessionAudience, encode_scopes, format_scope_list, is_expired, iso8601,
    parse_iso8601, parse_scopes, session_methods,
};

/// How long a pairing link lives by default, in seconds.
pub const DEFAULT_PAIRING_TTL_SECONDS: i64 = 600;

/// The longest pairing link this environment mints, in seconds.
pub const MAX_PAIRING_TTL_SECONDS: i64 = 3_600;

/// How long a paired session lives before it renews, in seconds.
pub const DEFAULT_SESSION_TTL_SECONDS: i64 = 30 * 24 * 60 * 60;

/// The longest session this environment mints, in seconds.
pub const MAX_SESSION_TTL_SECONDS: i64 = 90 * 24 * 60 * 60;

/// How long a WebSocket ticket stays usable, in seconds.
pub const WS_TICKET_TTL_SECONDS: i64 = 60;

/// Query parameter a socket upgrade presents its ticket in.
pub const WS_TICKET_QUERY_PARAM: &str = "wsTicket";

/// Domain prefix of the desktop readiness proof, so it can never be replayed as another MAC.
const DESKTOP_READINESS_DOMAIN: &str = "romulus-desktop-readiness:";

/// Where a presented credential came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CredentialKind {
    /// An `Authorization: Bearer` session id.
    BearerAccessToken,
    /// A browser session cookie.
    BrowserSessionCookie,
    /// A credential proven with a DPoP proof key.
    DpopAccessToken,
    /// The development-only reusable credential.
    ReusableDevCredential,
}

impl CredentialKind {
    /// The kind as it appears in diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BearerAccessToken => "bearer-access-token",
            Self::BrowserSessionCookie => "browser-session-cookie",
            Self::DpopAccessToken => "dpop-access-token",
            Self::ReusableDevCredential => "reusable-dev-credential",
        }
    }

    /// Whether the credential is a browser cookie, which decides which cookie a renewing server sets.
    pub const fn is_browser_cookie(self) -> bool {
        matches!(self, Self::BrowserSessionCookie)
    }
}

/// Derives a stable, non-secret public identifier for a raw bearer session token.
///
/// Emitted in access listings, session metadata responses, and diagnostic logs so `access:read`
/// callers and logs never observe raw bearer credentials while revocation by public id still works.
pub fn public_session_id(raw_session_id: &str) -> String {
    let digest = hex::encode(super::sha256(raw_session_id.as_bytes()));
    let prefix = digest.get(..24).unwrap_or(&digest);
    format!("sess_{prefix}")
}

/// A validated caller.
#[derive(Clone)]
pub struct AuthenticatedSession {
    /// The session id, which is also the bearer credential.
    pub session_id: String,
    /// Who the session belongs to, or `mcp-client` for an outside MCP client.
    pub subject: String,
    /// Which trust boundary the session belongs to.
    pub audience: SessionAudience,
    /// What the session may do.
    pub scopes: ScopeSet,
    /// How the session was created ([`session_methods`]).
    pub method: String,
    /// Which header carried the credential on this request.
    pub credential: CredentialKind,
    /// The proof key the session is bound to, when it is bound.
    pub proof_key_thumbprint: Option<String>,
    /// When the session expires.
    pub expires_at: DateTime<Utc>,
    /// Whether the session may renew itself in place.
    pub renewable: bool,
}

impl fmt::Debug for AuthenticatedSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthenticatedSession")
            .field("session_id", &"[REDACTED]")
            .field("public_id", &public_session_id(&self.session_id))
            .field("subject", &self.subject)
            .field("audience", &self.audience)
            .field("scopes", &self.scopes)
            .field("method", &self.method)
            .field("credential", &self.credential)
            .field("proof_key_thumbprint", &self.proof_key_thumbprint)
            .field("expires_at", &self.expires_at)
            .field("renewable", &self.renewable)
            .finish()
    }
}

impl AuthenticatedSession {
    /// Whether the session holds `scope`.
    pub fn holds(&self, scope: AuthEnvironmentScope) -> bool {
        self.scopes.contains(&scope)
    }

    /// Whether this is an outside MCP client session.
    pub fn is_mcp_client(&self) -> bool {
        self.audience == SessionAudience::McpClient
    }

    /// Fails with [`RuntimeError::Forbidden`] naming the first scope the session does not hold.
    pub fn require(&self, required: &[AuthEnvironmentScope]) -> RuntimeResult<()> {
        let missing = required
            .iter()
            .find(|scope| !self.scopes.contains(*scope))
            .map(|scope| scope.as_str());
        match missing {
            None => Ok(()),
            Some(scope) => Err(RuntimeError::Forbidden(format!(
                "the session needs `{scope}` for this request"
            ))),
        }
    }

    /// The scopes the session holds, space-separated, as an OAuth response states them.
    pub fn scope_list(&self) -> String {
        format_scope_list(&self.scopes)
    }
}

/// Which credential a request presented, if any.
#[derive(Clone, Copy)]
pub struct AuthRequest<'a> {
    /// The request method, checked against a proof's `htm`.
    pub method: &'a str,
    /// The absolute request URL, checked against a proof's `htu`.
    pub url: &'a str,
    /// An `Authorization: Bearer` credential.
    pub bearer: Option<&'a str>,
    /// A session cookie.
    pub session_cookie: Option<&'a str>,
    /// A `DPoP` proof.
    pub dpop_proof: Option<&'a str>,
}

impl fmt::Debug for AuthRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("bearer", &self.bearer.map(|_| "[REDACTED]"))
            .field("session_cookie", &self.session_cookie.map(|_| "[REDACTED]"))
            .field("dpop_proof", &self.dpop_proof.map(|_| "[REDACTED]"))
            .finish()
    }
}

impl<'a> AuthRequest<'a> {
    /// A request with no credential yet.
    pub fn new(method: &'a str, url: &'a str) -> Self {
        Self {
            method,
            url,
            bearer: None,
            session_cookie: None,
            dpop_proof: None,
        }
    }

    /// Adds an `Authorization: Bearer` credential.
    #[must_use]
    pub fn with_bearer(mut self, token: &'a str) -> Self {
        self.bearer = Some(token);
        self
    }

    /// Adds a session cookie credential.
    #[must_use]
    pub fn with_session_cookie(mut self, cookie: &'a str) -> Self {
        self.session_cookie = Some(cookie);
        self
    }

    /// Adds a `DPoP` proof.
    #[must_use]
    pub fn with_dpop_proof(mut self, proof: &'a str) -> Self {
        self.dpop_proof = Some(proof);
        self
    }
}

/// What an HTTP route accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpRoute {
    /// Reachable without credentials, such as the health probe.
    Public,
    /// The MCP endpoint, which is the one place `mcp-client` sessions are allowed.
    Mcp,
    /// Guest share routes, which accept a guest token and never a session.
    Guest,
    /// The read-only peer thread relay, which `mcp-client` sessions may read.
    PeerRelay,
    /// An ordinary environment route, needing the listed scopes.
    Environment(Vec<AuthEnvironmentScope>),
}

/// Client metadata captured when a session is created. Never has an authorization role.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PairingClientMetadata {
    /// Human label for the client.
    pub label: Option<String>,
    /// `desktop`, `mobile`, `web`, `cli`, or `unknown`.
    pub device_type: Option<String>,
    /// Client IP address, when known.
    pub ip_address: Option<String>,
    /// Client user agent, when known.
    pub user_agent: Option<String>,
    /// Client surface, when known.
    pub surface: Option<String>,
    /// Client app version, when known.
    pub app_version: Option<String>,
}

/// A request to mint a pairing link.
#[derive(Debug, Clone)]
pub struct CreatePairingLink {
    /// The scopes this link delegates. Must be a subset of the caller's own scopes.
    pub scopes: Vec<AuthEnvironmentScope>,
    /// Human label for the device that pairs.
    pub label: Option<String>,
    /// Subject the link binds to.
    pub subject: Option<String>,
    /// How the link is presented (`qr`, `url`).
    pub method: String,
    /// Overrides [`DEFAULT_PAIRING_TTL_SECONDS`].
    pub ttl_seconds: Option<i64>,
    /// Binds the link, and the session it produces, to a client proof key.
    pub proof_key_thumbprint: Option<String>,
    /// Whether a Connect request still needs the person's approval.
    pub requires_connect_approval: bool,
}

impl CreatePairingLink {
    /// A link delegating `scopes`.
    pub fn new(scopes: Vec<AuthEnvironmentScope>) -> Self {
        Self {
            scopes,
            label: None,
            subject: None,
            method: "url".to_owned(),
            ttl_seconds: None,
            proof_key_thumbprint: None,
            requires_connect_approval: false,
        }
    }

    /// Sets the device label.
    #[must_use]
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Binds the link to a client proof key.
    #[must_use]
    pub fn with_proof_key_thumbprint(mut self, thumbprint: impl Into<String>) -> Self {
        self.proof_key_thumbprint = Some(thumbprint.into());
        self
    }
}

/// The one response that carries a raw pairing credential.
#[derive(Debug, Clone)]
pub struct PairingCredential {
    /// The link's id.
    pub link_id: String,
    /// The single-use credential. Never present in a listing.
    pub credential: SecretValue,
    /// The subject the credential binds to.
    pub subject: String,
    /// What the credential grants.
    pub scopes: ScopeSet,
    /// When it stops working.
    pub expires_at: DateTime<Utc>,
}

/// A pairing link as an access listing shows it: metadata only, never the credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingLinkSummary {
    /// The link's id.
    pub link_id: String,
    /// How the link is presented.
    pub method: String,
    /// The subject the link binds to.
    pub subject: String,
    /// What the link grants.
    pub scopes: ScopeSet,
    /// Human label for the device that pairs.
    pub label: Option<String>,
    /// When it was created.
    pub created_at: DateTime<Utc>,
    /// When it stops working.
    pub expires_at: DateTime<Utc>,
    /// When it was spent.
    pub consumed_at: Option<DateTime<Utc>>,
    /// When it was revoked.
    pub revoked_at: Option<DateTime<Utc>>,
    /// Whether a Connect request still needs approval.
    pub requires_connect_approval: bool,
    /// Whether the link is bound to a client proof key.
    pub proof_key_bound: bool,
}

impl PairingLinkSummary {
    /// Whether the link can still be exchanged at `now`.
    pub fn is_usable(&self, now: DateTime<Utc>) -> bool {
        self.consumed_at.is_none() && self.revoked_at.is_none() && self.expires_at > now
    }
}

/// A request to exchange a pairing credential for a session.
#[derive(Clone)]
pub struct ExchangePairingCredential<'a> {
    /// The single-use credential the link was created with.
    pub credential: &'a str,
    /// Scopes the client asks for. Narrowed to the grant; unknown names are dropped.
    pub requested_scopes: Option<&'a [String]>,
    /// The client's proof key thumbprint, when it presents one.
    pub proof_key_thumbprint: Option<&'a str>,
    /// Client metadata to record.
    pub client: PairingClientMetadata,
    /// Overrides [`DEFAULT_SESSION_TTL_SECONDS`].
    pub session_ttl_seconds: Option<i64>,
}

impl fmt::Debug for ExchangePairingCredential<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExchangePairingCredential")
            .field("credential", &"[REDACTED]")
            .field("requested_scopes", &self.requested_scopes)
            .field("proof_key_thumbprint", &self.proof_key_thumbprint)
            .field("client", &self.client)
            .field("session_ttl_seconds", &self.session_ttl_seconds)
            .finish()
    }
}

impl<'a> ExchangePairingCredential<'a> {
    /// An exchange of `credential` with no narrowing and no proof key.
    pub fn new(credential: &'a str) -> Self {
        Self {
            credential,
            requested_scopes: None,
            proof_key_thumbprint: None,
            client: PairingClientMetadata::default(),
            session_ttl_seconds: None,
        }
    }

    /// Narrows the grant to `scopes`.
    #[must_use]
    pub fn with_requested_scopes(mut self, scopes: &'a [String]) -> Self {
        self.requested_scopes = Some(scopes);
        self
    }

    /// Binds the new session to a proof key.
    #[must_use]
    pub fn with_proof_key_thumbprint(mut self, thumbprint: &'a str) -> Self {
        self.proof_key_thumbprint = Some(thumbprint);
        self
    }

    /// Records client metadata.
    #[must_use]
    pub fn with_client(mut self, client: PairingClientMetadata) -> Self {
        self.client = client;
        self
    }
}

/// A newly issued session.
#[derive(Clone)]
pub struct IssuedSession {
    /// The session id, which the client presents as its bearer credential.
    pub session_id: String,
    /// The subject the session belongs to.
    pub subject: String,
    /// What the session grants.
    pub scopes: ScopeSet,
    /// When it expires.
    pub expires_at: DateTime<Utc>,
    /// How it was created.
    pub method: String,
    /// The proof key it is bound to, when it is bound.
    pub proof_key_thumbprint: Option<String>,
}

impl fmt::Debug for IssuedSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IssuedSession")
            .field("session_id", &"[REDACTED]")
            .field("public_id", &public_session_id(&self.session_id))
            .field("subject", &self.subject)
            .field("scopes", &self.scopes)
            .field("expires_at", &self.expires_at)
            .field("method", &self.method)
            .field("proof_key_thumbprint", &self.proof_key_thumbprint)
            .finish()
    }
}

/// A session as an access listing shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionSummary {
    /// Raw session id (internal use only; redacted in `Debug`, never emit to `access:read` clients).
    pub session_id: String,
    /// Non-secret public identifier safe to emit in access listings and logs.
    pub public_id: String,
    /// Who the session belongs to.
    pub subject: String,
    /// Which trust boundary it belongs to.
    pub audience: SessionAudience,
    /// What it grants.
    pub scopes: ScopeSet,
    /// How it was created.
    pub method: String,
    /// Human label for the client.
    pub client_label: Option<String>,
    /// When it was issued.
    pub issued_at: DateTime<Utc>,
    /// When it expires.
    pub expires_at: DateTime<Utc>,
    /// When it was last used.
    pub last_connected_at: Option<DateTime<Utc>>,
    /// The proof key it is bound to, when it is bound.
    pub proof_key_thumbprint: Option<String>,
    /// Whether it may renew itself in place.
    pub renewable: bool,
}

impl fmt::Debug for SessionSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionSummary")
            .field("session_id", &"[REDACTED]")
            .field("public_id", &self.public_id)
            .field("subject", &self.subject)
            .field("audience", &self.audience)
            .field("scopes", &self.scopes)
            .field("method", &self.method)
            .field("client_label", &self.client_label)
            .field("issued_at", &self.issued_at)
            .field("expires_at", &self.expires_at)
            .field("last_connected_at", &self.last_connected_at)
            .field("proof_key_thumbprint", &self.proof_key_thumbprint)
            .field("renewable", &self.renewable)
            .finish()
    }
}

/// A short-lived, single-use WebSocket ticket.
#[derive(Debug, Clone)]
pub struct WsTicket {
    /// The ticket to put in the socket URL.
    pub ticket: SecretValue,
    /// When it stops working.
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone)]
struct WsTicketRecord {
    session_id: String,
    expires_at: DateTime<Utc>,
    proof_key_thumbprint: Option<String>,
}

impl fmt::Debug for WsTicketRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WsTicketRecord")
            .field("session_id", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .field("proof_key_thumbprint", &self.proof_key_thumbprint)
            .finish()
    }
}

/// The environment's auth service.
pub struct EnvironmentAuthService {
    storage: StorageEngine,
    identity: EnvironmentIdentity,
    signing: AuthSigningKey,
    dpop: DpopProofVerifier,
    dev: Option<ReusableDevCredential>,
    ws_tickets: Mutex<HashMap<String, WsTicketRecord>>,
}

impl fmt::Debug for EnvironmentAuthService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EnvironmentAuthService")
            .field("environment_id", &self.identity.environment_id())
            .field("signing", &"[REDACTED]")
            .field("dev_credential", &self.dev.is_some())
            .field("ws_tickets", &self.ws_tickets.lock().len())
            .finish_non_exhaustive()
    }
}

impl EnvironmentAuthService {
    /// Builds the service over a database, an identity, and a signing key.
    pub fn new(
        storage: StorageEngine,
        identity: EnvironmentIdentity,
        signing: AuthSigningKey,
    ) -> Self {
        Self {
            storage,
            identity,
            signing,
            dpop: DpopProofVerifier::new(),
            dev: None,
            ws_tickets: Mutex::new(HashMap::new()),
        }
    }

    /// Attaches the development-only reusable credential, when the server resolved one.
    #[must_use]
    pub fn with_dev_credential(mut self, dev: Option<ReusableDevCredential>) -> Self {
        self.dev = dev;
        self
    }

    /// The environment's stable id.
    pub fn environment_id(&self) -> &str {
        self.identity.environment_id()
    }

    /// The identity this service was built with.
    pub fn identity(&self) -> &EnvironmentIdentity {
        &self.identity
    }

    /// The key every MAC in this service signs with.
    pub fn signing_key(&self) -> &AuthSigningKey {
        &self.signing
    }

    /// The proof verifier and its replay cache.
    pub fn dpop_verifier(&self) -> &DpopProofVerifier {
        &self.dpop
    }

    /// The resolved development credential, when there is one.
    pub fn dev_credential(&self) -> Option<&ReusableDevCredential> {
        self.dev.as_ref()
    }

    // --------------------------------------------------------------------------------
    // Pairing
    // --------------------------------------------------------------------------------

    /// Mints a scoped pairing link for `caller`.
    ///
    /// Requires `access:write` and requires the caller to hold every scope it delegates: pairing
    /// narrows, never widens. The raw credential is in this response and nowhere else.
    pub fn create_pairing_link(
        &self,
        caller: &AuthenticatedSession,
        request: &CreatePairingLink,
        now: DateTime<Utc>,
    ) -> RuntimeResult<PairingCredential> {
        if caller.is_mcp_client() {
            return Err(RuntimeError::Forbidden(
                "an mcp-client session cannot mint pairing links".to_owned(),
            ));
        }
        caller.require(&[AuthEnvironmentScope::AccessWrite])?;

        let mut scopes = BTreeSet::new();
        for scope in &request.scopes {
            if !scope.is_grantable() {
                return Err(RuntimeError::Forbidden(format!(
                    "`{}` cannot be delegated to a paired client",
                    scope.as_str()
                )));
            }
            if !caller.holds(*scope) {
                return Err(RuntimeError::Forbidden(format!(
                    "the caller does not hold `{}`, so it cannot delegate it",
                    scope.as_str()
                )));
            }
            scopes.insert(*scope);
        }
        if scopes.is_empty() {
            return Err(RuntimeError::InvalidInput(
                "a pairing link needs at least one scope".to_owned(),
            ));
        }

        let ttl = request.ttl_seconds.unwrap_or(DEFAULT_PAIRING_TTL_SECONDS);
        if ttl <= 0 || ttl > MAX_PAIRING_TTL_SECONDS {
            return Err(RuntimeError::InvalidInput(format!(
                "a pairing link must live between 1 and {MAX_PAIRING_TTL_SECONDS} seconds"
            )));
        }
        let expires_at = now + seconds(ttl)?;
        let subject = request
            .subject
            .clone()
            .unwrap_or_else(|| caller.subject.clone());
        let credential = SecretValue::new(random_token(32));
        let method = if request.method.trim().is_empty() {
            "url".to_owned()
        } else {
            request.method.trim().to_owned()
        };
        let proof_key_thumbprint = request
            .proof_key_thumbprint
            .as_deref()
            .map(str::trim)
            .filter(|thumbprint| !thumbprint.is_empty())
            .map(str::to_owned);

        let link = PairingLink {
            id: format!("pairing-{}", random_hex(16)),
            credential: credential.expose().to_owned(),
            method,
            scopes: encode_scopes(&scopes),
            subject: subject.clone(),
            label: request.label.clone(),
            created_at: iso8601(now),
            expires_at: iso8601(expires_at),
            consumed_at: None,
            revoked_at: None,
            proof_key_thumbprint,
            requires_connect_approval: request.requires_connect_approval,
            requested_client_json: None,
            connect_denied: false,
        };
        let inserted = self
            .storage
            .write(|connection| auth_store::insert_pairing_link(connection, &link))?;
        if !inserted {
            return Err(RuntimeError::Conflict(
                "the pairing link could not be recorded".to_owned(),
            ));
        }

        Ok(PairingCredential {
            link_id: link.id,
            credential,
            subject,
            scopes,
            expires_at,
        })
    }

    /// Every pairing link, newest first, with no credential in sight.
    pub fn list_pairing_links(&self) -> RuntimeResult<Vec<PairingLinkSummary>> {
        let rows = self.read_pairing_link_rows()?;
        rows.into_iter().map(PairingLinkRow::into_summary).collect()
    }

    /// Revokes an unspent pairing link.
    pub fn revoke_pairing_link(&self, link_id: &str, now: DateTime<Utc>) -> RuntimeResult<()> {
        let revoked = self.storage.write(|connection| {
            auth_store::revoke_pairing_link(connection, link_id, &iso8601(now))
        })?;
        if !revoked {
            return Err(RuntimeError::NotFound(format!(
                "pairing link `{link_id}` is unknown, already used, or already revoked"
            )));
        }
        Ok(())
    }

    /// Exchanges a pairing credential for a session, exactly once.
    ///
    /// The requested scopes are intersected with the link's grant before anything is consumed, and
    /// an empty intersection fails without spending the credential. The consumption and the session
    /// insert share one write transaction, so two clients racing on one credential cannot both win.
    pub fn exchange_pairing_credential(
        &self,
        request: &ExchangePairingCredential<'_>,
        now: DateTime<Utc>,
    ) -> RuntimeResult<IssuedSession> {
        let credential = request.credential.trim();
        if credential.is_empty() {
            return Err(RuntimeError::InvalidInput(
                "a pairing credential is required".to_owned(),
            ));
        }
        let Some(link) = self.storage.read(|connection| {
            auth_store::find_pairing_link_by_credential(connection, credential)
        })?
        else {
            return Err(RuntimeError::Unauthorized(
                "the pairing credential is not recognized".to_owned(),
            ));
        };

        if link.revoked_at.is_some() {
            return Err(RuntimeError::Unauthorized(
                "the pairing credential was revoked".to_owned(),
            ));
        }
        if link.consumed_at.is_some() {
            return Err(RuntimeError::Unauthorized(
                "the pairing credential was already used".to_owned(),
            ));
        }
        if link.connect_denied {
            return Err(RuntimeError::Forbidden(
                "the pairing request was denied".to_owned(),
            ));
        }
        let link_expires_at = parse_iso8601(&link.expires_at, "pairing link expiry")?;
        if is_expired(link_expires_at, now) {
            return Err(RuntimeError::Unauthorized(
                "the pairing credential has expired".to_owned(),
            ));
        }

        let presented_thumbprint = request
            .proof_key_thumbprint
            .map(str::trim)
            .filter(|thumbprint| !thumbprint.is_empty());
        if let Some(bound) = link.proof_key_thumbprint.as_deref() {
            match presented_thumbprint {
                Some(presented) if presented == bound => {}
                _ => {
                    return Err(RuntimeError::Unauthorized(
                        "the pairing credential is bound to another proof key".to_owned(),
                    ));
                }
            }
        }

        let link_scopes = parse_scopes(&link.scopes);
        let granted = match request.requested_scopes {
            None => link_scopes.clone(),
            Some(requested) => requested
                .iter()
                .filter_map(|raw| raw.parse::<AuthEnvironmentScope>().ok())
                .filter(|scope| link_scopes.contains(scope))
                .collect::<ScopeSet>(),
        };
        if granted.is_empty() {
            return Err(RuntimeError::Forbidden(
                "none of the requested scopes are part of this pairing grant".to_owned(),
            ));
        }

        let ttl = request
            .session_ttl_seconds
            .unwrap_or(DEFAULT_SESSION_TTL_SECONDS);
        if ttl <= 0 || ttl > MAX_SESSION_TTL_SECONDS {
            return Err(RuntimeError::InvalidInput(format!(
                "a session must live between 1 and {MAX_SESSION_TTL_SECONDS} seconds"
            )));
        }
        let expires_at = now + seconds(ttl)?;
        let session_thumbprint = link
            .proof_key_thumbprint
            .clone()
            .or_else(|| presented_thumbprint.map(str::to_owned));
        let session = AuthSession {
            session_id: random_token(32),
            subject: link.subject.clone(),
            scopes: encode_scopes(&granted),
            method: session_methods::PAIRING.to_owned(),
            client_label: request.client.label.clone(),
            client_ip_address: request.client.ip_address.clone(),
            client_user_agent: request.client.user_agent.clone(),
            client_device_type: request
                .client
                .device_type
                .clone()
                .unwrap_or_else(|| "unknown".to_owned()),
            client_os: None,
            client_browser: None,
            issued_at: iso8601(now),
            expires_at: iso8601(expires_at),
            last_connected_at: Some(iso8601(now)),
            revoked_at: None,
            client_surface: request.client.surface.clone(),
            client_app_version: request.client.app_version.clone(),
            proof_key_thumbprint: session_thumbprint.clone(),
        };
        let link_id = link.id;
        let consumed_at = iso8601(now);
        let committed = self.storage.with_write_tx(|connection| {
            if !auth_store::consume_pairing_link(connection, &link_id, &consumed_at)? {
                return Ok(false);
            }
            auth_store::upsert_session(connection, &session)?;
            Ok(true)
        })?;
        if !committed {
            return Err(RuntimeError::Unauthorized(
                "the pairing credential was already used".to_owned(),
            ));
        }

        Ok(IssuedSession {
            session_id: session.session_id,
            subject: session.subject,
            scopes: granted,
            expires_at,
            method: session.method,
            proof_key_thumbprint: session_thumbprint,
        })
    }

    // --------------------------------------------------------------------------------
    // Sessions
    // --------------------------------------------------------------------------------

    /// Issues a session directly for a trusted local caller (desktop sidecar, CLI, or host).
    pub fn issue_local_session(
        &self,
        subject: impl Into<String>,
        method: &str,
        scopes: ScopeSet,
        ttl_seconds: Option<i64>,
        now: DateTime<Utc>,
    ) -> RuntimeResult<IssuedSession> {
        let subject = subject.into();
        if subject.trim().is_empty() {
            return Err(RuntimeError::InvalidInput(
                "a session requires a non-empty subject".to_owned(),
            ));
        }
        if scopes.is_empty() {
            return Err(RuntimeError::InvalidInput(
                "a session requires at least one scope".to_owned(),
            ));
        }
        let ttl = ttl_seconds.unwrap_or(DEFAULT_SESSION_TTL_SECONDS);
        if ttl <= 0 || ttl > MAX_SESSION_TTL_SECONDS {
            return Err(RuntimeError::InvalidInput(format!(
                "a session must live between 1 and {MAX_SESSION_TTL_SECONDS} seconds"
            )));
        }
        let expires_at = now + seconds(ttl)?;
        let session = AuthSession {
            session_id: random_token(32),
            subject: subject.clone(),
            scopes: encode_scopes(&scopes),
            method: method.to_owned(),
            client_label: None,
            client_ip_address: None,
            client_user_agent: None,
            client_device_type: "unknown".to_owned(),
            client_os: None,
            client_browser: None,
            issued_at: iso8601(now),
            expires_at: iso8601(expires_at),
            last_connected_at: Some(iso8601(now)),
            revoked_at: None,
            client_surface: None,
            client_app_version: None,
            proof_key_thumbprint: None,
        };
        self.storage
            .write(|connection| auth_store::upsert_session(connection, &session))?;
        Ok(IssuedSession {
            session_id: session.session_id,
            subject,
            scopes,
            expires_at,
            method: session.method,
            proof_key_thumbprint: None,
        })
    }

    /// Validates the credential `request` presented.
    ///
    /// A found session that fails validation fails the request: a revoked, expired, or
    /// proof-mismatched credential never falls back to the reusable development credential.
    pub fn authenticate(
        &self,
        request: &AuthRequest<'_>,
        now: DateTime<Utc>,
    ) -> RuntimeResult<AuthenticatedSession> {
        let (credential, kind) = match (request.bearer, request.session_cookie) {
            (Some(token), _) if !token.trim().is_empty() => {
                (token.trim(), CredentialKind::BearerAccessToken)
            }
            (_, Some(cookie)) if !cookie.trim().is_empty() => {
                (cookie.trim(), CredentialKind::BrowserSessionCookie)
            }
            _ => {
                return Err(RuntimeError::Unauthorized(
                    "the request carried no credential".to_owned(),
                ));
            }
        };

        let found = self
            .storage
            .read(|connection| auth_store::find_session(connection, credential))?;
        let Some(row) = found else {
            if let Some(dev) = self.dev.as_ref().filter(|dev| dev.matches(credential)) {
                if let Some(proof) = request.dpop_proof {
                    let input = DpopProofInput {
                        proof: Some(proof),
                        method: request.method,
                        url: request.url,
                        access_token: Some(credential),
                        expected_thumbprint: None,
                        max_clock_skew_seconds: None,
                    };
                    self.dpop.verify(&input, now).map_err(RuntimeError::from)?;
                }
                let row = self.ensure_dev_session(dev, now)?;
                return self.to_session(row, CredentialKind::ReusableDevCredential, now);
            }
            return Err(RuntimeError::Unauthorized(
                "the presented credential is not a session".to_owned(),
            ));
        };

        let session = self.validate_session(row, kind, request, credential, now)?;
        let _ = self.storage.write(|connection| {
            auth_store::touch_session(connection, &session.session_id, &iso8601(now))
        });
        Ok(session)
    }

    /// Validates the credential `request` presented, reading the clock now.
    pub fn authenticate_now(
        &self,
        request: &AuthRequest<'_>,
    ) -> RuntimeResult<AuthenticatedSession> {
        self.authenticate(request, Utc::now())
    }

    /// Every unrevoked, unexpired session, newest first.
    pub fn list_sessions(&self, now: DateTime<Utc>) -> RuntimeResult<Vec<SessionSummary>> {
        let rows = self
            .storage
            .read(|connection| auth_store::list_active_sessions(connection, &iso8601(now)))?;
        rows.into_iter()
            .map(|row| -> RuntimeResult<SessionSummary> {
                let public_id = public_session_id(&row.session_id);
                Ok(SessionSummary {
                    audience: SessionAudience::for_subject(&row.subject),
                    scopes: parse_scopes(&row.scopes),
                    issued_at: parse_iso8601(&row.issued_at, "session issue time")?,
                    expires_at: parse_iso8601(&row.expires_at, "session expiry")?,
                    last_connected_at: row
                        .last_connected_at
                        .as_deref()
                        .map(|value| parse_iso8601(value, "session last-connected time"))
                        .transpose()?,
                    renewable: session_renews_in_place(&row.method),
                    proof_key_thumbprint: row.proof_key_thumbprint,
                    client_label: row.client_label,
                    method: row.method,
                    subject: row.subject,
                    session_id: row.session_id,
                    public_id,
                })
            })
            .collect()
    }

    /// Revokes a session by either its raw session id or its non-secret [`public_session_id`].
    /// Revoking is not capped by the caller's scopes.
    pub fn revoke_session(&self, session_id: &str, now: DateTime<Utc>) -> RuntimeResult<()> {
        let now_iso = iso8601(now);
        let revoked = self.storage.write(|connection| {
            if auth_store::revoke_session(connection, session_id, &now_iso)? {
                return Ok(true);
            }
            let active = auth_store::list_active_sessions(connection, &now_iso)?;
            for row in active {
                if public_session_id(&row.session_id) == session_id {
                    return auth_store::revoke_session(connection, &row.session_id, &now_iso);
                }
            }
            Ok(false)
        })?;
        if !revoked {
            return Err(RuntimeError::NotFound(
                "the session is unknown or already revoked".to_owned(),
            ));
        }
        Ok(())
    }

    /// Renews a plain paired session in place.
    ///
    /// CLI, desktop, and Connect sessions never self-renew, so revoking or unlinking one cuts it
    /// off for good.
    pub fn renew_session(
        &self,
        session: &AuthenticatedSession,
        now: DateTime<Utc>,
    ) -> RuntimeResult<AuthenticatedSession> {
        if !session.renewable {
            return Err(RuntimeError::Forbidden(
                "this session cannot renew itself".to_owned(),
            ));
        }
        let Some(mut row) = self
            .storage
            .read(|connection| auth_store::find_session(connection, &session.session_id))?
        else {
            return Err(RuntimeError::NotFound(
                "the session no longer exists".to_owned(),
            ));
        };
        if row.revoked_at.is_some() {
            return Err(RuntimeError::Unauthorized(
                "the session was revoked".to_owned(),
            ));
        }
        row.expires_at = iso8601(now + seconds(DEFAULT_SESSION_TTL_SECONDS)?);
        row.last_connected_at = Some(iso8601(now));
        self.storage
            .write(|connection| auth_store::upsert_session(connection, &row))?;
        Ok(AuthenticatedSession {
            session_id: row.session_id,
            audience: SessionAudience::for_subject(&row.subject),
            subject: row.subject,
            scopes: parse_scopes(&row.scopes),
            renewable: session_renews_in_place(&row.method),
            method: row.method,
            credential: session.credential,
            proof_key_thumbprint: row.proof_key_thumbprint,
            expires_at: now + seconds(DEFAULT_SESSION_TTL_SECONDS)?,
        })
    }

    // --------------------------------------------------------------------------------
    // WebSocket tickets
    // --------------------------------------------------------------------------------

    /// Mints a short-lived, single-use ticket bound to `session`.
    ///
    /// A browser cannot set headers on a WebSocket upgrade, so the socket carries a ticket instead
    /// of the long-lived token, keeping credentials out of URLs and out of access logs.
    pub fn issue_ws_ticket(
        &self,
        session: &AuthenticatedSession,
        now: DateTime<Utc>,
    ) -> RuntimeResult<WsTicket> {
        let expires_at = now + seconds(WS_TICKET_TTL_SECONDS)?;
        let ticket = SecretValue::new(random_token(32));
        let mut tickets = self.ws_tickets.lock();
        tickets.retain(|_, record| record.expires_at > now);
        tickets.insert(
            ticket.expose().to_owned(),
            WsTicketRecord {
                session_id: session.session_id.clone(),
                expires_at,
                proof_key_thumbprint: session.proof_key_thumbprint.clone(),
            },
        );
        Ok(WsTicket { ticket, expires_at })
    }

    /// Spends a ticket, returning the session that minted it.
    ///
    /// The ticket is removed whatever happens next, so a refused upgrade cannot be retried, and a
    /// ticket bound to a proof key needs the matching thumbprint to be spent at all.
    pub fn consume_ws_ticket(
        &self,
        ticket: &str,
        proof_key_thumbprint: Option<&str>,
        now: DateTime<Utc>,
    ) -> RuntimeResult<AuthenticatedSession> {
        let trimmed = ticket.trim();
        if trimmed.is_empty() {
            return Err(RuntimeError::Unauthorized(
                "the WebSocket upgrade carried no ticket".to_owned(),
            ));
        }
        let record = {
            let mut tickets = self.ws_tickets.lock();
            tickets.remove(trimmed)
        };
        let Some(record) = record else {
            return Err(RuntimeError::Unauthorized(
                "the WebSocket ticket is unknown or already used".to_owned(),
            ));
        };
        if is_expired(record.expires_at, now) {
            return Err(RuntimeError::Unauthorized(
                "the WebSocket ticket has expired".to_owned(),
            ));
        }
        if let Some(bound) = record.proof_key_thumbprint.as_deref() {
            match proof_key_thumbprint {
                Some(presented) if presented == bound => {}
                _ => {
                    return Err(RuntimeError::Unauthorized(
                        "the WebSocket ticket is bound to another proof key".to_owned(),
                    ));
                }
            }
        }
        let Some(row) = self
            .storage
            .read(|connection| auth_store::find_session(connection, &record.session_id))?
        else {
            return Err(RuntimeError::Unauthorized(
                "the session behind the ticket is gone".to_owned(),
            ));
        };
        if row.revoked_at.is_some() {
            return Err(RuntimeError::Unauthorized(
                "the session behind the ticket was revoked".to_owned(),
            ));
        }
        let expires_at = parse_iso8601(&row.expires_at, "session expiry")?;
        if is_expired(expires_at, now) {
            return Err(RuntimeError::Unauthorized(
                "the session behind the ticket has expired".to_owned(),
            ));
        }
        let credential = if row.proof_key_thumbprint.is_some() {
            CredentialKind::DpopAccessToken
        } else {
            CredentialKind::BearerAccessToken
        };
        Ok(AuthenticatedSession {
            session_id: row.session_id,
            audience: SessionAudience::for_subject(&row.subject),
            subject: row.subject,
            scopes: parse_scopes(&row.scopes),
            renewable: session_renews_in_place(&row.method),
            method: row.method,
            credential,
            proof_key_thumbprint: row.proof_key_thumbprint,
            expires_at,
        })
    }

    // --------------------------------------------------------------------------------
    // Authorization
    // --------------------------------------------------------------------------------

    /// Authorizes one RPC call and returns the scopes it needed.
    ///
    /// The base requirement comes from the shared client guard table, so a stale Rust table cannot
    /// authorize work the server would refuse. Naming a secret for the server to read adds
    /// `providers:manage`; saving a project script adds `orchestration:operate`, because the host
    /// runs those commands itself.
    pub fn authorize_rpc(
        &self,
        session: &AuthenticatedSession,
        method: &str,
        input: Option<&Value>,
        has_secret_reference: bool,
        has_project_script: bool,
    ) -> RuntimeResult<Vec<AuthEnvironmentScope>> {
        if session.is_mcp_client() {
            return Err(RuntimeError::Forbidden(format!(
                "`{method}` is an environment RPC; an mcp-client session reaches only `/mcp`"
            )));
        }
        let mut required = client_rpc_required_scopes(method, input);
        let needs_providers_manage =
            has_secret_reference || input.is_some_and(super::value_requires_providers_manage);
        if needs_providers_manage && !required.contains(&AuthEnvironmentScope::ProvidersManage) {
            required.push(AuthEnvironmentScope::ProvidersManage);
        }
        if has_project_script && !required.contains(&AuthEnvironmentScope::OrchestrationOperate) {
            required.push(AuthEnvironmentScope::OrchestrationOperate);
        }
        session.require(&required)?;
        Ok(required)
    }

    /// Authorizes one HTTP route.
    ///
    /// `mcp-client` sessions reach `/mcp` and the read-only peer relay, and nothing else; guest
    /// share tokens are not sessions at all, so no session satisfies a guest route.
    pub fn authorize_http(
        &self,
        session: &AuthenticatedSession,
        route: &HttpRoute,
    ) -> RuntimeResult<()> {
        match route {
            HttpRoute::Public | HttpRoute::Mcp | HttpRoute::PeerRelay => Ok(()),
            HttpRoute::Guest => Err(RuntimeError::Forbidden(
                "guest share tokens are not sessions".to_owned(),
            )),
            HttpRoute::Environment(required) => {
                if session.is_mcp_client() {
                    return Err(RuntimeError::Forbidden(
                        "an mcp-client session cannot reach environment routes".to_owned(),
                    ));
                }
                session.require(required)
            }
        }
    }

    // --------------------------------------------------------------------------------
    // Desktop readiness
    // --------------------------------------------------------------------------------

    /// Proves this environment is the sidecar a desktop app just started.
    ///
    /// The proof is an HMAC over the challenge bound to this environment id, so a proof from
    /// another environment (or a replayed one for another challenge) never verifies.
    pub fn desktop_readiness_proof(&self, challenge: &str) -> RuntimeResult<String> {
        let message = self.desktop_readiness_message(challenge)?;
        Ok(hex::encode(self.signing.sign(&message)?))
    }

    /// Verifies a desktop readiness proof in constant time.
    pub fn verify_desktop_readiness_proof(
        &self,
        challenge: &str,
        proof: &str,
    ) -> RuntimeResult<()> {
        let message = self.desktop_readiness_message(challenge)?;
        let expected = hex::encode(self.signing.sign(&message)?);
        if expected.as_bytes().ct_eq(proof.trim().as_bytes()).into() {
            return Ok(());
        }
        Err(RuntimeError::Unauthorized(
            "the desktop readiness proof does not verify".to_owned(),
        ))
    }

    fn desktop_readiness_message(&self, challenge: &str) -> RuntimeResult<Vec<u8>> {
        let challenge = challenge.trim();
        if challenge.is_empty() {
            return Err(RuntimeError::InvalidInput(
                "a readiness proof needs a challenge".to_owned(),
            ));
        }
        let mut message = Vec::new();
        message.extend_from_slice(DESKTOP_READINESS_DOMAIN.as_bytes());
        message.extend_from_slice(self.identity.environment_id().as_bytes());
        message.push(0);
        message.extend_from_slice(challenge.as_bytes());
        Ok(message)
    }

    // --------------------------------------------------------------------------------
    // Internals
    // --------------------------------------------------------------------------------

    fn validate_session(
        &self,
        row: AuthSession,
        kind: CredentialKind,
        request: &AuthRequest<'_>,
        presented_credential: &str,
        now: DateTime<Utc>,
    ) -> RuntimeResult<AuthenticatedSession> {
        if row.revoked_at.is_some() {
            return Err(RuntimeError::Unauthorized(
                "the session was revoked".to_owned(),
            ));
        }
        let expires_at = parse_iso8601(&row.expires_at, "session expiry")?;
        if is_expired(expires_at, now) {
            return Err(RuntimeError::Unauthorized(
                "the session has expired".to_owned(),
            ));
        }

        let credential = match row.proof_key_thumbprint.as_deref() {
            Some(bound) => {
                // A bound credential is proven, never merely presented: a bad proof fails here and
                // the request ends, with no bearer fallback anywhere below.
                let input = DpopProofInput {
                    proof: request.dpop_proof,
                    method: request.method,
                    url: request.url,
                    access_token: Some(presented_credential),
                    expected_thumbprint: Some(bound),
                    max_clock_skew_seconds: None,
                };
                self.dpop.verify(&input, now).map_err(RuntimeError::from)?;
                CredentialKind::DpopAccessToken
            }
            None => {
                if request
                    .dpop_proof
                    .is_some_and(|proof| !proof.trim().is_empty())
                {
                    return Err(RuntimeError::Unauthorized(
                        "this session is not bound to a proof key".to_owned(),
                    ));
                }
                kind
            }
        };

        Ok(AuthenticatedSession {
            session_id: row.session_id,
            audience: SessionAudience::for_subject(&row.subject),
            subject: row.subject,
            scopes: parse_scopes(&row.scopes),
            renewable: session_renews_in_place(&row.method),
            method: row.method,
            credential,
            proof_key_thumbprint: row.proof_key_thumbprint,
            expires_at,
        })
    }

    fn to_session(
        &self,
        row: AuthSession,
        kind: CredentialKind,
        now: DateTime<Utc>,
    ) -> RuntimeResult<AuthenticatedSession> {
        if row.revoked_at.is_some() {
            return Err(RuntimeError::Unauthorized(
                "the session was revoked".to_owned(),
            ));
        }
        let expires_at = parse_iso8601(&row.expires_at, "session expiry")?;
        if is_expired(expires_at, now) {
            return Err(RuntimeError::Unauthorized(
                "the session has expired".to_owned(),
            ));
        }
        if row.proof_key_thumbprint.is_some() {
            return Err(RuntimeError::Unauthorized(
                "this session needs a DPoP proof".to_owned(),
            ));
        }
        Ok(AuthenticatedSession {
            session_id: row.session_id,
            audience: SessionAudience::for_subject(&row.subject),
            subject: row.subject,
            scopes: parse_scopes(&row.scopes),
            renewable: session_renews_in_place(&row.method),
            method: row.method,
            credential: kind,
            proof_key_thumbprint: None,
            expires_at,
        })
    }

    fn ensure_dev_session(
        &self,
        dev: &ReusableDevCredential,
        now: DateTime<Utc>,
    ) -> RuntimeResult<AuthSession> {
        let session_id = dev.session_id().to_owned();
        if let Some(existing) = self
            .storage
            .read(|connection| auth_store::find_session(connection, &session_id))?
        {
            return Ok(existing);
        }
        let session = AuthSession {
            session_id,
            subject: "dev-auth".to_owned(),
            scopes: encode_scopes(&dev.scopes()),
            method: dev.method().to_owned(),
            client_label: Some("Reusable development credential".to_owned()),
            client_ip_address: None,
            client_user_agent: None,
            client_device_type: "unknown".to_owned(),
            client_os: None,
            client_browser: None,
            issued_at: iso8601(now),
            expires_at: dev.expires_at().to_owned(),
            last_connected_at: Some(iso8601(now)),
            revoked_at: None,
            client_surface: None,
            client_app_version: None,
            proof_key_thumbprint: None,
        };
        self.storage
            .write(|connection| auth_store::upsert_session(connection, &session))?;
        Ok(session)
    }

    /// Reads pairing links without selecting the credential column, so a listing cannot leak one.
    fn read_pairing_link_rows(&self) -> RuntimeResult<Vec<PairingLinkRow>> {
        let rows = self.storage.read(|connection| {
            let mut statement = connection
                .prepare(
                    "SELECT id, method, subject, scopes, label, created_at, expires_at, consumed_at,
                            revoked_at, requires_connect_approval, proof_key_thumbprint
                     FROM auth_pairing_links
                     ORDER BY created_at DESC, id ASC",
                )
                .map_err(|error| {
                    rom_storage::StorageError::sql("prepare pairing link listing", error)
                })?;
            let mapped = statement
                .query_map([], PairingLinkRow::from_row)
                .map_err(|error| rom_storage::StorageError::sql("list pairing links", error))?;
            let mut collected = Vec::new();
            for row in mapped {
                collected.push(row.map_err(|error| {
                    rom_storage::StorageError::sql("decode pairing link", error)
                })?);
            }
            Ok(collected)
        })?;
        Ok(rows)
    }
}

#[derive(Debug, Clone)]
struct PairingLinkRow {
    id: String,
    method: String,
    subject: String,
    scopes: String,
    label: Option<String>,
    created_at: String,
    expires_at: String,
    consumed_at: Option<String>,
    revoked_at: Option<String>,
    requires_connect_approval: bool,
    proof_key_thumbprint: Option<String>,
}

impl PairingLinkRow {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            method: row.get("method")?,
            subject: row.get("subject")?,
            scopes: row.get("scopes")?,
            label: row.get("label")?,
            created_at: row.get("created_at")?,
            expires_at: row.get("expires_at")?,
            consumed_at: row.get("consumed_at")?,
            revoked_at: row.get("revoked_at")?,
            requires_connect_approval: row.get("requires_connect_approval")?,
            proof_key_thumbprint: row.get("proof_key_thumbprint")?,
        })
    }

    fn into_summary(self) -> RuntimeResult<PairingLinkSummary> {
        Ok(PairingLinkSummary {
            link_id: self.id,
            method: self.method,
            subject: self.subject,
            scopes: parse_scopes(&self.scopes),
            label: self.label,
            created_at: parse_iso8601(&self.created_at, "pairing link creation time")?,
            expires_at: parse_iso8601(&self.expires_at, "pairing link expiry")?,
            consumed_at: self
                .consumed_at
                .as_deref()
                .map(|value| parse_iso8601(value, "pairing link consumption time"))
                .transpose()?,
            revoked_at: self
                .revoked_at
                .as_deref()
                .map(|value| parse_iso8601(value, "pairing link revocation time"))
                .transpose()?,
            requires_connect_approval: self.requires_connect_approval,
            proof_key_bound: self.proof_key_thumbprint.is_some(),
        })
    }
}

/// Whether a session created this way may renew itself in place.
///
/// Only plain paired sessions renew, so live sockets and access rows stay stable. CLI, desktop, and
/// Connect sessions never do, so revoking or unlinking one cuts it off.
pub fn session_renews_in_place(method: &str) -> bool {
    method == session_methods::PAIRING
}

fn seconds(count: i64) -> RuntimeResult<TimeDelta> {
    TimeDelta::try_seconds(count).ok_or_else(|| {
        RuntimeError::Internal(format!("{count} seconds is not a representable duration"))
    })
}
