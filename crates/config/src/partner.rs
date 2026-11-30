//! Who may connect to what listens for a partner: single addresses and networks.

use std::net::IpAddr;

/// "203.0.113.7" or "203.0.113.0/24" (IPv6 the same way) as an address and a prefix length.
pub fn parse_allow(s: &str) -> Option<(IpAddr, u8)> {
    let s = s.trim();
    let (addr, bits) = match s.split_once('/') {
        Some((a, b)) => (a.parse::<IpAddr>().ok()?, b.parse::<u8>().ok()?),
        None => {
            let a = s.parse::<IpAddr>().ok()?;
            (a, if a.is_ipv4() { 32 } else { 128 })
        }
    };
    let max = if addr.is_ipv4() { 32 } else { 128 };
    (bits <= max).then_some((addr, bits))
}

fn bits_of(a: IpAddr) -> (u128, u8) {
    match a {
        IpAddr::V4(v) => (u128::from(u32::from(v)), 32),
        IpAddr::V6(v) => match v.to_ipv4_mapped() {
            Some(m) => (u128::from(u32::from(m)), 32),
            None => (u128::from(v), 128),
        },
    }
}

/// Whether `from` is one of the addresses allowed; an empty list allows every address.
pub fn allowed(list: &[String], from: IpAddr) -> bool {
    if list.is_empty() {
        return true;
    }
    let (f, flen) = bits_of(from);
    list.iter().filter_map(|s| parse_allow(s)).any(|(net, bits)| {
        let (n, nlen) = bits_of(net);
        if nlen != flen {
            return false;
        }
        let bits = u32::from(bits.min(nlen));
        let shift = u32::from(nlen) - bits;
        bits == 0 || (n >> shift) == (f >> shift)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_networks() {
        let list = vec!["203.0.113.7".to_string(), "198.51.100.0/24".to_string()];
        assert!(allowed(&list, "203.0.113.7".parse().unwrap()));
        assert!(!allowed(&list, "203.0.113.8".parse().unwrap()));
        assert!(allowed(&list, "198.51.100.200".parse().unwrap()));
        assert!(allowed(&list, "::ffff:198.51.100.3".parse().unwrap()));
        assert!(!allowed(&list, "192.0.2.1".parse().unwrap()));
        assert!(allowed(&[], "192.0.2.1".parse().unwrap()));
        assert!(parse_allow("203.0.113.0/33").is_none());
        assert!(parse_allow("mux.example").is_none());
    }
}
