use axum::http::HeaderMap;
use ipnet::IpNet;
use std::net::IpAddr;

fn trusted(ip: IpAddr, proxies: &[IpNet]) -> bool {
    proxies.iter().any(|n| n.contains(&ip))
}

/// The client's address. Forwarding headers count only when the direct peer is a trusted proxy.
pub fn client_ip(peer: IpAddr, headers: &HeaderMap, proxies: &[IpNet]) -> IpAddr {
    let mut current = peer.to_canonical();
    if !trusted(current, proxies) {
        return current;
    }
    let values: Vec<&str> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .collect();
    // Right to left: each trusted hop vouches for the address before it.
    for value in values.iter().rev() {
        let Ok(ip) = value.parse::<IpAddr>() else {
            break;
        };
        current = ip.to_canonical();
        if !trusted(current, proxies) {
            break;
        }
    }
    current
}

/// True when an untrusted private address sends forwarding headers, which usually means a proxy
/// is missing from the trusted list.
pub fn looks_like_unlisted_proxy(peer: IpAddr, headers: &HeaderMap, proxies: &[IpNet]) -> bool {
    let peer = peer.to_canonical();
    let private = match peer {
        IpAddr::V4(a) => a.is_private() || a.is_loopback(),
        IpAddr::V6(a) => a.is_unique_local() || a.is_loopback(),
    };
    private && headers.contains_key("x-forwarded-for") && !trusted(peer, proxies)
}

/// Network part only: /24 for IPv4 and /48 for IPv6.
pub fn shorten(ip: IpAddr) -> String {
    let len = if ip.is_ipv4() { 24 } else { 48 };
    IpNet::new(ip, len)
        .expect("valid prefix")
        .trunc()
        .to_string()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn run(peer: &str, forwarded: &[&str]) -> String {
        let mut h = HeaderMap::new();
        for f in forwarded {
            h.append("x-forwarded-for", f.parse().unwrap());
        }
        let proxies = [
            "172.30.0.1/32".parse().unwrap(),
            "10.0.0.0/8".parse().unwrap(),
        ];
        client_ip(peer.parse().unwrap(), &h, &proxies).to_string()
    }

    #[test]
    fn ignores_headers_from_untrusted_peers() {
        assert_eq!(run("198.51.100.9", &["203.0.113.7"]), "198.51.100.9");
    }

    #[test]
    fn uses_first_untrusted_address_from_the_right() {
        assert_eq!(run("172.30.0.1", &["203.0.113.7"]), "203.0.113.7");
        assert_eq!(
            run("172.30.0.1", &["1.1.1.1, 203.0.113.7, 10.0.0.4"]),
            "203.0.113.7"
        );
        assert_eq!(
            run("172.30.0.1", &["1.1.1.1", "203.0.113.7"]),
            "203.0.113.7"
        );
        assert_eq!(run("::ffff:172.30.0.1", &["2001:db8::1"]), "2001:db8::1");
    }

    #[test]
    fn stops_at_garbage_and_handles_missing_header() {
        assert_eq!(run("172.30.0.1", &["203.0.113.7, nonsense"]), "172.30.0.1");
        assert_eq!(run("172.30.0.1", &[]), "172.30.0.1");
    }

    #[test]
    fn shortens() {
        assert_eq!(shorten("203.0.113.7".parse().unwrap()), "203.0.113.0/24");
        assert_eq!(
            shorten("2001:db8:1:2::3".parse().unwrap()),
            "2001:db8:1::/48"
        );
    }
}
