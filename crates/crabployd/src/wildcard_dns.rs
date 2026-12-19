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

/// Whether a host is already a generated name (`*.<ip>.sslip.io`).
pub fn is_generated(host: &str) -> bool {
    host.ends_with(&format!(".{PROVIDER}"))
}

/// The generated address a preview gets while its own host has no DNS record (ADR 0041):
/// `pr-3.myapp.example.com` -> `pr-3-myapp-example.203-0-113-10.sslip.io`.
///
/// It depends only on the host and the address, so every service of a multi-service preview
/// that shares a host gets the same generated one. The top-level domain is dropped to keep it
/// short. A double dash never appears (Let's Encrypt refuses `ab--` style labels), and a label
/// longer than 63 characters is cut and ends in a short hash of the host, so it stays unique.
pub fn preview_fallback_host(host: &str, ip: Ipv4Addr) -> String {
    let parts: Vec<&str> = host.split('.').collect();
    let keep = if parts.len() > 2 {
        &parts[..parts.len() - 1]
    } else {
        &parts[..]
    };
    let mut label = String::with_capacity(host.len());
    for c in keep.join("-").chars() {
        let c = c.to_ascii_lowercase();
        let c = if c.is_ascii_alphanumeric() { c } else { '-' };
        if c == '-' && label.ends_with('-') {
            continue;
        }
        label.push(c);
    }
    let mut label = label.trim_matches('-').to_owned();
    if label.len() > 63 {
        let hash = short_hash(host);
        label.truncate(63 - hash.len() - 1);
        label = format!("{}-{hash}", label.trim_end_matches('-'));
    }
    let o = ip.octets();
    format!("{label}.{}-{}-{}-{}.{PROVIDER}", o[0], o[1], o[2], o[3])
}

/// Six hex digits of FNV-1a: stable across versions and platforms (no std hasher).
fn short_hash(s: &str) -> String {
    let mut h: u32 = 0x811c_9dc5;
    for b in s.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    format!("{:06x}", h & 0x00ff_ffff)
}

/// The wildcard record that covers every preview of a host: `pr-3.myapp.example.com` ->
/// `*.myapp.example.com`.
pub fn wildcard_record(preview_host: &str) -> String {
    match preview_host.split_once('.') {
        Some((_, rest)) => format!("*.{rest}"),
        None => format!("*.{preview_host}"),
    }
}

/// Give a preview a working address (ADR 0041). Each of its own hosts that does not point at
/// `ip` (`points_here` says, from a DNS lookup) is swapped for its generated address, and the
/// first one it wanted is kept in `wanted_host` for the hint. Hosts that already point here,
/// generated hosts and internal apps are left alone, so once the record exists the next deploy
/// uses the preview's own host again. Not a preview: nothing changes.
pub fn choose_preview_hosts(
    spec: &mut crabploy_types::AppSpec,
    ip: Ipv4Addr,
    points_here: impl Fn(&str) -> bool,
) {
    spec.wanted_host.clear();
    if spec.preview.is_empty() {
        return;
    }
    let mut wanted = String::new();
    let mut swap = |host: &mut String| {
        if host.is_empty() || is_generated(host) || points_here(host) {
            return;
        }
        if wanted.is_empty() {
            wanted = host.clone();
        }
        *host = preview_fallback_host(host, ip);
    };
    swap(&mut spec.domain);
    for r in &mut spec.routes {
        swap(&mut r.host);
    }
    spec.wanted_host = wanted;
}

/// The hint for a preview on a generated address, if it is on one.
pub fn dns_hint(
    spec: &crabploy_types::AppSpec,
    ip: Option<IpAddr>,
) -> Option<crabploy_types::DnsHint> {
    if spec.wanted_host.is_empty() {
        return None;
    }
    Some(crabploy_types::DnsHint {
        host: spec.wanted_host.clone(),
        record: wildcard_record(&spec.wanted_host),
        kind: "A".into(),
        value: ip
            .map(|i| i.to_string())
            .unwrap_or_else(|| "<this server's IP>".into()),
    })
}

/// For `crabploy git connect`: the hint, when previews of an app served on `domain` would get a
/// generated address because `*.<domain>` has no record pointing here yet. One lookup of a name
/// the wildcard would cover. None for generated and internal domains, without `public_ip`, and
/// once the record exists.
pub async fn connect_hint(domain: &str, ip: Option<IpAddr>) -> Option<crabploy_types::DnsHint> {
    preview_dns(domain, ip).await.hint
}

/// The Previews tab's line (ADR 0041): where previews of an app on `domain` are served, read
/// live from DNS. One lookup of a name the wildcard would cover.
pub async fn preview_dns(domain: &str, ip: Option<IpAddr>) -> crabploy_types::PreviewDnsResponse {
    let none = crabploy_types::PreviewDnsResponse {
        state: "none".into(),
        domain: String::new(),
        own: String::new(),
        generated: String::new(),
        hint: None,
        access: String::new(),
    };
    if domain.is_empty() || domain == crabploy_types::AUTO_DOMAIN || is_generated(domain) {
        return none;
    }
    let Some(v4) = ip.and_then(|i| check_public_ip(i).ok()) else {
        return none;
    };
    let own = format!("pr-<n>.{domain}");
    let generated =
        preview_fallback_host(&format!("pr-0.{domain}"), v4).replacen("pr-0-", "pr-<n>-", 1);
    let here = points_to(&crabploy_types::preview_domain(domain, "pr-1"), v4).await;
    crabploy_types::PreviewDnsResponse {
        state: if here { "own" } else { "generated" }.into(),
        domain: domain.to_owned(),
        hint: (!here).then(|| crabploy_types::DnsHint {
            host: own.clone(),
            record: format!("*.{domain}"),
            kind: "A".into(),
            value: v4.to_string(),
        }),
        own,
        generated,
        access: String::new(),
    }
}

