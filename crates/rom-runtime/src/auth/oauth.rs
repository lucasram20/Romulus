//! MCP OAuth 2.1: stateless client registration, PKCE S256, and access-level tokens.
//!
//! Outside agents reach Romulus on `/mcp` as their own audience. Registration is unauthenticated by
//! design, so this service cannot grow state when a stranger calls it: the `client_id` is the
//! client's own metadata, signed. PKCE closes the redirect leg, and a user grants either read-only
//! access or a runtime-mode ceiling rather than raw scopes, so a client can never ask for more than
//! the person approved. Every token it issues has the subject `mcp-client`, which is what makes a
//! non-`/mcp` route refuse it.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use chrono::{DateTime, TimeDelta, Utc};
use parking_lot::Mutex;
use rom_protocol::AuthMcpClientAccess;
use rom_protocol::scopes::mcp_client_scopes;
use serde::{Deserialize, Serialize};

use crate::error::{RuntimeError, RuntimeResult};
use crate::keyring::SecretValue;

use super::{AuthSigningKey, ScopeSet, format_scope_list, is_expired, sha256};

/// The subject every MCP token carries; the one audience that may not use the environment API.
pub const MCP_CLIENT_SUBJECT: &str = "mcp-client";

/// Keyring entry the MCP signing key is created under.
pub const MCP_OAUTH_SIGNING_SECRET_NAME: &str = "mcp-oauth-signing-key";

/// How long an authorization code stays redeemable, in seconds.
pub const AUTHORIZATION_CODE_TTL_SECONDS: i64 = 60;

/// How long an MCP access token lives, in seconds.
pub const MCP_ACCESS_TOKEN_TTL_SECONDS: i64 = 3_600;

/// Client name used when a registration asks for none.
pub const DEFAULT_CLIENT_NAME: &str = "MCP client";

/// Longest client name this build records.
pub const MAX_CLIENT_NAME_LENGTH: usize = 100;

/// Most redirect URIs one registration may name.
pub const MAX_REDIRECT_URIS: usize = 10;

/// Longest redirect URI this build accepts.
pub const MAX_REDIRECT_URI_LENGTH: usize = 512;

/// The only PKCE challenge method this build accepts.
pub const CODE_CHALLENGE_METHOD_S256: &str = "S256";

/// The only grant type this build accepts.
pub const GRANT_TYPE_AUTHORIZATION_CODE: &str = "authorization_code";

/// The token type every response states.
pub const TOKEN_TYPE_BEARER: &str = "Bearer";

/// `software_id` a peer link registers with, so the receiving side can name it.
pub const PEER_LINK_SOFTWARE_ID: &str = "t3code-peer-link";

/// The `client_id` payload, base64url JSON plus a signature.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ClientIdPayload {
    /// Payload version.
    v: u8,
    /// Client name.
    n: String,
    /// Redirect URIs.
    r: Vec<String>,
    /// Whether the client is a peer link.
    #[serde(default, skip_serializing_if = "is_false")]
    p: bool,
}

/// Keeps `false` out of the encoded client id, matching the reference payload.
fn is_false(value: &bool) -> bool {
    !*value
}

/// What an authorization code carries.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CodePayload {
    /// Client the code was issued to.
    c: String,
    /// Redirect URI the code was issued for.
    r: String,
    /// PKCE challenge.
    k: String,
    /// Resource the code is bound to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    u: Option<String>,
    /// Granted access level.
    a: String,
    /// Issued at, in Unix seconds.
    i: i64,
    /// Expires at, in Unix seconds.
    x: i64,
    /// Single-use id.
    j: String,
}

/// What an access token carries.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct TokenPayload {
    /// Subject; always [`MCP_CLIENT_SUBJECT`].
    s: String,
    /// Granted access level.
    a: String,
    /// Granted scopes, in wire order.
    g: Vec<String>,
    /// Issued at, in Unix seconds.
    i: i64,
    /// Expires at, in Unix seconds.
    x: i64,
    /// Token id.
    j: String,
    /// Whether this token belongs to a registered peer-link client.
    #[serde(default, skip_serializing_if = "is_false")]
    p: bool,
    /// Registered client name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    n: Option<String>,
}

/// What a client asks to register.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientMetadata {
    /// Human name.
    pub client_name: Option<String>,
    /// Redirect URIs the client will use.
    pub redirect_uris: Vec<String>,
    /// `software_id`, which names a peer link.
    pub software_id: Option<String>,
}

