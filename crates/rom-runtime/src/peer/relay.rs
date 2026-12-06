//! Read-only peer thread relay: proxies a linked environment's thread stream, history pages, and
//! turn items over the peer's own HTTP/SSE routes.
//!
//! Credentials never leave before the target proves its identity: every request verifies the
//! candidate route through [`crate::remote::routes::verify_route_identity`] (which also refuses
//! HTTPS-to-HTTP downgrades and never falls back to loopback) before sending the peer link's
//! bearer token. Only the three read-only thread routes are allowed, and HTTP redirects are
//! disabled so a peer cannot bounce a credential onto another origin or scheme.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde::Deserialize;

use crate::error::{RuntimeError, RuntimeResult};
use crate::keyring::SecretValue;
use crate::remote::routes::{
    CredentialTransport, RouteTarget, VerifiedRoute, verify_route_identity,
};

use super::links::{PeerLinkManager, PeerLinkRecord};

/// Read-only Server-Sent Events route serving a thread snapshot followed by live items.
pub const PEER_LINK_THREAD_STREAM_ROUTE: &str = "/api/links/thread/stream";

/// Read-only JSON route serving turns before a snapshot's window.
pub const PEER_LINK_THREAD_HISTORY_ROUTE: &str = "/api/links/thread/history";

/// Read-only JSON route serving one turn item in full.
pub const PEER_LINK_THREAD_ITEM_ROUTE: &str = "/api/links/thread/item";

/// Response header a peer returns when it renews a link's expiry on use.
pub const LINK_EXPIRES_AT_HEADER: &str = "t3-link-expires-at";

/// Default connect/header timeout for non-streaming relay requests, in seconds.
pub const DEFAULT_RELAY_TIMEOUT_SECONDS: u64 = 15;

/// Encodes the query string for a peer-link thread read (`thread=<thread_id>` plus any extra
/// key/value parameters such as `cursor` or `item`).
pub fn thread_query(thread_id: &str, extra: &[(&str, &str)]) -> String {
    let Ok(mut scratch) = url::Url::parse("https://peer.invalid/") else {
        return String::new();
    };
    {
        let mut pairs = scratch.query_pairs_mut();
        pairs.append_pair("thread", thread_id);
        for (key, value) in extra {
            pairs.append_pair(key, value);
        }
    }
    scratch.query().unwrap_or_default().to_owned()
}

/// A read-only HTTP or SSE payload fetched from a verified peer environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayResponse {
    /// HTTP status code returned by the peer.
    pub status: u16,
    /// `Content-Type` header returned by the peer, when present.
    pub content_type: Option<String>,
    /// Raw response body (JSON document or SSE transcript).
    pub body: Bytes,
    /// Verified peer origin (`scheme://host[:port]`) that served this response.
    pub verified_origin: String,
    /// Renewed link expiry reported by the peer in `t3-link-expires-at`, when present.
    pub renewed_expires_at: Option<DateTime<Utc>>,
}

impl RelayResponse {
    /// Decodes the response body as JSON.
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> RuntimeResult<T> {
        serde_json::from_slice(&self.body).map_err(RuntimeError::Json)
    }

    /// Views the response body as UTF-8 text.
    pub fn text(&self) -> RuntimeResult<&str> {
        std::str::from_utf8(&self.body).map_err(|error| {
            RuntimeError::Http(format!("peer relay response was not valid UTF-8: {error}"))
        })
    }

    /// Whether the peer declared `text/event-stream`.
    pub fn is_event_stream(&self) -> bool {
        self.content_type
            .as_deref()
            .is_some_and(|value| value.to_ascii_lowercase().starts_with("text/event-stream"))
    }

    /// Extracts the `data:` payloads from a buffered Server-Sent Events body, ignoring comments
    /// (such as heartbeats) and blank separators.
    pub fn sse_data_frames(&self) -> RuntimeResult<Vec<String>> {
        let text = self.text()?;
        let mut frames = Vec::new();
        let mut current = Vec::new();

        for raw_line in text.split('\n') {
            let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            if line.is_empty() {
                if !current.is_empty() {
                    frames.push(current.join("\n"));
                    current.clear();
                }
                continue;
            }
            if line.starts_with(':') {
                continue;
            }
            if let Some(rest) = line.strip_prefix("data:") {
                let value = rest.strip_prefix(' ').unwrap_or(rest);
                current.push(value.to_owned());
            }
        }
        if !current.is_empty() {
            frames.push(current.join("\n"));
        }

        Ok(frames)
    }
}

