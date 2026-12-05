//! Single-origin shareable endpoints.
//!
//! Romulus serves every surface from one origin, so a shareable endpoint is an origin and nothing
//! more: scheme, host, and port. Origins are never baked into a bundle — a bundle built with
//! `VITE_HTTP_URL` breaks the moment the server moves to a LAN address, a Tailscale name, or a
//! tunnel, so the client derives the origin it actually reached at runtime.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::error::{RuntimeError, RuntimeResult};

/// A scheme a shareable endpoint may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EndpointScheme {
    /// Plain HTTP, which only loopback may use for a credentialed origin.
    Http,
    /// HTTPS, which every shareable origin uses.
    Https,
}

impl EndpointScheme {
    /// The scheme as it appears in a URL.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }

    /// The port a URL leaves out.
    pub const fn default_port(self) -> u16 {
        match self {
            Self::Http => 80,
            Self::Https => 443,
        }
    }
}

/// One origin a client can reach the environment on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareableEndpoint {
    /// Scheme the endpoint answers on.
    pub scheme: EndpointScheme,
    /// Host, without brackets and without a port.
    pub host: String,
    /// Port the endpoint answers on.
    pub port: u16,
}

impl ShareableEndpoint {
    /// Builds an endpoint, refusing an empty host or a zero port.
    pub fn new(scheme: EndpointScheme, host: impl Into<String>, port: u16) -> RuntimeResult<Self> {
        let host = host.into().trim().to_owned();
        if host.is_empty() {
            return Err(RuntimeError::InvalidInput(
                "a shareable endpoint needs a host".to_owned(),
            ));
        }
        if port == 0 {
            return Err(RuntimeError::InvalidInput(
                "a shareable endpoint needs a port".to_owned(),
            ));
        }
        Ok(Self { scheme, host, port })
    }

    /// The shareable endpoint for a LAN address.
    pub fn for_lan_address(address: IpAddr, port: u16) -> RuntimeResult<Self> {
        if !super::lan::is_lan_reachable(address) {
            return Err(RuntimeError::InvalidInput(
                "that address is not reachable from another machine".to_owned(),
            ));
        }
        Self::new(EndpointScheme::Https, address.to_string(), port)
    }

    /// The shareable endpoint for a loopback port, which is what a local desktop client uses.
    pub fn for_loopback(port: u16) -> RuntimeResult<Self> {
        Self::new(EndpointScheme::Http, Ipv4Addr::LOCALHOST.to_string(), port)
    }

    /// Whether the endpoint names this machine.
    pub fn is_loopback(&self) -> bool {
        is_loopback_host(Some(self.host.as_str()))
    }

    /// The origin, with the port left out when the scheme implies it.
    ///
    /// IPv6 literals are bracketed, as a URL requires.
    pub fn origin(&self) -> String {
        let host = if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.port == self.scheme.default_port() {
            format!("{}://{host}", self.scheme.as_str())
        } else {
            format!("{}://{host}:{}", self.scheme.as_str(), self.port)
        }
    }

    /// The origin as a parsed URL.
    pub fn url(&self) -> RuntimeResult<url::Url> {
        url::Url::parse(&self.origin())
            .map_err(|error| RuntimeError::InvalidInput(format!("unusable endpoint: {error}")))
    }
}

/// Whether a host names this machine, and so can never be a shareable endpoint.
pub fn is_loopback_host(host: Option<&str>) -> bool {
    let Some(host) = host else {
        return false;
    };
    let trimmed = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if trimmed == "localhost" || trimmed == "::1" {
        return true;
    }
    match trimmed.parse::<IpAddr>() {
        Ok(IpAddr::V4(address)) => address.is_loopback(),
        Ok(IpAddr::V6(address)) => address.is_loopback(),
        Err(_) => false,
    }
}

/// Whether an address is an IPv6 literal, which a URL brackets.
pub fn is_ipv6_literal(host: &str) -> bool {
    host.parse::<Ipv6Addr>().is_ok()
}