/// Whether `host` resolves to `ip`, asked of the system resolver, waiting at most 3 seconds. Any
/// failure (no record, timeout) counts as no.
pub async fn points_to(host: &str, ip: Ipv4Addr) -> bool {
    let lookup = tokio::net::lookup_host((host, 443));
    match tokio::time::timeout(std::time::Duration::from_secs(3), lookup).await {
        Ok(Ok(addrs)) => addrs.into_iter().any(|a| a.ip() == IpAddr::V4(ip)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip() -> Ipv4Addr {
        "203.0.113.10".parse().unwrap()
    }

    fn preview(domain: &str, routes: &[&str]) -> crabploy_types::AppSpec {
        let mut s: crabploy_types::AppSpec = serde_json::from_value(serde_json::json!({
            "name": "myapp--pr-3",
            "image": "nginx",
            "domain": domain,
            "preview": "pr-3",
        }))
        .unwrap();
        s.routes = routes
            .iter()
            .map(|h| crabploy_types::AppRoute {
                host: (*h).into(),
                path: "/api".into(),
                port: 0,
                strip_prefix: false,
            })
            .collect();
        s
    }

    #[test]
    fn fallback_host_shape() {
        assert_eq!(
            preview_fallback_host("pr-3.myapp.example.com", ip()),
            "pr-3-myapp-example.203-0-113-10.sslip.io"
        );
        assert_eq!(
            preview_fallback_host("pr-3.example.com", ip()),
            "pr-3-example.203-0-113-10.sslip.io"
        );
        // no double dash, even from a label that has one
        let h = preview_fallback_host("ab--c.my-app.example.com", ip());
        assert!(!h.contains("--"), "{h}");
        // long hosts are cut, stay unique and stay valid
        let a = format!("pr-30.{}.example.com", "a".repeat(60));
        let b = format!("pr-31.{}.example.com", "a".repeat(60));
        let (ha, hb) = (
            preview_fallback_host(&a, ip()),
            preview_fallback_host(&b, ip()),
        );
        assert_ne!(ha, hb);
        for h in [&ha, &hb] {
            assert!(
                h.split('.').all(|l| l.len() <= 63 && !l.ends_with('-')),
                "{h}"
            );
            assert!(crabploy_types::validate_domain(h).is_ok(), "{h}");
        }
    }

    #[test]
    fn no_record_means_a_generated_address_and_a_hint() {
        let mut s = preview("pr-3.myapp.example.com", &["pr-3.myapp.example.com"]);
        choose_preview_hosts(&mut s, ip(), |_| false);
        assert_eq!(s.domain, "pr-3-myapp-example.203-0-113-10.sslip.io");
        // a route on the same host moves to the same address, so paths keep working together
        assert_eq!(s.routes[0].host, s.domain);
        assert_eq!(s.wanted_host, "pr-3.myapp.example.com");
        let hint = dns_hint(&s, Some(IpAddr::V4(ip()))).unwrap();
        assert_eq!(hint.record, "*.myapp.example.com");
        assert_eq!(hint.value, "203.0.113.10");
        assert_eq!(
            hint.line(),
            "Want pr-3.myapp.example.com? Keep your myapp.example.com record and add a second one next to it: *.myapp.example.com A 203.0.113.10 (DNS only, not proxied)"
        );
    }

    #[test]
    fn a_record_that_points_here_keeps_the_own_host_and_no_hint() {
        let mut s = preview("pr-3.myapp.example.com", &[]);
        // an earlier deploy fell back; the record now exists
        s.wanted_host = "pr-3.myapp.example.com".into();
        choose_preview_hosts(&mut s, ip(), |h| h == "pr-3.myapp.example.com");
        assert_eq!(s.domain, "pr-3.myapp.example.com");
        assert!(s.wanted_host.is_empty());
        assert!(dns_hint(&s, None).is_none());
    }

    #[test]
    fn production_generated_and_internal_are_left_alone() {
        let mut prod = preview("myapp.example.com", &[]);
        prod.preview.clear();
        choose_preview_hosts(&mut prod, ip(), |_| false);
        assert_eq!(prod.domain, "myapp.example.com");

        let generated = "myapp--pr-3.203-0-113-10.sslip.io";
        let mut auto = preview(generated, &[]);
        choose_preview_hosts(&mut auto, ip(), |_| false);
        assert_eq!(auto.domain, generated);
        assert!(auto.wanted_host.is_empty());

        let mut internal = preview("", &[]);
        choose_preview_hosts(&mut internal, ip(), |_| false);
        assert_eq!(internal.domain, "");
        assert!(internal.wanted_host.is_empty());
    }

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
