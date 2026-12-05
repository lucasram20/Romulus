//! Linked peer environments: the local record, its secret, and the rules a forwarded call obeys.

use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use chrono::{DateTime, TimeDelta, Utc};
use parking_lot::Mutex;
use rom_protocol::AuthMcpClientAccess;
use rom_storage::StorageEngine;
use rom_storage::stores::peer_links::{self as peer_store, PeerLink};

use crate::error::{RuntimeError, RuntimeResult};
use crate::keyring::{SecretStore, SecretValue, random_token};

use super::fence::{LinkOrigin, is_full_access};

/// Header a forwarded call states its mode ceiling in.
pub const MODE_LIMIT_HEADER: &str = "T3-Mode-Limit";

/// Prefix of the keyring entry holding a link's bearer token.
pub const PEER_LINK_SECRET_PREFIX: &str = "peer-link-";

/// How long a one-time client pairing code stays redeemable, in seconds.
pub const PEER_CLIENT_PAIRING_TTL_SECONDS: i64 = 180;

/// How long a new link lives by default, in seconds.
pub const DEFAULT_PEER_LINK_TTL_SECONDS: i64 = 30 * 24 * 60 * 60;

/// One linked environment as this environment sees it: no secret, ever.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerLinkRecord {
    /// The peer's environment id.
    pub environment_id: String,
    /// Human label shown in the UI.
    pub label: String,
    /// The access level the peer granted.
    pub access: AuthMcpClientAccess,
    /// Candidate base URLs, in the order the peer offered them.
    pub urls: Vec<String>,
    /// When the link was made.
    pub linked_at: DateTime<Utc>,
    /// When the link expires.
    pub expires_at: DateTime<Utc>,
    /// When the peer was last reached.
    pub last_reached_at: Option<DateTime<Utc>>,
    /// The last reachability failure.
    pub last_error: Option<String>,
    /// Whether the link is fenced off and must be re-established.
    pub fenced: bool,
    /// The keyring entry name the bearer token lives in.
    pub secret_name: String,
}

impl PeerLinkRecord {
    /// Whether the link may be used at `now`.
    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        !self.fenced && self.expires_at > now
    }

    /// Whether this link may mint a one-time client pairing.
    ///
    /// Only a full-access link may: its agents can already run the environment's own CLI, so the
    /// narrower rule would protect nothing.
    pub fn may_mint_client_pairing(&self, now: DateTime<Utc>) -> bool {
        self.is_active(now) && is_full_access(self.access)
    }

    /// The `linkOrigin` a thread this link starts carries.
    pub fn link_origin(&self, session_id: &str) -> Option<LinkOrigin> {
        if is_full_access(self.access) {
            return None;
        }
        Some(LinkOrigin {
            environment_id: self.environment_id.clone(),
            session_id: session_id.to_owned(),
        })
    }
}

/// A request to record (or refresh) a link.
#[derive(Debug, Clone)]
pub struct UpsertPeerLink {
    /// The peer's environment id.
    pub environment_id: String,
    /// Human label.
    pub label: String,
    /// The access level the peer granted.
    pub access: AuthMcpClientAccess,
    /// Candidate base URLs.
    pub urls: Vec<String>,
    /// The peer's bearer token. Stored in the secret store, never in the row.
    pub credential: Option<SecretValue>,
    /// How long the link lives.
    pub ttl_seconds: Option<i64>,
}

impl UpsertPeerLink {
    /// A link at `access` with no credential yet.
    pub fn new(
        environment_id: impl Into<String>,
        label: impl Into<String>,
        access: AuthMcpClientAccess,
        urls: Vec<String>,
    ) -> Self {
        Self {
            environment_id: environment_id.into(),
            label: label.into(),
            access,
            urls,
            credential: None,
            ttl_seconds: None,
        }
    }

    /// Attaches the peer's bearer token.
    #[must_use]
    pub fn with_credential(mut self, credential: SecretValue) -> Self {
        self.credential = Some(credential);
        self
    }
}

/// A one-time pairing code a full-access link may mint on the linked environment.
#[derive(Debug, Clone)]
pub struct PeerClientPairing {
    /// The code handed to the person.
    pub pairing_code: SecretValue,
    /// The environment the code pairs with.
    pub environment_id: String,
    /// When the code stops working.
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
struct PairingRecord {
    environment_id: String,
    expires_at: DateTime<Utc>,
}

/// The local record of every linked environment.
pub struct PeerLinkManager {
    storage: StorageEngine,
    secrets: Arc<dyn SecretStore>,
    pairings: Mutex<HashMap<String, PairingRecord>>,
}

impl fmt::Debug for PeerLinkManager {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PeerLinkManager")
            .field("secrets", &self.secrets)
            .finish_non_exhaustive()
    }
}

