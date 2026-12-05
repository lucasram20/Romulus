//! Tailscale address detection (`100.64.0.0/10` CGNAT & `fd7a:115c:a1e0::/48` ULA) and pure
//! `tailscale status --json` parsing.
//!
//! Tailscale supplies a reachability endpoint for normal pairing; authentication remains the
//! environment's own responsibility.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{RuntimeError, RuntimeResult};

use super::endpoint::{EndpointScheme, ShareableEndpoint};
use super::lan::LanAddress;

/// Default HTTPS port used by `tailscale serve`.
pub const DEFAULT_TAILSCALE_SERVE_PORT: u16 = 443;

/// Parsed status extracted from `tailscale status --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TailscaleStatus {
    /// Raw `BackendState` reported by the Tailscale daemon (for example `"Running"` or `"Stopped"`).
    pub backend_state: Option<String>,
    /// Whether `BackendState` is `"Running"`; `None` when the CLI omitted `BackendState`.
    ///
    /// `tailscale down` keeps `Self` from the last netmap, so a MagicDNS name alone does not mean
    /// the tailnet is reachable.
    pub running: Option<bool>,
    /// Local node's MagicDNS name without a trailing root dot.
    pub magic_dns_name: Option<String>,
    /// Local node's Tailscale IPv4 addresses within `100.64.0.0/10`.
    pub tailnet_ipv4_addresses: Vec<Ipv4Addr>,
    /// Local node's Tailscale IPv6 addresses within `fd7a:115c:a1e0::/48`.
    pub tailnet_ipv6_addresses: Vec<Ipv6Addr>,
    /// Whether the tailnet grants the `https` Serve capability; `None` when `CapMap` was omitted.
    pub https_serve_enabled: Option<bool>,
}

impl TailscaleStatus {
    /// True when `BackendState` explicitly reports `"Running"`.
    pub const fn is_running(&self) -> bool {
        matches!(self.running, Some(true))
    }

    /// Builds the shareable Tailscale HTTPS endpoint when the node is running and has a MagicDNS
    /// name; returns `Ok(None)` when stopped or missing a MagicDNS name.
    pub fn https_endpoint(
        &self,
        serve_port: Option<u16>,
    ) -> RuntimeResult<Option<ShareableEndpoint>> {
        if !self.is_running() {
            return Ok(None);
        }
        let Some(dns_name) = self.magic_dns_name.as_deref() else {
            return Ok(None);
        };
        build_tailscale_https_endpoint(dns_name, serve_port).map(Some)
    }
}

/// Whether `address` sits inside Tailscale's CGNAT IPv4 range (`100.64.0.0/10`, RFC 6598).
pub const fn is_tailscale_ipv4(address: Ipv4Addr) -> bool {
    let [first, second, _, _] = address.octets();
    first == 100 && matches!(second, 64..=127)
}

/// Whether a string parses as an IPv4 address in Tailscale's `100.64.0.0/10` range.
pub fn is_tailscale_ipv4_str(raw: &str) -> bool {
    raw.trim().parse::<Ipv4Addr>().is_ok_and(is_tailscale_ipv4)
}

/// Whether `address` sits inside Tailscale's IPv6 ULA prefix (`fd7a:115c:a1e0::/48`).
pub const fn is_tailscale_ipv6(address: Ipv6Addr) -> bool {
    let segments = address.segments();
    segments[0] == 0xfd7a && segments[1] == 0x115c && segments[2] == 0xa1e0
}

/// Whether `address` belongs to Tailscale's IPv4 CGNAT or IPv6 ULA address space.
pub const fn is_tailscale_ip(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => is_tailscale_ipv4(v4),
        IpAddr::V6(v6) => is_tailscale_ipv6(v6),
    }
}

/// Filters discovered LAN addresses down to those assigned on a Tailscale interface/range.
pub fn filter_tailscale_lan_addresses(addresses: &[LanAddress]) -> Vec<LanAddress> {
    addresses
        .iter()
        .filter(|entry| is_tailscale_ip(entry.address))
        .cloned()
        .collect()
}

/// Parses the JSON output of `tailscale status --json` without invoking any external process.
pub fn parse_tailscale_status(raw_json: &str) -> RuntimeResult<TailscaleStatus> {
    let value: Value = serde_json::from_str(raw_json).map_err(|error| {
        RuntimeError::InvalidInput(format!("failed to decode tailscale status JSON: {error}"))
    })?;
    let Some(root) = value.as_object() else {
        return Err(RuntimeError::InvalidInput(
            "tailscale status JSON must be an object".to_owned(),
        ));
    };

    let backend_state = root
        .get("BackendState")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|state| !state.is_empty())
        .map(str::to_owned);
    let running = backend_state.as_deref().map(|state| state == "Running");

    let self_obj = root.get("Self").and_then(Value::as_object);
    let magic_dns_name = self_obj
        .and_then(|node| node.get("DNSName"))
        .and_then(Value::as_str)
        .map(|name| name.trim().trim_end_matches('.'))
        .filter(|name| !name.is_empty())
        .map(str::to_owned);

    let mut tailnet_ipv4_addresses = Vec::new();
    let mut tailnet_ipv6_addresses = Vec::new();
    if let Some(ips) = self_obj
        .and_then(|node| node.get("TailscaleIPs"))
        .and_then(Value::as_array)
    {
        for raw_ip in ips.iter().filter_map(Value::as_str) {
            if let Ok(ip) = raw_ip.trim().parse::<IpAddr>() {
                match ip {
                    IpAddr::V4(v4) if is_tailscale_ipv4(v4) => {
                        if !tailnet_ipv4_addresses.contains(&v4) {
                            tailnet_ipv4_addresses.push(v4);
                        }
                    }
                    IpAddr::V6(v6) if is_tailscale_ipv6(v6) => {
                        if !tailnet_ipv6_addresses.contains(&v6) {
                            tailnet_ipv6_addresses.push(v6);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    let https_serve_enabled = self_obj
        .and_then(|node| node.get("CapMap"))
        .and_then(Value::as_object)
        .map(|caps| caps.contains_key("https"));

    Ok(TailscaleStatus {
        backend_state,
        running,
        magic_dns_name,
        tailnet_ipv4_addresses,
        tailnet_ipv6_addresses,
        https_serve_enabled,
    })
}

/// Builds a shareable HTTPS endpoint for a Tailscale MagicDNS name and Serve port.
pub fn build_tailscale_https_endpoint(
    magic_dns_name: &str,
    serve_port: Option<u16>,
) -> RuntimeResult<ShareableEndpoint> {
    let normalized = magic_dns_name.trim().trim_end_matches('.');
    if normalized.is_empty()
        || normalized
            .chars()
            .any(|character| character.is_whitespace() || matches!(character, '/' | '?' | '#'))
    {
        return Err(RuntimeError::InvalidInput(
            "a Tailscale MagicDNS name must be a valid hostname".to_owned(),
        ));
    }
    ShareableEndpoint::new(
        EndpointScheme::Https,
        normalized,
        serve_port.unwrap_or(DEFAULT_TAILSCALE_SERVE_PORT),
    )
}