/// A registered client, rebuilt from its signed `client_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredClient {
    /// The signed identifier; a secret because it is an unauthenticated bearer of metadata.
    pub client_id: SecretValue,
    /// Human name.
    pub name: String,
    /// Redirect URIs the client registered.
    pub redirect_uris: Vec<String>,
    /// Whether this is a peer link.
    pub peer_link: bool,
}

/// A client's authorization request, as it arrives on `/oauth/mcp/authorize`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorizationRequest {
    /// The signed client id.
    pub client_id: String,
    /// Where the code will be sent.
    pub redirect_uri: String,
    /// PKCE challenge.
    pub code_challenge: String,
    /// PKCE challenge method; only `S256` is accepted.
    pub code_challenge_method: Option<String>,
    /// Opaque client state, echoed back.
    pub state: Option<String>,
    /// Requested scopes, which never widen the approval.
    pub scope: Option<String>,
    /// RFC 8707 resource, when the client names one.
    pub resource: Option<String>,
}

/// An authorization request already checked against its client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedAuthorization {
    /// The verified client.
    pub client: RegisteredClient,
    /// Where the code will be sent.
    pub redirect_uri: String,
    /// PKCE challenge.
    pub code_challenge: String,
    /// Opaque client state, echoed back.
    pub state: Option<String>,
    /// Resource the code is bound to, when the request named one.
    pub resource: Option<String>,
}

/// An approved authorization, holding the one-time code.
#[derive(Debug, Clone)]
pub struct ApprovedAuthorization {
    /// The code to send back through the redirect.
    pub code: SecretValue,
    /// Where to send it.
    pub redirect_uri: String,
    /// What the person approved.
    pub access: AuthMcpClientAccess,
    /// Opaque client state, echoed back.
    pub state: Option<String>,
    /// When the code stops working.
    pub expires_at: DateTime<Utc>,
}

/// A token request, as it arrives on `/oauth/mcp/token`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenRequest<'a> {
    /// Must be `authorization_code`.
    pub grant_type: &'a str,
    /// The code from the redirect.
    pub code: &'a str,
    /// The same redirect URI the code was issued for.
    pub redirect_uri: &'a str,
    /// The client that made the request.
    pub client_id: &'a str,
    /// The PKCE verifier.
    pub code_verifier: &'a str,
    /// The RFC 8707 resource, which must match the one the code was issued for.
    pub resource: Option<&'a str>,
}

impl<'a> TokenRequest<'a> {
    /// An authorization-code exchange.
    pub fn new(
        code: &'a str,
        redirect_uri: &'a str,
        client_id: &'a str,
        code_verifier: &'a str,
    ) -> Self {
        Self {
            grant_type: GRANT_TYPE_AUTHORIZATION_CODE,
            code,
            redirect_uri,
            client_id,
            code_verifier,
            resource: None,
        }
    }

    /// Binds the exchange to the resource the code was issued for.
    #[must_use]
    pub fn with_resource(mut self, resource: &'a str) -> Self {
        self.resource = Some(resource);
        self
    }
}

/// An issued MCP access token.
#[derive(Debug, Clone)]
pub struct AccessTokenGrant {
    /// The bearer token.
    pub access_token: SecretValue,
    /// Always [`TOKEN_TYPE_BEARER`].
    pub token_type: &'static str,
    /// Lifetime in seconds.
    pub expires_in: i64,
    /// Granted scopes, space-separated, as an OAuth response states them.
    pub scope: String,
    /// The access level the person approved.
    pub access: AuthMcpClientAccess,
}

/// What a verified MCP access token says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpOAuthTokenClaims {
    /// Always [`MCP_CLIENT_SUBJECT`].
    pub subject: String,
    /// The granted access level.
    pub access: AuthMcpClientAccess,
    /// The granted scopes.
    pub scopes: ScopeSet,
    /// When the token stops working.
    pub expires_at: DateTime<Utc>,
    /// The token id.
    pub token_id: String,
    /// Whether this token was issued to a registered peer-link client.
    pub peer_link: bool,
    /// Registered client name, when present in the token.
    pub client_name: Option<String>,
}

