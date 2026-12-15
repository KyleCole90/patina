//! `request.remote_ip` (`ActionDispatch::RemoteIp`) and Ruby's `IPAddr`
//! matching, for handlers that check a client address.

use std::net::{IpAddr, SocketAddr};

use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request};

/// The TCP peer, when the server was started with connect info.
pub fn peer<B>(req: &Request<B>) -> Option<IpAddr> {
    req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip())
}

/// `ActionDispatch::RemoteIp::TRUSTED_PROXIES`: loopback and private ranges.
fn trusted(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_loopback() || v.is_private(),
        IpAddr::V6(v) => v.is_loopback() || (v.segments()[0] & 0xfe00) == 0xfc00,
    }
}

fn ips(raw: Option<&str>) -> Vec<IpAddr> {
    raw.map(|s| s.split(',').filter_map(|p| p.trim().parse().ok()).collect()).unwrap_or_default()
}

/// `GetIp#calculate_ip`: the forwarded and client IPs (nearest first) then the
/// peer, minus trusted proxies; else the farthest forwarded one, else the peer.
pub fn remote_ip(headers: &HeaderMap, peer: Option<IpAddr>) -> Option<IpAddr> {
    let h = |n: &str| headers.get(n).and_then(|v| v.to_str().ok());
    let mut list: Vec<IpAddr> = ips(h("x-forwarded-for")).into_iter().rev().collect();
    list.extend(ips(h("client-ip")).into_iter().rev());
    let mut all = list.clone();
    all.extend(peer);
    all.into_iter().find(|ip| !trusted(ip)).or_else(|| list.last().copied()).or(peer)
}

/// `IPAddr.new(filter).include?(IPAddr.new(ip))`: an address, `addr/prefix` or
/// `addr/mask`; `None` for a filter Ruby can't parse.
pub fn ip_filter_includes(filter: &str, ip: IpAddr) -> Option<bool> {
    let filter = filter.trim();
    let (addr, mask) = match filter.split_once('/') {
        Some((a, m)) => (a, Some(m)),
        None => (filter, None),
    };
    let net: IpAddr = addr.parse().ok()?;
    let bits = if net.is_ipv4() { 32 } else { 128 };
    let prefix: u32 = match mask {
        None => bits,
        Some(m) => match m.parse::<u32>() {
            Ok(p) if p <= bits => p,
            Ok(_) => return None,
            Err(_) => {
                // a netmask: its leading ones
                let mk: IpAddr = m.parse().ok()?;
                let v = to_u128(mk);
                let shifted = v << (128 - bits);
                let ones = shifted.leading_ones();
                if shifted << ones != 0 {
                    return None;
                }
                ones
            }
        },
    };
    if net.is_ipv4() != ip.is_ipv4() {
        return Some(false);
    }
    if prefix == 0 {
        return Some(true);
    }
    let keep = |v: u128| v >> (bits - prefix);
    Some(keep(to_u128(net)) == keep(to_u128(ip)))
}

fn to_u128(ip: IpAddr) -> u128 {
    match ip {
        IpAddr::V4(v) => u128::from(u32::from(v)),
        IpAddr::V6(v) => u128::from(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters() {
        let ip: IpAddr = "64.233.160.7".parse().unwrap();
        assert_eq!(ip_filter_includes("64.233.160.0", ip), Some(false));
        assert_eq!(ip_filter_includes("64.233.160.0/24", ip), Some(true));
        assert_eq!(ip_filter_includes("64.233.160.0/255.255.255.0", ip), Some(true));
        assert_eq!(ip_filter_includes("bogus", ip), None);
        assert_eq!(ip_filter_includes("::1", ip), Some(false));
    }

    #[test]
    fn remote() {
        let mut h = HeaderMap::new();
        let peer: Option<IpAddr> = Some("172.18.0.5".parse().unwrap());
        assert_eq!(remote_ip(&h, peer), peer);
        h.insert("x-forwarded-for", "8.8.8.8, 10.0.0.2".parse().unwrap());
        assert_eq!(remote_ip(&h, peer), Some("8.8.8.8".parse().unwrap()));
    }
}
