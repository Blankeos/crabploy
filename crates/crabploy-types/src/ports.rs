//! Published ports (ADR 0027): the raw TCP and UDP ports a service opens on the server itself,
//! next to (or instead of) its HTTP route. Game servers, relays, MQTT, SMTP.
//!
//! The text form is Docker's `-p` without the random-port shortcut:
//!
//! ```text
//! "8890"                       host 8890 -> container 8890, TCP
//! "8809/udp"                   UDP
//! "25565:25566"                host 25565 -> container 25566
//! "49152-51200/udp"            a range, the same numbers on both sides
//! "40000-40099:50000-50099"    a range with different numbers (same length)
//! "127.0.0.1:8891:8891"        only on one address of the server
//! ```

use std::fmt;
use std::net::Ipv4Addr;

/// Host TCP ports Crabploy's own proxy owns. A published port can never take them.
pub const RESERVED_TCP_PORTS: [u16; 2] = [80, 443];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proto {
    Tcp,
    Udp,
}

impl Proto {
    pub fn as_str(self) -> &'static str {
        match self {
            Proto::Tcp => "tcp",
            Proto::Udp => "udp",
        }
    }
}

/// One entry of `ports`, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortSpec {
    /// The address of the server to listen on. `None` is every address.
    pub ip: Option<Ipv4Addr>,
    /// First host port.
    pub host: u16,
    /// First port inside the container.
    pub container: u16,
    /// How many ports in a row (1 for a single port).
    pub count: u32,
    pub proto: Proto,
}

impl PortSpec {
    /// Parse one entry. The error names the entry and what to write instead.
    pub fn parse(text: &str) -> Result<PortSpec, String> {
        let bad = |why: &str| {
            format!(
                "ports entry {text:?}: {why} (examples: \"8890\", \"8809/udp\", \"49152-51200/udp\", \"25565:25566\")"
            )
        };
        let t = text.trim();
        let (addr, proto) = match t.split_once('/') {
            Some((a, "tcp")) => (a, Proto::Tcp),
            Some((a, "udp")) => (a, Proto::Udp),
            Some((_, other)) => {
                return Err(bad(&format!(
                    "the protocol must be tcp or udp, not {other:?}"
                )))
            }
            None => (t, Proto::Tcp),
        };
        let parts: Vec<&str> = addr.split(':').collect();
        let (ip, host_s, cont_s) = match parts.as_slice() {
            [h] => (None, *h, *h),
            [h, c] => (None, *h, *c),
            [ip, h, c] => {
                let ip: Ipv4Addr = ip
                    .parse()
                    .map_err(|_| bad("the address must be an IPv4 address like 127.0.0.1"))?;
                (Some(ip), *h, *c)
            }
            _ => return Err(bad("use HOST, HOST:CONTAINER or IP:HOST:CONTAINER")),
        };
        let (host, host_n) = parse_range(host_s).map_err(|w| bad(&w))?;
        let (container, cont_n) = parse_range(cont_s).map_err(|w| bad(&w))?;
        if host_n != cont_n {
            return Err(bad(
                "the host range and the container range must have the same length",
            ));
        }
        Ok(PortSpec {
            ip,
            host,
            container,
            count: host_n,
            proto,
        })
    }

    /// Last host port of the entry.
    pub fn host_end(&self) -> u16 {
        (u32::from(self.host) + self.count - 1) as u16
    }

    /// Every (host port, container port) pair this entry opens.
    pub fn pairs(&self) -> impl Iterator<Item = (u16, u16)> + '_ {
        (0..self.count).map(move |i| (self.host + i as u16, self.container + i as u16))
    }

    /// Do the two entries want a host port in common? The same protocol, an overlapping range
    /// and addresses that can meet (no address means all of them).
    pub fn overlaps(&self, other: &PortSpec) -> bool {
        if self.proto != other.proto {
            return false;
        }
        let ips_meet = match (self.ip, other.ip) {
            (Some(a), Some(b)) => a == b || a.is_unspecified() || b.is_unspecified(),
            _ => true,
        };
        ips_meet && self.host <= other.host_end() && other.host <= self.host_end()
    }
}

impl fmt::Display for PortSpec {
    /// The short form: `8809/udp`, `49152-51200/udp`, `127.0.0.1:8891:8891`. TCP is left out.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let range = |first: u16| {
            if self.count == 1 {
                first.to_string()
            } else {
                format!("{first}-{}", u32::from(first) + self.count - 1)
            }
        };
        if let Some(ip) = self.ip {
            write!(f, "{ip}:{}:{}", range(self.host), range(self.container))?;
        } else if self.host == self.container {
            write!(f, "{}", range(self.host))?;
        } else {
            write!(f, "{}:{}", range(self.host), range(self.container))?;
        }
        if self.proto == Proto::Udp {
            write!(f, "/udp")?;
        }
        Ok(())
    }
}

/// `8890` or `49152-51200` -> (first, how many).
fn parse_range(s: &str) -> Result<(u16, u32), String> {
    let port = |p: &str| -> Result<u16, String> {
        match p.parse::<u16>() {
            Ok(n) if n >= 1 => Ok(n),
            _ => Err(format!("{p:?} is not a port from 1 to 65535")),
        }
    };
    match s.split_once('-') {
        None => Ok((port(s)?, 1)),
        Some((a, b)) => {
            let (a, b) = (port(a)?, port(b)?);
            if b < a {
                return Err(format!("the range {s:?} runs backwards"));
            }
            Ok((a, u32::from(b) - u32::from(a) + 1))
        }
    }
}