#[derive(Debug, Deserialize)]
struct RefusalBody {
    error: String,
}

/// Read-only HTTP/JSON/SSE proxy for linked environments' threads.
#[derive(Clone)]
pub struct PeerThreadRelay {
    links: Arc<PeerLinkManager>,
    client: reqwest::Client,
    required_transport: Option<CredentialTransport>,
}

impl fmt::Debug for PeerThreadRelay {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PeerThreadRelay")
            .field("links", &self.links)
            .field("required_transport", &self.required_transport)
            .finish_non_exhaustive()
    }
}

impl PeerThreadRelay {
    /// Builds a relay backed by `links` using a rustls `reqwest::Client` that refuses redirects.
    pub fn new(links: Arc<PeerLinkManager>) -> RuntimeResult<Self> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(DEFAULT_RELAY_TIMEOUT_SECONDS))
            .build()
            .map_err(|error| {
                RuntimeError::Http(format!("could not build peer relay HTTP client: {error}"))
            })?;
        Ok(Self {
            links,
            client,
            required_transport: None,
        })
    }

    /// Builds a relay with a caller-supplied `reqwest::Client`.
    pub fn with_client(links: Arc<PeerLinkManager>, client: reqwest::Client) -> Self {
        Self {
            links,
            client,
            required_transport: None,
        }
    }

    /// Overrides the transport policy enforced across all candidate routes (for example, forcing
    /// [`CredentialTransport::Https`] so a link paired over HTTPS never downgrades to plain HTTP).
    #[must_use]
    pub fn with_required_transport(mut self, transport: CredentialTransport) -> Self {
        self.required_transport = Some(transport);
        self
    }

    /// The underlying peer link manager.
    pub fn links(&self) -> &Arc<PeerLinkManager> {
        &self.links
    }

    /// Reads the thread SSE stream into a buffered [`RelayResponse`].
    pub async fn fetch_stream(
        &self,
        environment_id: &str,
        thread_id: &str,
        now: DateTime<Utc>,
    ) -> RuntimeResult<RelayResponse> {
        validate_non_empty(thread_id, "thread id")?;
        let query = thread_query(thread_id, &[]);
        self.fetch_route(
            environment_id,
            PEER_LINK_THREAD_STREAM_ROUTE,
            &query,
            "text/event-stream",
            None,
            now,
        )
        .await
    }

    /// Opens the live thread SSE stream without buffering the response body, for servers that
    /// forward chunks directly to a client.
    pub async fn open_stream(
        &self,
        environment_id: &str,
        thread_id: &str,
        transport: Option<CredentialTransport>,
        now: DateTime<Utc>,
    ) -> RuntimeResult<(VerifiedRoute, reqwest::Response)> {
        validate_non_empty(thread_id, "thread id")?;
        let query = thread_query(thread_id, &[]);
        self.open_route(
            environment_id,
            PEER_LINK_THREAD_STREAM_ROUTE,
            &query,
            "text/event-stream",
            transport,
            now,
        )
        .await
    }

    /// Reads one history page (`PEER_LINK_THREAD_HISTORY_ROUTE`) before `cursor`.
    pub async fn fetch_history(
        &self,
        environment_id: &str,
        thread_id: &str,
        cursor: &str,
        now: DateTime<Utc>,
    ) -> RuntimeResult<RelayResponse> {
        validate_non_empty(thread_id, "thread id")?;
        validate_non_empty(cursor, "history cursor")?;
        let query = thread_query(thread_id, &[("cursor", cursor)]);
        self.fetch_route(
            environment_id,
            PEER_LINK_THREAD_HISTORY_ROUTE,
            &query,
            "application/json",
            None,
            now,
        )
        .await
    }

    /// Reads one turn item (`PEER_LINK_THREAD_ITEM_ROUTE`) in full.
    pub async fn fetch_item(
        &self,
        environment_id: &str,
        thread_id: &str,
        item_id: &str,
        now: DateTime<Utc>,
    ) -> RuntimeResult<RelayResponse> {
        validate_non_empty(thread_id, "thread id")?;
        validate_non_empty(item_id, "turn item id")?;
        let query = thread_query(thread_id, &[("item", item_id)]);
        self.fetch_route(
            environment_id,
            PEER_LINK_THREAD_ITEM_ROUTE,
            &query,
            "application/json",
            None,
            now,
        )
        .await
    }

    /// Issues a verified, read-only GET against one of the three peer thread relay routes.
    pub async fn fetch_route(
        &self,
        environment_id: &str,
        route: &str,
        query: &str,
        accept: &str,
        transport: Option<CredentialTransport>,
        now: DateTime<Utc>,
    ) -> RuntimeResult<RelayResponse> {
        let (verified, response) = self
            .open_route(environment_id, route, query, accept, transport, now)
            .await?;
        let status = response.status().as_u16();
        let content_type = header_str(&response, CONTENT_TYPE);
        let renewed_expires_at = response
            .headers()
            .get(LINK_EXPIRES_AT_HEADER)
            .and_then(|value| value.to_str().ok())
            .and_then(|raw| crate::auth::parse_iso8601(raw, "peer link renewal expiry").ok());
        let body = response.bytes().await.map_err(|error| {
            let message = format!(
                "could not read peer relay body from {}: {error}",
                verified.origin
            );
            let _ = self.links.mark_error(environment_id, &message);
            RuntimeError::Http(message)
        })?;
        Ok(RelayResponse {
            status,
            content_type,
            body,
            verified_origin: verified.origin,
            renewed_expires_at,
        })
    }

    async fn open_route(
        &self,
        environment_id: &str,
        route: &str,
        query: &str,
        accept: &str,
        transport_override: Option<CredentialTransport>,
        now: DateTime<Utc>,
    ) -> RuntimeResult<(VerifiedRoute, reqwest::Response)> {
        if !is_allowed_relay_route(route) {
            return Err(RuntimeError::Forbidden(format!(
                "`{route}` is not a read-only peer thread relay route"
            )));
        }

        let (link, credential) = self.load_active_link(environment_id, now)?;
        let transport = transport_override
            .or(self.required_transport)
            .unwrap_or_else(|| inferred_transport(&link));

        // Verify the route answers as the expected environment (and never downgrades HTTPS -> HTTP)
        // BEFORE sending the peer link's bearer token.
        let verified = self.verify_candidate_route(&link, transport).await?;
        let request_url = build_relay_url(&verified.origin, route, query)?;

        let response = self
            .client
            .get(request_url)
            .header(AUTHORIZATION, format!("Bearer {}", credential.expose()))
            .header(ACCEPT, accept)
            .send()
            .await
            .map_err(|error| {
                let message = format!("{} did not answer {route}: {error}", link.label);
                let _ = self.links.mark_error(environment_id, &message);
                RuntimeError::Http(message)
            })?;

        if response.status().is_success() {
            let _ = self.links.mark_reached(environment_id, now);
            return Ok((verified, response));
        }

        let status = response.status().as_u16();
        let refusal_code = response
            .json::<RefusalBody>()
            .await
            .ok()
            .map(|body| body.error);
        let failure = map_refusal(status, refusal_code.as_deref(), &link.label);
        if status == 404 && refusal_code.as_deref() == Some("thread_not_found") {
            let _ = self.links.mark_reached(environment_id, now);
        } else {
            let _ = self.links.mark_error(environment_id, &failure.to_string());
        }
        Err(failure)
    }

    fn load_active_link(
        &self,
        environment_id: &str,
        now: DateTime<Utc>,
    ) -> RuntimeResult<(PeerLinkRecord, SecretValue)> {
        self.links.enforce_policy()?;
        let Some(link) = self.links.get(environment_id)? else {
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
            return Err(RuntimeError::Unauthorized(
                "the peer link has expired".to_owned(),
            ));
        }
        if link.urls.is_empty() {
            return Err(RuntimeError::InvalidInput(
                "the peer link has no candidate URLs".to_owned(),
            ));
        }
        let Some(credential) = self.links.credential(environment_id)? else {
            return Err(RuntimeError::Unauthorized(
                "the peer link has no stored bearer credential".to_owned(),
            ));
        };
        if credential.is_empty() {
            return Err(RuntimeError::Unauthorized(
                "the peer link credential is empty".to_owned(),
            ));
        }
        Ok((link, credential))
    }

    async fn verify_candidate_route(
        &self,
        link: &PeerLinkRecord,
        transport: CredentialTransport,
    ) -> RuntimeResult<VerifiedRoute> {
        let mut last_auth_error: Option<RuntimeError> = None;
        let mut last_error: Option<RuntimeError> = None;

        for candidate in &link.urls {
            let target = RouteTarget {
                base_url: candidate.clone(),
                environment_id: link.environment_id.clone(),
                transport,
            };
            match verify_route_identity(&self.client, &target).await {
                Ok(verified) => return Ok(verified),
                Err(error @ RuntimeError::Unauthorized(_)) => {
                    last_auth_error = Some(error);
                }
                Err(error) => {
                    last_error = Some(error);
                }
            }
        }

        let failure = last_auth_error.or(last_error).unwrap_or_else(|| {
            RuntimeError::Http(format!("{} had no reachable route", link.label))
        });
        let _ = self
            .links
            .mark_error(&link.environment_id, &failure.to_string());
        Err(failure)
    }
}