/// The MCP authorization server.
#[derive(Debug)]
pub struct McpOAuthService {
    signing: AuthSigningKey,
    /// Codes already redeemed, mapped to the Unix second they stop mattering.
    spent_codes: Mutex<HashMap<String, i64>>,
    /// Revoked access tokens, keyed by both `token_id` and raw token SHA-256 hex.
    revoked_tokens: Mutex<HashSet<String>>,
}

impl McpOAuthService {
    /// Builds the service around a signing key that survives restarts.
    pub fn new(signing: AuthSigningKey) -> Self {
        Self {
            signing,
            spent_codes: Mutex::new(HashMap::new()),
            revoked_tokens: Mutex::new(HashSet::new()),
        }
    }

    /// Registers a client without storing anything.
    ///
    /// The returned `client_id` is the client's metadata plus a signature, so an unauthenticated
    /// caller cannot grow server state by registering a million clients.
    pub fn register_client(&self, metadata: &ClientMetadata) -> RuntimeResult<RegisteredClient> {
        let name = metadata
            .client_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(DEFAULT_CLIENT_NAME)
            .chars()
            .take(MAX_CLIENT_NAME_LENGTH)
            .collect::<String>();
        if metadata.redirect_uris.is_empty() || metadata.redirect_uris.len() > MAX_REDIRECT_URIS {
            return Err(RuntimeError::InvalidInput(format!(
                "a client must register between 1 and {MAX_REDIRECT_URIS} redirect URIs"
            )));
        }
        for redirect_uri in &metadata.redirect_uris {
            validate_redirect_uri(redirect_uri)?;
        }
        let peer_link = metadata.software_id.as_deref() == Some(PEER_LINK_SOFTWARE_ID);
        let payload = ClientIdPayload {
            v: 1,
            n: name.clone(),
            r: metadata.redirect_uris.clone(),
            p: peer_link,
        };
        let client_id = self.sign_payload("mcp-client-id", &payload)?;
        Ok(RegisteredClient {
            client_id: SecretValue::new(client_id),
            name,
            redirect_uris: metadata.redirect_uris.clone(),
            peer_link,
        })
    }

    /// Rebuilds a client from its signed `client_id`, refusing anything this server did not sign.
    pub fn client_from_id(&self, client_id: &str) -> RuntimeResult<RegisteredClient> {
        let payload: ClientIdPayload =
            self.verify_payload("mcp-client-id", client_id)
                .ok_or_else(|| {
                    RuntimeError::Unauthorized(
                        "the client id is not one this environment signed".to_owned(),
                    )
                })?;
        if payload.v != 1 {
            return Err(RuntimeError::Unauthorized(
                "the client id was written by another protocol version".to_owned(),
            ));
        }
        Ok(RegisteredClient {
            client_id: SecretValue::new(client_id.to_owned()),
            name: payload.n,
            redirect_uris: payload.r,
            peer_link: payload.p,
        })
    }

    /// Checks an authorization request against its client and its PKCE challenge.
    pub fn validate_authorization(
        &self,
        request: &AuthorizationRequest,
        expected_resource: Option<&str>,
    ) -> RuntimeResult<VerifiedAuthorization> {
        let client = self.client_from_id(&request.client_id)?;
        if !client
            .redirect_uris
            .iter()
            .any(|registered| redirect_matches(registered, &request.redirect_uri))
        {
            return Err(RuntimeError::InvalidInput(
                "the redirect URI is not one this client registered".to_owned(),
            ));
        }
        if request.code_challenge_method.as_deref() != Some(CODE_CHALLENGE_METHOD_S256) {
            return Err(RuntimeError::InvalidInput(
                "PKCE with code_challenge_method=S256 is required".to_owned(),
            ));
        }
        if !is_valid_code_challenge(&request.code_challenge) {
            return Err(RuntimeError::InvalidInput(
                "the PKCE challenge is not a 43-character S256 digest".to_owned(),
            ));
        }
        if let (Some(expected), Some(presented)) = (expected_resource, request.resource.as_deref())
            && presented != expected
        {
            return Err(RuntimeError::InvalidInput(
                "the request names another resource".to_owned(),
            ));
        }
        Ok(VerifiedAuthorization {
            client,
            redirect_uri: request.redirect_uri.clone(),
            code_challenge: request.code_challenge.clone(),
            state: request.state.clone(),
            resource: request.resource.clone(),
        })
    }