impl PeerLinkManager {
    /// Builds the manager over a database and a secret store.
    pub fn new(storage: StorageEngine, secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            storage,
            secrets,
            pairings: Mutex::new(HashMap::new()),
        }
    }

    /// The secret store links keep their bearer tokens in.
    pub fn secrets(&self) -> &Arc<dyn SecretStore> {
        &self.secrets
    }

    /// Records a link, storing its credential separately from the row.
    pub fn upsert(
        &self,
        request: &UpsertPeerLink,
        now: DateTime<Utc>,
    ) -> RuntimeResult<PeerLinkRecord> {
        validate_environment_id(&request.environment_id)?;
        let urls = request
            .urls
            .iter()
            .map(|url| validate_peer_url(url))
            .collect::<RuntimeResult<Vec<_>>>()?;
        if urls.is_empty() {
            return Err(RuntimeError::InvalidInput(
                "a peer link needs at least one URL".to_owned(),
            ));
        }
        let ttl = request.ttl_seconds.unwrap_or(DEFAULT_PEER_LINK_TTL_SECONDS);
        if ttl <= 0 {
            return Err(RuntimeError::InvalidInput(
                "a peer link must live for a positive number of seconds".to_owned(),
            ));
        }
        let expires_at = now + seconds(ttl)?;
        let secret_name = format!("{PEER_LINK_SECRET_PREFIX}{}", request.environment_id);
        if let Some(credential) = request.credential.as_ref() {
            self.secrets.set(&secret_name, credential)?;
        }
        let urls_json = serde_json::to_string(&urls)?;
        let label = if request.label.trim().is_empty() {
            request.environment_id.clone()
        } else {
            request.label.trim().to_owned()
        };
        // Refreshing a link keeps its reachability history; only a real reach updates it.
        let existing = self
            .storage
            .read(|connection| peer_store::find_link(connection, &request.environment_id))?;
        let last_reached_at = existing
            .as_ref()
            .and_then(|row| row.last_reached_at.clone());
        let last_error = existing.and_then(|row| row.last_error);
        let row = PeerLink {
            environment_id: request.environment_id.clone(),
            secret_name,
            label,
            urls_json,
            access: request.access.as_str().to_owned(),
            linked_at: crate::auth::iso8601(now),
            expires_at: crate::auth::iso8601(expires_at),
            last_reached_at,
            last_error,
            fenced: false,
        };
        self.storage
            .write(|connection| peer_store::upsert_link(connection, &row))?;
        self.get(&request.environment_id)?.ok_or_else(|| {
            RuntimeError::Internal("the peer link disappeared after it was written".to_owned())
        })
    }

    /// Every link, newest first.
    pub fn list(&self) -> RuntimeResult<Vec<PeerLinkRecord>> {
        let rows = self.storage.read(peer_store::list_links)?;
        rows.into_iter().map(PeerLinkRecord::try_from).collect()
    }

    /// The links that are neither fenced nor expired at `now`.
    pub fn list_active(&self, now: DateTime<Utc>) -> RuntimeResult<Vec<PeerLinkRecord>> {
        let rows = self.storage.read(|connection| {
            peer_store::list_active_links(connection, &crate::auth::iso8601(now))
        })?;
        rows.into_iter().map(PeerLinkRecord::try_from).collect()
    }

    /// One link.
    pub fn get(&self, environment_id: &str) -> RuntimeResult<Option<PeerLinkRecord>> {
        let row = self
            .storage
            .read(|connection| peer_store::find_link(connection, environment_id))?;
        row.map(PeerLinkRecord::try_from).transpose()
    }

    /// The peer's bearer token, for the one caller that is about to send it.
    pub fn credential(&self, environment_id: &str) -> RuntimeResult<Option<SecretValue>> {
        let Some(link) = self.get(environment_id)? else {
            return Ok(None);
        };
        self.secrets.get(&link.secret_name)
    }

    /// Forgets a link and its credential.
    pub fn remove(&self, environment_id: &str) -> RuntimeResult<()> {
        let Some(link) = self.get(environment_id)? else {
            return Err(RuntimeError::NotFound(format!(
                "no peer link to `{environment_id}`"
            )));
        };
        self.storage
            .write(|connection| peer_store::delete_link(connection, environment_id))?;
        self.secrets.delete(&link.secret_name)?;
        Ok(())
    }

    /// Records a successful reach, clearing the previous failure.
    pub fn mark_reached(&self, environment_id: &str, at: DateTime<Utc>) -> RuntimeResult<()> {
        let changed = self.storage.write(|connection| {
            peer_store::record_reachable(connection, environment_id, &crate::auth::iso8601(at))
        })?;
        if !changed {
            return Err(RuntimeError::NotFound(format!(
                "no peer link to `{environment_id}`"
            )));
        }
        Ok(())
    }

    /// Records a failed reach.
    pub fn mark_error(&self, environment_id: &str, message: &str) -> RuntimeResult<()> {
        let changed = self.storage.write(|connection| {
            peer_store::record_unreachable(connection, environment_id, message)
        })?;
        if !changed {
            return Err(RuntimeError::NotFound(format!(
                "no peer link to `{environment_id}`"
            )));
        }
        Ok(())
    }

    /// Fences a link so no transport retries it until the user re-establishes it.
    pub fn set_fenced(&self, environment_id: &str, fenced: bool) -> RuntimeResult<()> {
        let changed = self
            .storage
            .write(|connection| peer_store::set_fenced(connection, environment_id, fenced))?;
        if !changed {
            return Err(RuntimeError::NotFound(format!(
                "no peer link to `{environment_id}`"
            )));
        }
        Ok(())
    }

    /// Mints a one-time client pairing, which only a full-access link may do.
    pub fn mint_peer_client_pairing(
        &self,
        environment_id: &str,
        now: DateTime<Utc>,
    ) -> RuntimeResult<PeerClientPairing> {
        let Some(link) = self.get(environment_id)? else {
            return Err(RuntimeError::NotFound(format!(
                "no peer link to `{environment_id}`"
            )));
        };
        if link.fenced {
            return Err(RuntimeError::Forbidden(
                "the peer link is fenced and must be re-established".to_owned(),
            ));
        }
        if link.expires_at <= now {
            return Err(RuntimeError::Forbidden(
                "the peer link has expired".to_owned(),
            ));
        }
        if !is_full_access(link.access) {
            return Err(RuntimeError::Forbidden(
                "only a full-access peer link may mint a client pairing".to_owned(),
            ));
        }
        let expires_at = now + seconds(PEER_CLIENT_PAIRING_TTL_SECONDS)?;
        let code = SecretValue::new(random_token(32));
        let key = crate::auth::base64url_encode(crate::auth::sha256(code.expose().as_bytes()));
        let mut pairings = self.pairings.lock();
        pairings.retain(|_, record| record.expires_at > now);
        pairings.insert(
            key,
            PairingRecord {
                environment_id: link.environment_id.clone(),
                expires_at,
            },
        );
        Ok(PeerClientPairing {
            pairing_code: code,
            environment_id: link.environment_id,
            expires_at,
        })
    }

    /// Spends a one-time pairing code, returning the environment it pairs with.
    pub fn consume_peer_client_pairing(
        &self,
        pairing_code: &str,
        now: DateTime<Utc>,
    ) -> RuntimeResult<String> {
        let key =
            crate::auth::base64url_encode(crate::auth::sha256(pairing_code.trim().as_bytes()));
        let record = {
            let mut pairings = self.pairings.lock();
            pairings.remove(&key)
        };
        let Some(record) = record else {
            return Err(RuntimeError::Unauthorized(
                "the pairing code is unknown or already used".to_owned(),
            ));
        };
        if record.expires_at <= now {
            return Err(RuntimeError::Unauthorized(
                "the pairing code has expired".to_owned(),
            ));
        }
        Ok(record.environment_id)
    }
}