/// Check a service's whole `ports` list: every entry parses, none takes a host port that
/// Crabploy's proxy owns, and no two entries of the list want the same host port.
pub fn validate_ports(entries: &[String]) -> Result<Vec<PortSpec>, String> {
    let mut parsed: Vec<PortSpec> = Vec::new();
    for e in entries {
        let p = PortSpec::parse(e)?;
        if p.proto == Proto::Tcp {
            for r in RESERVED_TCP_PORTS {
                if p.host <= r && r <= p.host_end() {
                    return Err(format!(
                        "ports entry {e:?}: host port {r}/tcp belongs to Crabploy's HTTP proxy"
                    ));
                }
            }
        }
        if let Some(other) = parsed.iter().find(|o| o.overlaps(&p)) {
            return Err(format!(
                "ports entries {other} and {p} both want host port {}/{}",
                p.host.max(other.host),
                p.proto.as_str()
            ));
        }
        parsed.push(p);
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PortSpec {
        PortSpec::parse(s).unwrap()
    }

    #[test]
    fn a_bare_port_is_tcp_and_the_same_on_both_sides() {
        let s = p("8890");
        assert_eq!(
            (s.host, s.container, s.count, s.proto),
            (8890, 8890, 1, Proto::Tcp)
        );
        assert_eq!(s.ip, None);
        assert_eq!(s.to_string(), "8890");
    }

    #[test]
    fn udp_and_a_different_container_port() {
        let s = p("25565:25566/udp");
        assert_eq!((s.host, s.container, s.proto), (25565, 25566, Proto::Udp));
        assert_eq!(s.to_string(), "25565:25566/udp");
        assert_eq!(p("8809/udp").to_string(), "8809/udp");
    }

    #[test]
    fn ranges_parse_expand_and_print() {
        let s = p("49152-51200/udp");
        assert_eq!(s.count, 2049);
        assert_eq!(s.host_end(), 51200);
        assert_eq!(s.pairs().next(), Some((49152, 49152)));
        assert_eq!(s.pairs().last(), Some((51200, 51200)));
        assert_eq!(s.to_string(), "49152-51200/udp");
        let d = p("40000-40002:50000-50002");
        let pairs: Vec<_> = d.pairs().collect();
        assert_eq!(pairs, [(40000, 50000), (40001, 50001), (40002, 50002)]);
        assert_eq!(d.to_string(), "40000-40002:50000-50002");
    }

    #[test]
    fn a_range_can_end_at_the_last_port() {
        let s = p("65530-65535/udp");
        assert_eq!(s.count, 6);
        assert_eq!(s.host_end(), 65535);
        assert_eq!(s.pairs().last(), Some((65535, 65535)));
    }

    #[test]
    fn an_address_limits_the_listener() {
        let s = p("127.0.0.1:8891:8891");
        assert_eq!(s.ip, Some(Ipv4Addr::LOCALHOST));
        assert_eq!(s.to_string(), "127.0.0.1:8891:8891");
    }

    #[test]
    fn bad_entries_are_refused_with_the_entry_in_the_message() {
        for bad in [
            "",
            "0",
            "70000",
            "abc",
            "8890/sctp",
            "8890/",
            "1-2-3",
            "2000-1000",
            "100-102:200-300",
            "::1:80:80",
            "1.2.3:80:80",
            "a:b:c:d",
            "8890:",
        ] {
            let e = PortSpec::parse(bad).unwrap_err();
            assert!(e.contains(&format!("{bad:?}")), "{bad}: {e}");
        }
    }

    #[test]
    fn overlap_needs_the_same_protocol_a_shared_port_and_addresses_that_meet() {
        assert!(p("8890").overlaps(&p("8885-8895")));
        assert!(
            !p("8890").overlaps(&p("8890/udp")),
            "tcp and udp are separate"
        );
        assert!(!p("8890").overlaps(&p("8891")));
        assert!(
            p("8890").overlaps(&p("127.0.0.1:8890:8890")),
            "all addresses include loopback"
        );
        assert!(!p("127.0.0.1:8890:8890").overlaps(&p("10.0.0.5:8890:8890")));
    }

    #[test]
    fn a_list_is_checked_as_a_whole() {
        let ok = validate_ports(&["8890".into(), "8809/udp".into(), "49152-51200/udp".into()]);
        assert_eq!(ok.unwrap().len(), 3);
        let dup = validate_ports(&["8890".into(), "8890:9000".into()]).unwrap_err();
        assert!(dup.contains("both want host port 8890/tcp"), "{dup}");
        let reserved = validate_ports(&["443".into()]).unwrap_err();
        assert!(reserved.contains("HTTP proxy"), "{reserved}");
        let in_range = validate_ports(&["1-1000".into()]).unwrap_err();
        assert!(in_range.contains("HTTP proxy"), "{in_range}");
        // 80/udp is not the proxy's; 80/tcp is taken on every address, loopback included
        assert!(validate_ports(&["80/udp".into()]).is_ok());
        assert!(validate_ports(&["127.0.0.1:80:8080".into()]).is_err());
    }
}