    /// Approves a verified request at `access`, minting the one-time code.
    ///
    /// The person grants read-only access or a runtime-mode ceiling; the scopes that follow are
    /// [`mcp_client_scopes`] for that level, never the client's requested list.
    pub fn approve(
        &self,
        authorization: &VerifiedAuthorization,
        access: AuthMcpClientAccess,
        now: DateTime<Utc>,
    ) -> RuntimeResult<ApprovedAuthorization> {
        let expires_at = now + code_ttl()?;
        let payload = CodePayload {
            c: authorization.client.client_id.expose().to_owned(),
            r: authorization.redirect_uri.clone(),
            k: authorization.code_challenge.clone(),
            u: authorization.resource.clone(),
            a: access.as_str().to_owned(),
            i: now.timestamp(),
            x: expires_at.timestamp(),
            j: crate::keyring::random_hex(16),
        };
        let code = self.sign_payload("mcp-authorization-code", &payload)?;
        Ok(ApprovedAuthorization {
            code: SecretValue::new(code),
            redirect_uri: authorization.redirect_uri.clone(),
            access,
            state: authorization.state.clone(),
            expires_at,
        })
    }

    /// Redeems an authorization code for an access token.
    ///
    /// A presented code is spent even when a later check fails, matching RFC 6749 §4.1.2, so a
    /// stolen code cannot be retried by the attacker or the legitimate client.
    pub fn exchange_code(
        &self,
        request: &TokenRequest<'_>,
        now: DateTime<Utc>,
    ) -> RuntimeResult<AccessTokenGrant> {
        if request.grant_type != GRANT_TYPE_AUTHORIZATION_CODE {
            return Err(RuntimeError::InvalidInput(
                "unsupported_grant_type: only authorization_code is supported".to_owned(),
            ));
        }
        let client = self.client_from_id(request.client_id)?;
        let payload: CodePayload = self
            .verify_payload("mcp-authorization-code", request.code)
            .ok_or_else(|| invalid_grant("the authorization code is invalid or expired"))?;

        // Spend it first: an expired, mismatched, or PKCE-failing redemption has still spent the code.
        if !self.spend_code(&payload.j, now) {
            return Err(invalid_grant(
                "the authorization code is invalid or expired",
            ));
        }
        let expires_at = unix_seconds(payload.x)?;
        if is_expired(expires_at, now) {
            return Err(invalid_grant(
                "the authorization code is invalid or expired",
            ));
        }
        if payload.i > now.timestamp() + AUTHORIZATION_CODE_TTL_SECONDS {
            return Err(invalid_grant(
                "the authorization code was issued in the future",
            ));
        }
        if payload.c != request.client_id || payload.r != request.redirect_uri {
            return Err(invalid_grant(
                "the authorization code was issued to another client",
            ));
        }
        if payload.u.as_deref() != request.resource {
            return Err(invalid_grant(
                "the authorization code was issued for another resource",
            ));
        }
        if !verify_pkce_s256(request.code_verifier, &payload.k) {
            return Err(invalid_grant(
                "the PKCE verifier does not match the challenge",
            ));
        }

        let access = payload
            .a
            .parse::<AuthMcpClientAccess>()
            .map_err(|_| invalid_grant("the authorization code names an unknown access level"))?;
        let scopes: ScopeSet = mcp_client_scopes(access).into_iter().collect();
        let token_expires_at = now + token_ttl()?;
        let token_payload = TokenPayload {
            s: MCP_CLIENT_SUBJECT.to_owned(),
            a: access.as_str().to_owned(),
            g: scopes
                .iter()
                .map(|scope| scope.as_str().to_owned())
                .collect(),
            i: now.timestamp(),
            x: token_expires_at.timestamp(),
            j: crate::keyring::random_hex(16),
            p: client.peer_link,
            n: Some(client.name),
        };
        let access_token = self.sign_payload("mcp-access-token", &token_payload)?;
        Ok(AccessTokenGrant {
            access_token: SecretValue::new(access_token),
            token_type: TOKEN_TYPE_BEARER,
            expires_in: MCP_ACCESS_TOKEN_TTL_SECONDS,
            scope: format_scope_list(&scopes),
            access,
        })
    }

