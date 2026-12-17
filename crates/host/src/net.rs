// SPDX-License-Identifier: Apache-2.0

//! The network adapters of this PC, and which of their addresses a TV can use.

use std::{cmp::Reverse, net::Ipv4Addr};

use serde::Serialize;
use windows::Win32::{
    Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR},
    NetworkManagement::{
        IpHelper::{
            GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST,
            GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
        },
        Ndis::IfOperStatusUp,
    },
    Networking::WinSock::{AF_INET, SOCKADDR_IN, SOCKET_ADDRESS},
};

/// One IPv4 address of a network adapter. An adapter with several addresses is listed several times.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Adapter {
    /// Stays the same when the adapter is renamed or gets another address.
    pub id: String,
    /// The name in the Windows settings, such as "Ethernet".
    pub name: String,
    pub address: Ipv4Addr,
    /// Length of the network part of the address in bits.
    pub prefix: u8,
    /// Missing for adapters without hardware, such as some VPNs.
    pub mac: Option<[u8; 6]>,
    pub has_gateway: bool,
    /// Windows prefers adapters with a low metric.
    pub metric: u32,
}

impl Adapter {
    pub fn broadcast(&self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.address) | !self.mask())
    }

    pub fn same_subnet(&self, other: Ipv4Addr) -> bool {
        (u32::from(self.address) ^ u32::from(other)) & self.mask() == 0
    }

    fn mask(&self) -> u32 {
        u32::MAX
            .checked_shl(32 - u32::from(self.prefix.min(32)))
            .unwrap_or(0)
    }
}

/// The adapters that are connected and have a usable IPv4 address.
pub fn adapters() -> Vec<Adapter> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    // The documentation recommends to start with 15 KB. u64 gives the alignment that the structures need.
    let mut buffer = vec![0_u64; 2048];
    // The list can grow between two calls, so a second attempt may also be too small.
    for _ in 0..4 {
        let mut size = (buffer.len() * 8) as u32;
        let first = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: `first` points to `size` writable and sufficiently aligned bytes.
        let result =
            unsafe { GetAdaptersAddresses(AF_INET.0.into(), flags, None, Some(first), &mut size) };
        if result == NO_ERROR.0 {
            // SAFETY: The call succeeded, so the buffer starts with a linked list whose pointers stay inside the buffer.
            return unsafe { read_list(first) };
        }
        if result != ERROR_BUFFER_OVERFLOW.0 {
            break;
        }
        buffer.resize(size as usize / 8 + 1024, 0);
    }
    Vec::new()
}

/// The addresses of this PC that a TV at `tv` should try, best first. `chosen` is the adapter from the settings.
pub fn addresses_for(tv: Ipv4Addr, chosen: Option<&str>) -> Vec<Adapter> {
    select(adapters(), tv, chosen)
}

fn select(mut adapters: Vec<Adapter>, tv: Ipv4Addr, chosen: Option<&str>) -> Vec<Adapter> {
    match chosen {
        Some(id) => adapters.retain(|a| a.id == id),
        // Without a gateway nothing outside its own subnet can be reached: typical for virtual machines.
        None => adapters.retain(|a| a.same_subnet(tv) || a.has_gateway),
    }
    adapters.sort_by_key(|a| (Reverse(a.same_subnet(tv)), Reverse(a.has_gateway), a.metric));
    adapters
}