impl TryFrom<PeerLink> for PeerLinkRecord {
    type Error = RuntimeError;

    fn try_from(row: PeerLink) -> Result<Self, Self::Error> {
        let access = AuthMcpClientAccess::from_str(&row.access).unwrap_or_else(|error| {
            // An access level this build cannot read must never widen the link.
            tracing::warn!(%error, environment_id = %row.environment_id, "unknown peer access level; narrowing to read-only");
            AuthMcpClientAccess::ReadOnly
        });
        let urls = serde_json::from_str::<Vec<String>>(&row.urls_json).unwrap_or_else(|error| {
            tracing::warn!(%error, environment_id = %row.environment_id, "unreadable peer URLs");
            Vec::new()
        });
        Ok(Self {
            environment_id: row.environment_id,
            label: row.label,
            access,
            urls,
            linked_at: crate::auth::parse_iso8601(&row.linked_at, "peer link creation time")?,
            expires_at: crate::auth::parse_iso8601(&row.expires_at, "peer link expiry")?,
            last_reached_at: row
                .last_reached_at
                .as_deref()
                .map(|value| crate::auth::parse_iso8601(value, "peer link reach time"))
                .transpose()?,
            last_error: row.last_error,
            fenced: row.fenced,
            secret_name: row.secret_name,
        })
    }
}