    /// Revokes an MCP access token so subsequent verification rejects it immediately.
    ///
    /// Only tokens signed by this server are recorded so unauthenticated callers on
    /// `/oauth/mcp/revoke` cannot grow revocation state with arbitrary strings.
    pub fn revoke_token(&self, token: &str, now: DateTime<Utc>) -> bool {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return false;
        }
        let Some(payload) = self.verify_payload::<TokenPayload>("mcp-access-token", trimmed) else {
            return false;
        };
        if payload.s != MCP_CLIENT_SUBJECT {
            return false;
        }
        if unix_seconds(payload.x).is_ok_and(|expires_at| is_expired(expires_at, now)) {
            return false;
        }
        let token_hash = hex::encode(sha256(trimmed.as_bytes()));
        let mut revoked = self.revoked_tokens.lock();
        let inserted_id = revoked.insert(payload.j);
        let inserted_hash = revoked.insert(token_hash);
        inserted_id || inserted_hash
    }

    /// Verifies an MCP access token and returns what it grants.
    pub fn verify_access_token(
        &self,
        token: &str,
        now: DateTime<Utc>,
    ) -> RuntimeResult<McpOAuthTokenClaims> {
        let trimmed = token.trim();
        let payload: TokenPayload = self
            .verify_payload("mcp-access-token", trimmed)
            .ok_or_else(|| {
                RuntimeError::Unauthorized("the access token is not valid".to_owned())
            })?;
        if payload.s != MCP_CLIENT_SUBJECT {
            return Err(RuntimeError::Unauthorized(
                "the access token carries another subject".to_owned(),
            ));
        }
        let token_hash = hex::encode(sha256(trimmed.as_bytes()));
        {
            let revoked = self.revoked_tokens.lock();
            if revoked.contains(&payload.j) || revoked.contains(&token_hash) {
                return Err(RuntimeError::Unauthorized(
                    "the access token has been revoked".to_owned(),
                ));
            }
        }
        let expires_at = unix_seconds(payload.x)?;
        if is_expired(expires_at, now) {
            return Err(RuntimeError::Unauthorized(
                "the access token has expired".to_owned(),
            ));
        }
        let access = payload.a.parse::<AuthMcpClientAccess>().map_err(|_| {
            RuntimeError::Unauthorized("the access token names an unknown access level".to_owned())
        })?;
        let scopes = payload
            .g
            .iter()
            .filter_map(|name| name.parse().ok())
            .collect::<ScopeSet>();
        Ok(McpOAuthTokenClaims {
            subject: payload.s,
            access,
            scopes,
            expires_at,
            token_id: payload.j,
            peer_link: payload.p,
            client_name: payload.n,
        })
    }

    /// The signed, dotted form of `payload` in `domain`, or an error when signing fails.
    fn sign_payload<T: Serialize>(&self, domain: &str, payload: &T) -> RuntimeResult<String> {
        let json = serde_json::to_vec(payload)?;
        let body = super::base64url_encode(json);
        let signature = self
            .signing
            .sign_base64url(&domain_message(domain, body.as_bytes()))?;
        Ok(format!("{body}.{signature}"))
    }

    /// Recovers a payload this server signed in `domain`, or `None`.
    fn verify_payload<T: serde::de::DeserializeOwned>(
        &self,
        domain: &str,
        value: &str,
    ) -> Option<T> {
        let (body, signature, extra) = split_once_two(value)?;
        if extra.is_some() {
            return None;
        }
        if !self
            .signing
            .verify_base64url(&domain_message(domain, body.as_bytes()), signature)
            .ok()?
        {
            return None;
        }
        let bytes = super::base64url_decode(body).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Records a code as spent, returning `false` when it already was.
    fn spend_code(&self, code_id: &str, now: DateTime<Utc>) -> bool {
        let mut spent = self.spent_codes.lock();
        let prune_before = now.timestamp() - AUTHORIZATION_CODE_TTL_SECONDS;
        spent.retain(|_, issued_at| *issued_at > prune_before);
        match spent.entry(code_id.to_owned()) {
            Entry::Occupied(_) => false,
            Entry::Vacant(slot) => {
                slot.insert(now.timestamp());
                true
            }
        }
    }
}

/// A PKCE challenge for `verifier`: base64url SHA-256 of the verifier.
pub fn pkce_challenge_s256(verifier: &str) -> String {
    super::base64url_encode(sha256(verifier.as_bytes()))
}

/// Whether `verifier` hashes to `challenge`.
///
/// The comparison is constant time, and a verifier outside the RFC 7636 shape is refused before it
/// is hashed at all.
pub fn verify_pkce_s256(verifier: &str, challenge: &str) -> bool {
    if !is_valid_code_verifier(verifier) || !is_valid_code_challenge(challenge) {
        return false;
    }
    use subtle::ConstantTimeEq as _;
    let computed = pkce_challenge_s256(verifier);
    computed.as_bytes().ct_eq(challenge.as_bytes()).into()
}

