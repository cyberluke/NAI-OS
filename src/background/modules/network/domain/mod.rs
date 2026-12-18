pub mod types;

use std::net::{Ipv4Addr, Ipv6Addr};

use itertools::Itertools;
use seelen_core::system_state::{AdapterStatus, NetworkAdapter};
use types::InterfaceType;
use windows::Win32::{
    Foundation::NO_ERROR,
    NetworkManagement::{
        IpHelper::{GetIfEntry2, IP_ADAPTER_ADDRESSES_LH, MIB_IF_ROW2},
        Ndis::{IfOperStatusUp, NdisPhysicalMediumBluetooth},
    },
    Networking::WinSock::{AF_INET, AF_INET6, SOCKADDR_IN, SOCKADDR_IN6},
};

use crate::{error::Result, windows_api::string_utils::WindowsString};

const IF_FLAG_HARDWARE_INTERFACE: u8 = 1 << 0;
const IF_FLAG_CONNECTOR_PRESENT: u8 = 1 << 2;

unsafe fn get_gateway(adapter: &IP_ADAPTER_ADDRESSES_LH) -> Option<String> {
    unsafe {
        let mut gateway_ptr = adapter.FirstGatewayAddress;
        while !gateway_ptr.is_null() {
            let gateway = &*gateway_ptr;
            if let Some(addr) = sockaddr_ipv4(gateway.Address.lpSockaddr) {
                return Some(addr.to_string());
            }
            gateway_ptr = gateway.Next;
        }
        None
    }
}

unsafe fn get_ipv4(adapter: &IP_ADAPTER_ADDRESSES_LH) -> Option<String> {
    unsafe {
        let mut unicast_ptr = adapter.FirstUnicastAddress;
        while !unicast_ptr.is_null() {
            let unicast = &*unicast_ptr;
            if let Some(addr) = sockaddr_ipv4(unicast.Address.lpSockaddr) {
                return Some(addr.to_string());
            }
            unicast_ptr = unicast.Next;
        }
        None
    }
}

unsafe fn get_ipv6(adapter: &IP_ADAPTER_ADDRESSES_LH) -> Option<String> {
    unsafe {
        let mut best: Option<(u8, Ipv6Addr)> = None;
        let mut unicast_ptr = adapter.FirstUnicastAddress;
        while !unicast_ptr.is_null() {
            let unicast = &*unicast_ptr;
            if let Some(addr) = sockaddr_ipv6(unicast.Address.lpSockaddr) {
                let score = score_ipv6(&addr);
                if best.is_none_or(|(best_score, _)| score > best_score) {
                    best = Some((score, addr));
                }
            }
            unicast_ptr = unicast.Next;
        }
        best.map(|(_, addr)| addr.to_string())
    }
}

/// Rank IPv6 addresses: global > temporary > link-local (`fe80::`), so the user sees the
/// routable address when the adapter has one.
fn score_ipv6(addr: &Ipv6Addr) -> u8 {
    if addr.is_unicast_link_local() {
        1
    } else if addr.is_unique_local() {
        2
    } else {
        3
    }
}

unsafe fn sockaddr_ipv4(ptr: *const windows::Win32::Networking::WinSock::SOCKADDR) -> Option<Ipv4Addr> {
    if ptr.is_null() {
        return None;
    }
    unsafe {
        let sockaddr = &*(ptr as *const SOCKADDR_IN);
        if sockaddr.sin_family != AF_INET {
            return None;
        }
        Some(Ipv4Addr::from(sockaddr.sin_addr.S_un.S_addr.to_ne_bytes()))
    }
}

unsafe fn sockaddr_ipv6(ptr: *const windows::Win32::Networking::WinSock::SOCKADDR) -> Option<Ipv6Addr> {
    if ptr.is_null() {
        return None;
    }
    unsafe {
        let sockaddr = &*(ptr as *const SOCKADDR_IN6);
        if sockaddr.sin6_family != AF_INET6 {
            return None;
        }
        Some(Ipv6Addr::from(sockaddr.sin6_addr.u.Byte))
    }
}

fn is_physical(adapter: &IP_ADAPTER_ADDRESSES_LH) -> bool {
    let mut row = MIB_IF_ROW2 {
        InterfaceLuid: adapter.Luid,
        ..Default::default()
    };
    if unsafe { GetIfEntry2(&mut row) } != NO_ERROR {
        return false;
    }
    let flags = row.InterfaceAndOperStatusFlags._bitfield;
    flags & IF_FLAG_HARDWARE_INTERFACE != 0
        && flags & IF_FLAG_CONNECTOR_PRESENT != 0
        && row.PhysicalMediumType != NdisPhysicalMediumBluetooth
}

pub fn adapter_to_slu_net_adapter(
    adapter: &IP_ADAPTER_ADDRESSES_LH,
    is_default: bool,
    captive_portal: bool,
) -> Result<NetworkAdapter> {
    unsafe {
        let mac_len = (adapter.PhysicalAddressLength as usize).min(adapter.PhysicalAddress.len());
        let mac_address = adapter.PhysicalAddress[..mac_len]
            .iter()
            .map(|b| format!("{b:02x}"))
            .join(":");

        let status = if adapter.OperStatus == IfOperStatusUp {
            AdapterStatus::Up
        } else {
            AdapterStatus::Down
        };

        Ok(NetworkAdapter {
            dns_suffix: WindowsString::from(adapter.DnsSuffix).to_string(),
            name: WindowsString::from(adapter.FriendlyName).to_string(),
            description: WindowsString::from(adapter.Description).to_string(),
            mac: mac_address,
            status,
            ipv4: get_ipv4(adapter),
            gateway: get_gateway(adapter),
            ipv6: get_ipv6(adapter),
            is_default,
            is_physical: is_physical(adapter),
            captive_portal,
            interface_type: InterfaceType::from(adapter.IfType)
                .to_string()
                .replace("IF_TYPE_", ""),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv6Addr;

    use super::score_ipv6;

    #[test]
    fn ipv6_prefers_global_over_ula_over_link_local() {
        let link_local: Ipv6Addr = "fe80::1".parse().unwrap();
        let ula: Ipv6Addr = "fd00::1".parse().unwrap();
        let global: Ipv6Addr = "2001:db8::1".parse().unwrap();
        assert!(score_ipv6(&global) > score_ipv6(&ula));
        assert!(score_ipv6(&ula) > score_ipv6(&link_local));
    }
}
