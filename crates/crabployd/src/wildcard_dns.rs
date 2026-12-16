//! Generated domains: a hostname that resolves to the server's own IP without owning any DNS.
//!
//! A wildcard DNS service answers `anything.203-0-113-10.<provider>` with `203.0.113.10`. An app
//! with `domain = "auto"` gets `<app>.<ip with dashes>.<provider>`, routed by our proxy like any
//! other domain, with a Let's Encrypt certificate ordered the normal way.
//!
//! The provider is one constant on purpose: the TLS and rate-limit facts differ per provider
//! (see ADR 0023), so changing it must be a one-line change.

use std::net::{IpAddr, Ipv4Addr};

/// The wildcard DNS provider. `sslip.io` and `nip.io` are operated together and documented as
/// interchangeable; the `nip.io` page recommends switching to `sslip.io` when a request is rate
/// limited, which is why this is the default. Neither is on the Public Suffix List, so all
/// their users share one Let's Encrypt registered-domain limit (ADR 0023).
pub const PROVIDER: &str = "sslip.io";

/// `ledger` + `203.0.113.10` -> `ledger.203-0-113-10.sslip.io`. IPv4 only for now.
pub fn generated_host(app: &str, ip: Ipv4Addr) -> String {
    let o = ip.octets();
    format!("{app}.{}-{}-{}-{}.{PROVIDER}", o[0], o[1], o[2], o[3])
}

/// A public address that a wildcard DNS name can usefully point at. Private, loopback and
/// link-local addresses are refused: nobody on the internet could reach them, and a certificate
/// could never be issued for the name.
pub fn check_public_ip(ip: IpAddr) -> Result<Ipv4Addr, String> {
    let IpAddr::V4(v4) = ip else {
        return Err("only IPv4 addresses are supported for generated domains for now".into());
    };
    let shared = v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1]); // 100.64.0.0/10
    if v4.is_private()
        || v4.is_loopback()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_broadcast()
        || shared
    {
        return Err(format!(
            "{v4} is not a public address; use the server's public IPv4 address"
        ));
    }
    Ok(v4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostname_shape() {
        assert_eq!(
            generated_host("ledger", "203.0.113.10".parse().unwrap()),
            "ledger.203-0-113-10.sslip.io"
        );
        // every label stays a valid DNS label for the longest app name (40) and address (15)
        let h = generated_host(&"a".repeat(40), "255.255.255.254".parse().unwrap());
        assert!(h.split('.').all(|l| l.len() <= 63), "{h}");
        assert!(crabploy_types::validate_domain(&h).is_ok(), "{h}");
    }

    #[test]
    fn only_public_ipv4_is_accepted() {
        assert!(check_public_ip("203.0.113.10".parse().unwrap()).is_ok());
        for bad in [
            "10.0.0.5",
            "192.168.1.1",
            "172.16.0.1",
            "127.0.0.1",
            "169.254.1.1",
            "0.0.0.0",
            "100.64.0.1",
            "255.255.255.255",
        ] {
            assert!(check_public_ip(bad.parse().unwrap()).is_err(), "{bad}");
        }
        assert!(check_public_ip("2001:db8::1".parse().unwrap()).is_err());
    }
}
