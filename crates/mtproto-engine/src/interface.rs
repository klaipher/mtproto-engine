use std::ffi::CStr;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Calls `visit` with every address of every interface, until it returns false. False when the system
/// does not give the list.
#[allow(unsafe_code)]
fn visit_addresses(mut visit: impl FnMut(&CStr, IpAddr) -> bool) -> bool {
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return false;
    }
    let mut cursor = list;
    while !cursor.is_null() {
        let entry = unsafe { &*cursor };
        cursor = entry.ifa_next;
        if entry.ifa_addr.is_null() || entry.ifa_name.is_null() {
            continue;
        }
        let family = unsafe { (*entry.ifa_addr).sa_family } as i32;
        let address = match family {
            libc::AF_INET => {
                let socket = unsafe { &*(entry.ifa_addr as *const libc::sockaddr_in) };
                IpAddr::V4(Ipv4Addr::from(u32::from_be(socket.sin_addr.s_addr)))
            }
            libc::AF_INET6 => {
                let socket = unsafe { &*(entry.ifa_addr as *const libc::sockaddr_in6) };
                IpAddr::V6(Ipv6Addr::from(socket.sin6_addr.s6_addr))
            }
            _ => continue,
        };
        if !visit(unsafe { CStr::from_ptr(entry.ifa_name) }, address) {
            break;
        }
    }
    unsafe { libc::freeifaddrs(list) };
    true
}

pub fn interface_name_for(address: IpAddr) -> Option<String> {
    let mut found = None;
    visit_addresses(|name, candidate| {
        if candidate == address {
            found = Some(name.to_string_lossy().into_owned());
        }
        found.is_none()
    });
    found
}

/// Every address the device has now; None when the system does not say.
pub fn local_addresses() -> Option<Vec<IpAddr>> {
    let mut addresses = Vec::new();
    let known = visit_addresses(|_, address| {
        addresses.push(address);
        true
    });
    (known && !addresses.is_empty()).then_some(addresses)
}

/// Whether traffic through the interface is cellular data. None when its name does not say: a VPN's
/// tunnel, or a proxy on the device, sends it on over the device's own path.
pub fn is_cellular_interface(name: &str) -> Option<bool> {
    const RELAYS: [&str; 6] = ["lo", "utun", "ipsec", "ppp", "tun", "tap"];
    if name.starts_with("pdp_ip") {
        return Some(true);
    }
    (!RELAYS.iter().any(|relay| name.starts_with(relay))).then_some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_resolves_to_lo0() {
        assert_eq!(interface_name_for(IpAddr::V4(Ipv4Addr::LOCALHOST)).as_deref(), Some("lo0"));
        assert!(local_addresses().unwrap().contains(&IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert_eq!(interface_name_for("192.0.2.1".parse().unwrap()), None);
    }

    #[test]
    fn a_tunnel_does_not_say_what_carries_it() {
        assert_eq!(is_cellular_interface("pdp_ip0"), Some(true));
        assert_eq!(is_cellular_interface("en0"), Some(false));
        for relay in ["utun4", "ipsec0", "ppp0", "lo0"] {
            assert_eq!(is_cellular_interface(relay), None, "{relay}");
        }
    }
}
