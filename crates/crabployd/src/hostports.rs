//! Are the ports an app wants on the server's own network free (ADR 0048)?

use std::io::ErrorKind;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, UdpSocket};
use std::time::Duration;

use crabploy_types::{PortSpec, Proto};

/// The first port of `want` that something on this machine holds, as `22/tcp`. Ports in `except`
/// are not looked at. A port has to stay taken for a moment to count: one that Linux lent to an
/// outgoing connection is soon free again.
pub async fn first_taken(want: Vec<PortSpec>, except: Vec<PortSpec>) -> Option<String> {
    for p in &want {
        for (port, _) in p.pairs() {
            let skip = except
                .iter()
                .any(|e| e.proto == p.proto && (e.host..=e.host_end()).contains(&port));
            if skip || !taken(port, p.proto) {
                continue;
            }
            let mut tries = 0;
            while taken(port, p.proto) {
                tries += 1;
                if tries == 10 {
                    return Some(format!("{port}/{}", p.proto.as_str()));
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
    None
}

/// Try to open it, on IPv4 and IPv6, like the app will. Any other failure (no IPv6 here, a port
/// this user may not open) says nothing about who holds it.
fn taken(port: u16, proto: Proto) -> bool {
    let any = [
        SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)),
        SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)),
    ];
    any.iter().any(|addr| {
        let opened = match proto {
            Proto::Tcp => TcpListener::bind(addr).map(drop),
            Proto::Udp => UdpSocket::bind(addr).map(drop),
        };
        matches!(opened, Err(e) if e.kind() == ErrorKind::AddrInUse)
    })
}