/// # Safety
/// `next` is null or the start of a valid list from `GetAdaptersAddresses`.
unsafe fn read_list(mut next: *const IP_ADAPTER_ADDRESSES_LH) -> Vec<Adapter> {
    let mut adapters = Vec::new();
    // SAFETY: The caller promises that the list is valid.
    while let Some(entry) = unsafe { next.as_ref() } {
        next = entry.Next;
        if entry.OperStatus != IfOperStatusUp {
            continue;
        }
        // SAFETY: Both strings are null-terminated, and the gateway pointer is null or valid, as everything in the list.
        let (id, name, has_gateway) = unsafe {
            (
                entry.AdapterName.to_string().unwrap_or_default(),
                entry.FriendlyName.to_string().unwrap_or_default(),
                entry
                    .FirstGatewayAddress
                    .as_ref()
                    .and_then(|g| ipv4(&g.Address))
                    .is_some(),
            )
        };
        let mac = match entry.PhysicalAddressLength {
            6 => entry.PhysicalAddress.first_chunk().copied(),
            _ => None,
        };
        let mut next_address = entry.FirstUnicastAddress.cast_const();
        // SAFETY: Null or valid, as everything in the list.
        while let Some(unicast) = unsafe { next_address.as_ref() } {
            next_address = unicast.Next;
            // SAFETY: As above.
            let Some(address) = (unsafe { ipv4(&unicast.Address) }) else {
                continue;
            };
            if is_usable(address) {
                adapters.push(Adapter {
                    id: id.clone(),
                    name: name.clone(),
                    address,
                    prefix: unicast.OnLinkPrefixLength,
                    mac,
                    has_gateway,
                    metric: entry.Ipv4Metric,
                });
            }
        }
    }
    adapters
}

fn is_usable(address: Ipv4Addr) -> bool {
    !address.is_loopback() && !address.is_link_local() && !address.is_unspecified()
}

/// # Safety
/// The pointer inside `address` is null or points to a socket address of the given length.
unsafe fn ipv4(address: &SOCKET_ADDRESS) -> Option<Ipv4Addr> {
    if (address.iSockaddrLength as usize) < size_of::<SOCKADDR_IN>() {
        return None;
    }
    // SAFETY: Null or valid according to the caller, and the length was checked.
    let address = unsafe { address.lpSockaddr.cast::<SOCKADDR_IN>().as_ref() }?;
    (address.sin_family == AF_INET).then(|| address.sin_addr.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapter(id: &str, address: [u8; 4], prefix: u8, has_gateway: bool, metric: u32) -> Adapter {
        Adapter {
            id: id.into(),
            name: id.into(),
            address: address.into(),
            prefix,
            mac: None,
            has_gateway,
            metric,
        }
    }

    fn ids(adapters: &[Adapter]) -> Vec<&str> {
        adapters.iter().map(|a| a.id.as_str()).collect()
    }

    fn pc() -> Vec<Adapter> {
        vec![
            adapter("virtual", [172, 20, 0, 1], 20, false, 5),
            adapter("vpn", [10, 8, 0, 2], 24, true, 3),
            adapter("wifi", [192, 168, 1, 20], 24, true, 50),
            adapter("cable", [192, 168, 1, 10], 24, true, 25),
            adapter("direct", [192, 168, 9, 1], 24, false, 25),
        ]
    }

    #[test]
    fn best_addresses_first() {
        assert_eq!(
            ids(&select(pc(), [192, 168, 1, 99].into(), None)),
            ["cable", "wifi", "vpn"]
        );
        // A cable straight to the TV has no gateway.
        assert_eq!(
            ids(&select(pc(), [192, 168, 9, 99].into(), None)),
            ["direct", "vpn", "cable", "wifi"]
        );
    }

    #[test]
    fn chosen_adapter_only() {
        assert_eq!(
            ids(&select(pc(), [192, 168, 1, 99].into(), Some("virtual"))),
            ["virtual"]
        );
        assert!(select(pc(), [192, 168, 1, 99].into(), Some("gone")).is_empty());
    }

    #[test]
    fn subnets() {
        let a = adapter("a", [10, 1, 2, 3], 22, true, 0);
        assert_eq!(a.broadcast(), Ipv4Addr::new(10, 1, 3, 255));
        assert!(a.same_subnet([10, 1, 0, 1].into()));
        assert!(!a.same_subnet([10, 1, 4, 1].into()));
        let everything = adapter("b", [10, 1, 2, 3], 0, true, 0);
        assert!(everything.same_subnet([8, 8, 8, 8].into()));
        let single = adapter("c", [10, 1, 2, 3], 32, true, 0);
        assert_eq!(single.broadcast(), single.address);
    }

    #[test]
    fn real_adapters_are_usable() {
        for a in adapters() {
            assert!(is_usable(a.address) && a.prefix <= 32 && !a.id.is_empty());
        }
    }
}