/// Whether `verifier` matches RFC 7636's `[A-Za-z0-9\-._~]{43,128}`.
pub fn is_valid_code_verifier(verifier: &str) -> bool {
    let length = verifier.len();
    (43..=128).contains(&length)
        && verifier.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '.' | '_' | '~')
        })
}

/// Whether `challenge` is a base64url-encoded SHA-256 digest: exactly 43 characters.
pub fn is_valid_code_challenge(challenge: &str) -> bool {
    challenge.len() == 43
        && challenge
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
}

/// Whether a presented redirect URI matches a registered one.
///
/// Loopback redirects ignore the port, as RFC 8252 §7.3 requires for native apps; everything else
/// matches exactly.
pub fn redirect_matches(registered: &str, presented: &str) -> bool {
    let (Ok(registered), Ok(presented)) = (url::Url::parse(registered), url::Url::parse(presented))
    else {
        return false;
    };
    if registered.fragment().is_some() || presented.fragment().is_some() {
        return false;
    }
    if is_loopback_host(registered.host_str()) || is_loopback_host(presented.host_str()) {
        return registered.scheme() == presented.scheme()
            && registered.host_str() == presented.host_str()
            && registered.path() == presented.path()
            && registered.query() == presented.query();
    }
    registered.as_str() == presented.as_str()
}

fn validate_redirect_uri(raw: &str) -> RuntimeResult<()> {
    if raw.len() > MAX_REDIRECT_URI_LENGTH {
        return Err(RuntimeError::InvalidInput(
            "a redirect URI is longer than this server accepts".to_owned(),
        ));
    }
    if raw.contains('#') {
        return Err(RuntimeError::InvalidInput(
            "a redirect URI cannot carry a fragment".to_owned(),
        ));
    }
    let parsed = url::Url::parse(raw).map_err(|_| {
        RuntimeError::InvalidInput("a redirect URI is not an absolute URL".to_owned())
    })?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(RuntimeError::InvalidInput(
            "a redirect URI cannot carry credentials".to_owned(),
        ));
    }
    let allowed = parsed.scheme() == "https"
        || (parsed.scheme() == "http" && is_loopback_host(parsed.host_str()));
    if !allowed {
        return Err(RuntimeError::InvalidInput(
            "redirect URIs must be https, or http on localhost, 127.0.0.1 or [::1]".to_owned(),
        ));
    }
    Ok(())
}

fn is_loopback_host(host: Option<&str>) -> bool {
    matches!(host, Some("localhost" | "127.0.0.1" | "::1" | "[::1]"))
}

fn domain_message(domain: &str, body: &[u8]) -> Vec<u8> {
    let mut message = Vec::with_capacity(domain.len() + 1 + body.len());
    message.extend_from_slice(domain.as_bytes());
    message.push(b'.');
    message.extend_from_slice(body);
    message
}

fn split_once_two(value: &str) -> Option<(&str, &str, Option<&str>)> {
    let mut parts = value.splitn(3, '.');
    let body = parts.next().filter(|part| !part.is_empty())?;
    let signature = parts.next().filter(|part| !part.is_empty())?;
    Some((body, signature, parts.next()))
}

fn code_ttl() -> RuntimeResult<TimeDelta> {
    TimeDelta::try_seconds(AUTHORIZATION_CODE_TTL_SECONDS).ok_or_else(|| {
        RuntimeError::Internal("the authorization code lifetime is out of range".to_owned())
    })
}

fn token_ttl() -> RuntimeResult<TimeDelta> {
    TimeDelta::try_seconds(MCP_ACCESS_TOKEN_TTL_SECONDS).ok_or_else(|| {
        RuntimeError::Internal("the access token lifetime is out of range".to_owned())
    })
}

fn unix_seconds(seconds: i64) -> RuntimeResult<DateTime<Utc>> {
    DateTime::from_timestamp(seconds, 0)
        .ok_or_else(|| RuntimeError::Internal(format!("{seconds} is not a representable instant")))
}

fn invalid_grant(detail: &str) -> RuntimeError {
    RuntimeError::Unauthorized(format!("invalid_grant: {detail}"))
}
