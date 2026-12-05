//! Remote access: single-origin endpoints, LAN discovery, Tailscale detection, route trust, and
//! SSH tunnel ownership.

pub mod endpoint;
pub mod lan;
pub mod routes;
pub mod ssh;
pub mod tailscale;

pub use endpoint::{EndpointScheme, ShareableEndpoint, is_ipv6_literal, is_loopback_host};
pub use lan::{
    AddressScope, LanAddress, classify_address, discover_lan_addresses, is_ipv6_link_local,
    is_ipv6_unicast_global, is_ipv6_unique_local, is_lan_reachable, is_private_ipv4,
    lan_addresses_from,
};
pub use routes::{
    CredentialTransport, ENVIRONMENT_ID_FIELDS, HEALTH_ROUTE, RouteTarget, VerifiedRoute,
    canonical_route_key, environment_id_in, route_set_revoked, route_set_trust_hash,
    verify_route_identity,
};
pub use ssh::{
    DEFAULT_REMOTE_SERVER_PORT, DEFAULT_SSH_PORT, RemoteServerOwnership, SshCleanupPlan,
    SshTunnelDescriptor,
};
pub use tailscale::{
    DEFAULT_TAILSCALE_SERVE_PORT, TailscaleStatus, build_tailscale_https_endpoint,
    filter_tailscale_lan_addresses, is_tailscale_ip, is_tailscale_ipv4, is_tailscale_ipv4_str,
    is_tailscale_ipv6, parse_tailscale_status,
};