/// Narrows a calling agent's modes to a link's approved access.
///
/// The result is always the narrower of the two, so forwarding a call can only ever reduce what the
/// receiving environment permits.
pub fn intersect_mode_ceiling(
    caller_mode: AuthMcpClientAccess,
    link_access: AuthMcpClientAccess,
) -> AuthMcpClientAccess {
    caller_mode.min(link_access)
}

/// How a forwarded call asks the receiving environment to run it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum InteractionMode {
    /// Run the turn.
    #[default]
    Default,
    /// Plan before running.
    Plan,
}

impl InteractionMode {
    /// The mode as it appears in the header.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Plan => "plan",
        }
    }
}

/// The `t3-mode-limit` header a forwarded call carries: the narrowed ceiling and the interaction mode.
pub fn mode_limit_header(
    caller_mode: AuthMcpClientAccess,
    link_access: AuthMcpClientAccess,
    interaction: InteractionMode,
) -> (&'static str, String) {
    let ceiling = intersect_mode_ceiling(caller_mode, link_access);
    (
        MODE_LIMIT_HEADER,
        format!("{}/{}", ceiling.as_str(), interaction.as_str()),
    )
}

/// Namespaces an idempotency key by its caller.
///
/// Every caller on the linking side shares one session on the receiving side, so raw keys from two
/// agents would collide and one agent's retry could answer another's request.
pub fn namespace_idempotency_key(caller_namespace: &str, raw_key: &str) -> String {
    let mut message = Vec::with_capacity(caller_namespace.len() + raw_key.len() + 1);
    message.extend_from_slice(caller_namespace.as_bytes());
    message.push(0);
    message.extend_from_slice(raw_key.as_bytes());
    hex::encode(crate::auth::sha256(&message))
}

fn validate_environment_id(environment_id: &str) -> RuntimeResult<()> {
    let trimmed = environment_id.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err(RuntimeError::InvalidInput(
            "a peer environment id must be between 1 and 128 bytes".to_owned(),
        ));
    }
    if !trimmed
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.'))
    {
        return Err(RuntimeError::InvalidInput(
            "a peer environment id may hold only ASCII letters, digits, `-`, `_` and `.`"
                .to_owned(),
        ));
    }
    Ok(())
}

/// Accepts a candidate URL a peer offered, refusing credentials, fragments, and plaintext beyond
/// loopback.
pub fn validate_peer_url(raw: &str) -> RuntimeResult<String> {
    let parsed = url::Url::parse(raw.trim())
        .map_err(|_| RuntimeError::InvalidInput("a peer URL must be an absolute URL".to_owned()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(RuntimeError::InvalidInput(
            "a peer URL must be http or https".to_owned(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(RuntimeError::InvalidInput(
            "a peer URL cannot carry credentials".to_owned(),
        ));
    }
    if parsed.fragment().is_some() {
        return Err(RuntimeError::InvalidInput(
            "a peer URL cannot carry a fragment".to_owned(),
        ));
    }
    let loopback = crate::remote::endpoint::is_loopback_host(parsed.host_str());
    if parsed.scheme() == "http" && !loopback {
        return Err(RuntimeError::InvalidInput(
            "a peer URL outside loopback must use https".to_owned(),
        ));
    }
    Ok(parsed.to_string().trim_end_matches('/').to_owned())
}

fn seconds(count: i64) -> RuntimeResult<TimeDelta> {
    TimeDelta::try_seconds(count).ok_or_else(|| {
        RuntimeError::Internal(format!("{count} seconds is not a representable duration"))
    })
}
