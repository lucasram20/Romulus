//! Route trust: prove a route is the environment a credential belongs to before using it.
//!
//! Routes are hints, not identities. A client that learns about an endpoint from a bundle, a peer
//! link, or a saved project file still has to prove that endpoint answers as the environment it
//! expects, because a wrong host receives a credential the moment the first authenticated request
//! leaves. Two rules follow:
//!
//! - A failed shareable endpoint is an error. This module never substitutes loopback, which would
//!   name the *client's* own machine and send a remote credential to it.
//! - A credential paired over HTTPS never downgrades to plain HTTP, loopback included.

use std::collections::BTreeSet;

use crate::error::{RuntimeError, RuntimeResult};

use super::endpoint::is_loopback_host;

/// The probe every environment answers.
pub const HEALTH_ROUTE: &str = "/api/health";

/// Field names an environment descriptor may state its id in.
pub const ENVIRONMENT_ID_FIELDS: [&str; 2] = ["environmentId", "environment_id"];

/// How a credential reached this client, which bounds the transport it may be sent back over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CredentialTransport {
    /// Paired over HTTPS, so it is only ever sent over HTTPS.
    Https,
    /// Paired over loopback HTTP, so plain HTTP on loopback is still acceptable.
    LoopbackHttp,
}

/// A route a client wants to send credentials to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteTarget {
    /// The base URL, which must be an origin with no path of its own.
    pub base_url: String,
    /// The environment id the route must answer with.
    pub environment_id: String,
    /// How the credential reached this client.
    pub transport: CredentialTransport,
}

impl RouteTarget {
    /// A route reached over HTTPS.
    pub fn https(base_url: impl Into<String>, environment_id: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            environment_id: environment_id.into(),
            transport: CredentialTransport::Https,
        }
    }

    /// A route reached over loopback HTTP.
    pub fn loopback(base_url: impl Into<String>, environment_id: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            environment_id: environment_id.into(),
            transport: CredentialTransport::LoopbackHttp,
        }
    }

    /// Validates the scheme, transport, and shape of the route.
    pub fn validate(&self) -> RuntimeResult<url::Url> {
        if self.environment_id.trim().is_empty() {
            return Err(RuntimeError::InvalidInput(
                "a route target needs the environment id it expects".to_owned(),
            ));
        }
        let parsed = url::Url::parse(self.base_url.trim()).map_err(|_| {
            RuntimeError::InvalidInput("a route target must be an absolute URL".to_owned())
        })?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(RuntimeError::InvalidInput(
                "a route target must be http or https".to_owned(),
            ));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(RuntimeError::InvalidInput(
                "a route target cannot carry credentials".to_owned(),
            ));
        }
        if parsed.fragment().is_some() {
            return Err(RuntimeError::InvalidInput(
                "a route target cannot carry a fragment".to_owned(),
            ));
        }
        if !matches!(parsed.path(), "" | "/") || parsed.query().is_some() {
            return Err(RuntimeError::InvalidInput(
                "a route target must be an origin, not a path".to_owned(),
            ));
        }
        let loopback = is_loopback_host(parsed.host_str());
        let secure = parsed.scheme() == "https";
        match self.transport {
            CredentialTransport::Https if !secure => {
                return Err(RuntimeError::Unauthorized(
                    "a credential paired over HTTPS never downgrades to plain HTTP".to_owned(),
                ));
            }
            CredentialTransport::LoopbackHttp if !secure && !loopback => {
                return Err(RuntimeError::InvalidInput(
                    "a route outside loopback must use https".to_owned(),
                ));
            }
            _ => {}
        }
        Ok(parsed)
    }
}

/// A route that answered as the expected environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedRoute {
    /// The origin that verified, as `scheme://host[:port]`.
    pub origin: String,
    /// The environment id it answered with.
    pub environment_id: String,
}

/// Proves `target` answers as the environment it claims, without sending any credential.
///
/// On any failure this returns an error naming the route that failed. There is deliberately no
/// loopback fallback: a shareable endpoint that does not answer is a route the client must not use.
pub async fn verify_route_identity(
    client: &reqwest::Client,
    target: &RouteTarget,
) -> RuntimeResult<VerifiedRoute> {
    let base = target.validate()?;
    let origin = base.origin().ascii_serialization();
    let health = base.join(HEALTH_ROUTE).map_err(|error| {
        RuntimeError::InvalidInput(format!("could not build {HEALTH_ROUTE}: {error}"))
    })?;

    // The probe goes out unauthenticated: a credential is only sent once the environment is known.
    let response = client.get(health).send().await.map_err(|error| {
        RuntimeError::Http(format!("{origin} did not answer {HEALTH_ROUTE}: {error}"))
    })?;
    if !response.status().is_success() {
        return Err(RuntimeError::Http(format!(
            "{origin} answered {HEALTH_ROUTE} with {}",
            response.status().as_u16()
        )));
    }
    let descriptor: serde_json::Value = response.json().await.map_err(|error| {
        RuntimeError::Http(format!("{origin} sent no readable descriptor: {error}"))
    })?;
    let answered = environment_id_in(&descriptor).ok_or_else(|| {
        RuntimeError::Unauthorized(format!("{origin} did not state its environment id"))
    })?;
    if answered != target.environment_id.trim() {
        return Err(RuntimeError::Unauthorized(format!(
            "{origin} is not the expected environment"
        )));
    }
    Ok(VerifiedRoute {
        origin,
        environment_id: answered.to_owned(),
    })
}

/// Reads an environment id out of a descriptor, accepting either field spelling.
pub fn environment_id_in(descriptor: &serde_json::Value) -> Option<&str> {
    ENVIRONMENT_ID_FIELDS
        .iter()
        .find_map(|field| descriptor.get(field).and_then(serde_json::Value::as_str))
        .filter(|value| !value.trim().is_empty())
}

/// The canonical key of one saved route, so reordering never changes a trust hash.
pub fn canonical_route_key(raw: &str) -> RuntimeResult<String> {
    let mut parsed = url::Url::parse(raw.trim()).map_err(|_| {
        RuntimeError::InvalidInput("a saved route must be an absolute URL".to_owned())
    })?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(RuntimeError::InvalidInput(
            "a saved route must be http or https".to_owned(),
        ));
    }
    parsed.set_fragment(None);
    parsed.set_query(None);
    let mut key = parsed.to_string();
    while key.ends_with('/') {
        key.pop();
    }
    Ok(key)
}

/// The trust hash of a whole route set: order-independent, sensitive to any change.
///
/// Adding or changing a route changes the hash, which revokes pull-request routing trust. Reordering
/// the same routes does not, because the keys are deduplicated and sorted before hashing.
pub fn route_set_trust_hash(routes: &[String]) -> RuntimeResult<String> {
    let mut keys = BTreeSet::new();
    for route in routes {
        keys.insert(canonical_route_key(route)?);
    }
    let joined = keys.into_iter().collect::<Vec<_>>().join("\n");
    Ok(hex::encode(crate::auth::sha256(joined.as_bytes())))
}

/// Whether a route set changed in a way that revokes routing trust.
pub fn route_set_revoked(previous_hash: &str, next_hash: &str) -> bool {
    previous_hash != next_hash
}
