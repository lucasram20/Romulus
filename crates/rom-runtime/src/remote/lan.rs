//! LAN discovery: which local addresses another machine on the network can actually reach.
//!
//! Discovery is local-only: it enumerates this host's interfaces through `if-addrs` and drops
//! everything a remote client could not use (loopback, link-local, unspecified, multicast). The
//! result is sorted, so a client that stores it does not see a different order each boot.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::error::RuntimeResult;

/// How far an address reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AddressScope {
    /// A private or unique-local range, typical of a home or office LAN.
    Private,
    /// A globally routable address, typical of a directly connected host.
    Global,
}

impl AddressScope {
    /// The scope as it appears in diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Global => "global",
        }
    }
}

/// One local address a peer could connect to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct LanAddress {
    /// Interface name, so the UI can say which adapter answers.
    pub interface: String,
    /// The address itself.
    pub address: IpAddr,
    /// How far it reaches.
    pub scope: AddressScope,
}

impl LanAddress {
    /// The address as a client writes it.
    pub fn host(&self) -> String {
        self.address.to_string()
    }
}

/// Enumerates the addresses on this host that another machine could reach.
pub fn discover_lan_addresses() -> RuntimeResult<Vec<LanAddress>> {
    let interfaces = if_addrs::get_if_addrs()?;
    Ok(lan_addresses_from(interfaces))
}

/// Filters and sorts interfaces into reachable LAN addresses.
///
/// Split out from [`discover_lan_addresses`] so the filtering rules are exercised without depending
/// on the machine the test runs on.
pub fn lan_addresses_from(interfaces: Vec<if_addrs::Interface>) -> Vec<LanAddress> {
    let mut addresses = interfaces
        .into_iter()
        .filter(|interface| !interface.is_loopback() && !interface.is_link_local())
        .filter_map(|interface| {
            let address = interface.ip();
            let scope = classify_address(address)?;
            Some(LanAddress {
                interface: interface.name,
                address,
                scope,
            })
        })
        .collect::<Vec<_>>();
    addresses.sort();
    addresses.dedup();
    addresses
}

/// Whether an address is one another machine could reach.
pub fn is_lan_reachable(address: IpAddr) -> bool {
    classify_address(address).is_some()
}

/// Classifies an address, or `None` when it is not reachable from another machine.
pub fn classify_address(address: IpAddr) -> Option<AddressScope> {
    match address {
        IpAddr::V4(address) => {
            if address.is_loopback()
                || address.is_link_local()
                || address.is_unspecified()
                || address.is_broadcast()
                || address.is_multicast()
            {
                return None;
            }
            if is_private_ipv4(address) {
                Some(AddressScope::Private)
            } else {
                Some(AddressScope::Global)
            }
        }
        IpAddr::V6(address) => {
            // `is_unique_local` covers fc00::/7; link-local is fe80::/10.
            if address.is_loopback()
                || address.is_unspecified()
                || address.is_multicast()
                || is_ipv6_link_local(address)
            {
                return None;
            }
            if is_ipv6_unique_local(address) {
                Some(AddressScope::Private)
            } else if is_ipv6_unicast_global(address) {
                Some(AddressScope::Global)
            } else {
                None
            }
        }
    }
}

/// Whether a v4 address is in a private range: 10/8, 172.16/12, or 192.168/16.
pub fn is_private_ipv4(address: Ipv4Addr) -> bool {
    let octets = address.octets();
    octets[0] == 10
        || (octets[0] == 172 && (16..=31).contains(&octets[1]))
        || (octets[0] == 192 && octets[1] == 168)
}

/// Whether a v6 address is link-local, `fe80::/10`.
pub fn is_ipv6_link_local(address: Ipv6Addr) -> bool {
    (address.segments()[0] & 0xffc0) == 0xfe80
}

/// Whether a v6 address is unique-local, `fc00::/7`.
pub fn is_ipv6_unique_local(address: Ipv6Addr) -> bool {
    (address.segments()[0] & 0xfe00) == 0xfc00
}

/// Whether a v6 address is globally routable unicast (excluding unspecified, loopback, multicast,
/// link-local, unique-local, IPv4-mapped `::ffff:0:0/96`, and documentation `2001:db8::/32`).
pub fn is_ipv6_unicast_global(address: Ipv6Addr) -> bool {
    if address.is_unspecified()
        || address.is_loopback()
        || address.is_multicast()
        || is_ipv6_link_local(address)
        || is_ipv6_unique_local(address)
    {
        return false;
    }
    let seg = address.segments();
    let ipv4_mapped =
        seg[0] == 0 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0 && seg[4] == 0 && seg[5] == 0xffff;
    let documentation = seg[0] == 0x2001 && seg[1] == 0x0db8;
    !(ipv4_mapped || documentation)
}