fn is_allowed_relay_route(route: &str) -> bool {
    matches!(
        route,
        PEER_LINK_THREAD_STREAM_ROUTE
            | PEER_LINK_THREAD_HISTORY_ROUTE
            | PEER_LINK_THREAD_ITEM_ROUTE
    )
}

/// If a link carries any `https://` candidate URL, the link is treated as HTTPS-paired so a
/// credential can never silently downgrade onto a plaintext `http://` route.
fn inferred_transport(link: &PeerLinkRecord) -> CredentialTransport {
    if link
        .urls
        .iter()
        .any(|raw| raw.trim().to_ascii_lowercase().starts_with("https://"))
    {
        CredentialTransport::Https
    } else {
        CredentialTransport::LoopbackHttp
    }
}

fn build_relay_url(origin: &str, route: &str, query: &str) -> RuntimeResult<url::Url> {
    let mut url = url::Url::parse(origin)
        .and_then(|base| base.join(route))
        .map_err(|error| {
            RuntimeError::InvalidInput(format!(
                "could not build relay URL `{origin}{route}`: {error}"
            ))
        })?;
    if !query.is_empty() {
        url.set_query(Some(query));
    }
    Ok(url)
}

fn header_str(response: &reqwest::Response, name: reqwest::header::HeaderName) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

