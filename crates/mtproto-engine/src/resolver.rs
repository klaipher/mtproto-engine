use std::io::{self, ErrorKind};
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};

pub fn parse_literal(host: &str, port: u16) -> Option<SocketAddr> {
    let trimmed = host.trim_start_matches('[').trim_end_matches(']');
    trimmed.parse::<IpAddr>().ok().map(|ip| SocketAddr::new(ip, port))
}

/// The device has no route for IPv4 at all: `connect` failed at once.
pub fn is_ipv4_unroutable(address: SocketAddr, error: &io::Error) -> bool {
    address.is_ipv4()
        && !address.ip().is_loopback()
        && matches!(
            error.kind(),
            ErrorKind::NetworkUnreachable | ErrorKind::HostUnreachable | ErrorKind::AddrNotAvailable
        )
}

/// Looks a name up. An IPv4 address comes here only where the device has no route for IPv4.
pub fn resolve_blocking(host: &str, port: u16) -> Vec<SocketAddr> {
    if let Some(address) = parse_literal(host, port) {
        let synthesized = if address.is_ipv4() { synthesize(address) } else { Vec::new() };
        return if synthesized.is_empty() { vec![address] } else { synthesized };
    }
    let mut addresses: Vec<SocketAddr> = (host, port).to_socket_addrs().map(|iter| iter.collect()).unwrap_or_default();
    addresses.sort_by_key(|address| address.is_ipv6());
    addresses
}

/// The addresses that reach an IPv4 address from here. On an IPv6 network with NAT64 the system's
/// `getaddrinfo` puts the network's prefix in front of it; elsewhere it gives the address back. (The
/// standard library parses the address itself and never asks.)
#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
fn synthesize(address: SocketAddr) -> Vec<SocketAddr> {
    /// `AI_DEFAULT` of <netdb.h>: `AI_V4MAPPED_CFG | AI_ADDRCONFIG`.
    const AI_DEFAULT: libc::c_int = 0x200 | 0x400;
    let Ok(host) = std::ffi::CString::new(address.ip().to_string()) else {
        return Vec::new();
    };
    let hints = libc::addrinfo {
        ai_flags: AI_DEFAULT,
        ai_family: libc::AF_UNSPEC,
        ai_socktype: libc::SOCK_STREAM,
        ai_protocol: 0,
        ai_addrlen: 0,
        ai_canonname: std::ptr::null_mut(),
        ai_addr: std::ptr::null_mut(),
        ai_next: std::ptr::null_mut(),
    };
    let mut list: *mut libc::addrinfo = std::ptr::null_mut();
    // SAFETY: a NUL-terminated name, no service, initialized hints, and `list` for the result.
    if unsafe { libc::getaddrinfo(host.as_ptr(), std::ptr::null(), &hints, &mut list) } != 0 {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut cursor = list;
    while !cursor.is_null() {
        // SAFETY: a non-null node of the list, which is freed only after the loop.
        let entry = unsafe { &*cursor };
        cursor = entry.ai_next;
        if entry.ai_family == libc::AF_INET6 && !entry.ai_addr.is_null() {
            // SAFETY: non-null, and the family says it is a `sockaddr_in6`; it lives as long as the list.
            let socket = unsafe { &*(entry.ai_addr as *const libc::sockaddr_in6) };
            found.push(SocketAddr::new(IpAddr::from(socket.sin6_addr.s6_addr), address.port()));
        }
    }
    // SAFETY: the list `getaddrinfo` allocated, freed once; no reference to it is left.
    unsafe { libc::freeaddrinfo(list) };
    found
}

#[cfg(not(target_vendor = "apple"))]
fn synthesize(_address: SocketAddr) -> Vec<SocketAddr> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ipv4_address_survives_the_lookup_where_there_is_no_nat64() {
        let address: SocketAddr = "127.0.0.1:443".parse().unwrap();
        assert_eq!(resolve_blocking("127.0.0.1", 443), vec![address]);
    }

    #[test]
    fn only_a_missing_ipv4_route_asks_for_a_synthesized_address() {
        let v4: SocketAddr = "149.154.167.51:443".parse().unwrap();
        let v6: SocketAddr = "[2001:67c:4e8:f002::a]:443".parse().unwrap();
        let unreachable = io::Error::from(ErrorKind::NetworkUnreachable);
        assert!(is_ipv4_unroutable(v4, &unreachable));
        assert!(!is_ipv4_unroutable(v6, &unreachable));
        assert!(!is_ipv4_unroutable(v4, &io::Error::from(ErrorKind::ConnectionRefused)));
        assert!(!is_ipv4_unroutable("127.0.0.1:1080".parse().unwrap(), &unreachable));
    }

    #[test]
    fn literals() {
        assert_eq!(parse_literal("149.154.167.51", 443), Some("149.154.167.51:443".parse().unwrap()));
        assert_eq!(parse_literal("[2001:67c:4e8:f002::a]", 443), Some("[2001:67c:4e8:f002::a]:443".parse().unwrap()));
        assert_eq!(parse_literal("2001:67c:4e8:f002::a", 80), Some("[2001:67c:4e8:f002::a]:80".parse().unwrap()));
        assert_eq!(parse_literal("example.com", 443), None);
    }

    #[test]
    fn resolves_localhost() {
        assert!(!resolve_blocking("localhost", 80).is_empty());
    }
}