fn validate_non_empty(value: &str, field: &str) -> RuntimeResult<()> {
    if value.trim().is_empty() {
        return Err(RuntimeError::InvalidInput(format!(
            "a peer thread read requires a non-empty {field}"
        )));
    }
    Ok(())
}

fn map_refusal(status: u16, code: Option<&str>, label: &str) -> RuntimeError {
    if status == 404 && code == Some("thread_not_found") {
        return RuntimeError::NotFound(format!("that thread is no longer on {label}"));
    }
    if status == 404 {
        return RuntimeError::Unavailable(format!(
            "{label} runs a Romulus version that does not serve peer thread reads"
        ));
    }
    if status == 401 {
        return RuntimeError::Unauthorized(format!(
            "{label} refused the peer link credential; re-establish the link"
        ));
    }
    if status == 403 {
        if code == Some("linked_environments_off") {
            return RuntimeError::Forbidden(format!("{label} has linked environments turned off"));
        }
        return RuntimeError::Forbidden(format!("{label} refused the peer thread read"));
    }
    RuntimeError::Http(format!(
        "{label} answered the peer thread read with HTTP {status}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyring::MemoryKeyringStore;
    use crate::peer::{PeerLinkPolicy, UpsertPeerLink};
    use rom_protocol::AuthMcpClientAccess;
    use rom_storage::StorageEngine;

    #[tokio::test]
    async fn relay_blocks_existing_peer_link_when_policy_disables_it() {
        let storage = StorageEngine::open_in_memory().expect("in-memory sqlite");
        let secrets = Arc::new(MemoryKeyringStore::new());
        let links = Arc::new(PeerLinkManager::new(storage, secrets));
        let now = Utc::now();

        links
            .upsert(
                &UpsertPeerLink::new(
                    "env-peer",
                    "Peer",
                    AuthMcpClientAccess::ReadOnly,
                    vec!["http://127.0.0.1:49999".to_owned()],
                )
                .with_credential(SecretValue::new("secret-bearer")),
                now,
            )
            .expect("upsert existing peer link");

        links.set_policy(PeerLinkPolicy::disabled(Some("Romulus Org")));

        let relay = PeerThreadRelay::new(Arc::clone(&links)).expect("build relay");
        let err = relay
            .fetch_stream("env-peer", "thread-1", now)
            .await
            .expect_err("relay must reject disabled peer links");
        assert!(matches!(
            err,
            RuntimeError::Forbidden(ref msg) if msg.contains("Romulus Org")
        ));
    }
}
