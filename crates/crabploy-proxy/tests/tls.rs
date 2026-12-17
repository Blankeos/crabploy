//! ADR 0012 proof 1, local half: certificate serving rules and hot swap.
//! (The real ACME issue/renew half runs against Pebble: scripts/prove-acme.sh.)
//! Scenarios inspired by Haloy's certs_test.go (`RejectsMaliciousSNI`,
//! `DoesNotServePreloadedUnknownCertificate`) and kamal-proxy's cert and redirect tests.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use crabploy_proxy::health::HealthOpts;
use crabploy_proxy::server::{serve_https, HttpOpts};
use crabploy_proxy::tls::{CertEntry, CertStore};
use rustls::pki_types::{CertificateDer, ServerName};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsConnector;

fn fast_health() -> HealthOpts {
    HealthOpts {
        deadline: Duration::from_secs(3),
        interval: Duration::from_millis(50),
        ..HealthOpts::default()
    }
}

/// Self-signed cert for `name`; returns (entry, der so a client can trust it).
fn self_signed(name: &str) -> (CertEntry, CertificateDer<'static>) {
    let ck = rcgen::generate_simple_self_signed(vec![name.to_string()]).unwrap();
    let entry = CertEntry::from_pem(&ck.cert.pem(), &ck.signing_key.serialize_pem()).unwrap();
    (entry, ck.cert.der().clone())
}

fn connector(trusted: &[CertificateDer<'static>]) -> TlsConnector {
    let mut roots = rustls::RootCertStore::empty();
    for c in trusted {
        roots.add(c.clone()).unwrap();
    }
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    TlsConnector::from(Arc::new(cfg))
}

async fn https_get(
    addr: std::net::SocketAddr,
    sni: &str,
    host: &str,
    trusted: &[CertificateDer<'static>],
) -> Result<String, String> {
    let tcp = TcpStream::connect(addr).await.map_err(|e| e.to_string())?;
    let mut tls = connector(trusted)
        .connect(ServerName::try_from(sni.to_owned()).unwrap(), tcp)
        .await
        .map_err(|e| format!("handshake: {e}"))?;
    tls.write_all(
        format!("GET /echo HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .await
    .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let _ = tls.read_to_end(&mut out).await;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

async fn https_proxy() -> (Proxy, std::net::SocketAddr, Backend, Backend) {
    let (a, b) = (backend("A").await, backend("B").await);
    let p = proxy().await;
    p.router
        .swap("a.test", a.addr, &fast_health(), Duration::from_secs(1))
        .await
        .unwrap();
    p.router
        .swap("b.test", b.addr, &fast_health(), Duration::from_secs(1))
        .await
        .unwrap();
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(serve_https(l, p.router.clone(), p.store.clone()));
    (p, addr, a, b)
}

#[tokio::test]
async fn sni_picks_the_right_cert_and_routes_by_host() {
    let (p, addr, _a, _b) = https_proxy().await;
    let (ca, ca_der) = self_signed("a.test");
    let (cb, cb_der) = self_signed("b.test");
    p.store.put("a.test", ca);
    p.store.put("b.test", cb);
    let trusted = [ca_der.clone(), cb_der.clone()];

    let ra = https_get(addr, "a.test", "a.test", &trusted).await.unwrap();
    assert!(
        ra.starts_with("HTTP/1.1 200") && ra.contains("x-forwarded-proto: https"),
        "{ra}"
    );
    let rb = https_get(addr, "b.test", "b.test", &trusted).await.unwrap();
    assert!(rb.contains("x-forwarded-host: b.test"), "{rb}");

    // a.test's cert must not be accepted for b.test (and we never send it for b.test).
    let only_a = [ca_der];
    assert!(https_get(addr, "b.test", "b.test", &only_a).await.is_err());
}

#[tokio::test]
async fn unknown_sni_and_missing_sni_never_get_a_certificate() {
    let (p, addr, _a, _b) = https_proxy().await;
    let (ca, ca_der) = self_signed("a.test");
    p.store.put("a.test", ca);
    let trusted = [ca_der];

    for evil in ["evil.test", "a.test.evil.test", "A.TEST.evil.test"] {
        let err = https_get(addr, evil, evil, &trusted).await.unwrap_err();
        assert!(err.contains("handshake"), "{evil}: {err}");
    }
    // Raw IP, so no SNI at all.
    let tcp = TcpStream::connect(addr).await.unwrap();
    let ip = ServerName::try_from("127.0.0.1").unwrap();
    assert!(connector(&trusted).connect(ip, tcp).await.is_err());
}

#[tokio::test]
async fn a_renewed_cert_is_served_to_new_connections_without_a_restart() {
    let (p, addr, _a, _b) = https_proxy().await;
    let (old, old_der) = self_signed("a.test");
    let old_serial = old.serial_hex.clone();
    p.store.put("a.test", old);
    assert!(
        https_get(addr, "a.test", "a.test", std::slice::from_ref(&old_der))
            .await
            .is_ok()
    );

    let (new, new_der) = self_signed("a.test");
    assert_ne!(old_serial, new.serial_hex);
    p.store.put("a.test", new); // what renew_loop does after a successful ACME order

    // Same listener, same process: the old cert no longer verifies, the new one does.
    assert!(https_get(addr, "a.test", "a.test", &[old_der])
        .await
        .is_err());
    assert!(https_get(addr, "a.test", "a.test", &[new_der])
        .await
        .is_ok());
}

#[tokio::test]
async fn http_redirects_to_https_only_once_a_cert_exists() {
    // (kamal-proxy: TestService_RedirectToHTTPSWhenTLSRequired)
    let a = backend("A").await;
    let p = proxy_with(HttpOpts {
        redirect_to_https: true,
        https_port: 8443,
    })
    .await;
    p.router
        .swap("a.test", a.addr, &fast_health(), Duration::from_secs(1))
        .await
        .unwrap();

    // No cert yet (first deploy, ACME pending): serve over plain HTTP instead of a dead redirect.
    let (status, _) = get(&client(), p.http, "a.test", "/x?y=1").await.unwrap();
    assert_eq!(status, hyper::StatusCode::OK);

    let (entry, _) = self_signed("a.test");
    p.store.put("a.test", entry);
    let req = hyper::Request::builder()
        .uri(format!("http://{}/x?y=1", p.http))
        .header("host", "a.test")
        .body(http_body_util::Empty::<bytes::Bytes>::new())
        .unwrap();
    let resp = client().request(req).await.unwrap();
    assert_eq!(resp.status(), hyper::StatusCode::PERMANENT_REDIRECT);
    assert_eq!(resp.headers()["location"], "https://a.test:8443/x?y=1");
}

// Hardening: the daemon's API host carries passwords and tokens. With
// TLS on it is never forwarded over plain HTTP, not even before its certificate exists (an app
// host still is, so a first deploy works before ACME finishes), and its HTTPS answers tell
// browsers to stay on HTTPS.
#[tokio::test]
async fn the_api_host_is_never_served_in_clear_text_and_its_https_answers_carry_hsts() {
    use std::sync::atomic::Ordering;
    let (api, app) = (backend("API").await, backend("A").await);
    let p = proxy_full(
        HttpOpts {
            redirect_to_https: true,
            https_port: 8443,
        },
        crabploy_proxy::router::RouterOpts {
            secure_hosts: vec!["api.test".into()],
            ..Default::default()
        },
        Default::default(),
    )
    .await;
    for (host, b) in [("api.test", &api), ("a.test", &app)] {
        p.router
            .swap(host, b.addr, &fast_health(), Duration::from_secs(1))
            .await
            .unwrap();
    }

    // no certificate yet: the API host is refused on plain HTTP and nothing reaches the API
    let (status, body) = get(&client(), p.http, "api.test", "/v1/login")
        .await
        .unwrap();
    assert_eq!(status, hyper::StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(
        api.hits.load(Ordering::SeqCst),
        0,
        "the API was reached in clear text"
    );
    let (status, _) = get(&client(), p.http, "a.test", "/").await.unwrap();
    assert_eq!(status, hyper::StatusCode::OK, "app hosts are not affected");

    // with a certificate: plain HTTP redirects, HTTPS answers with HSTS on the API host only
    let (api_cert, api_der) = self_signed("api.test");
    let (app_cert, app_der) = self_signed("a.test");
    p.store.put("api.test", api_cert);
    p.store.put("a.test", app_cert);
    let req = hyper::Request::builder()
        .uri(format!("http://{}/v1/login", p.http))
        .header("host", "api.test")
        .body(http_body_util::Empty::<bytes::Bytes>::new())
        .unwrap();
    let resp = client().request(req).await.unwrap();
    assert_eq!(resp.status(), hyper::StatusCode::PERMANENT_REDIRECT);
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(serve_https(l, p.router.clone(), p.store.clone()));
    let trusted = [api_der, app_der];
    let out = https_get(addr, "api.test", "api.test", &trusted)
        .await
        .unwrap()
        .to_lowercase();
    assert!(out.starts_with("http/1.1 200"), "{out}");
    assert!(
        out.contains("strict-transport-security: max-age=31536000"),
        "{out}"
    );
    let out = https_get(addr, "a.test", "a.test", &trusted)
        .await
        .unwrap()
        .to_lowercase();
    assert!(out.starts_with("http/1.1 200"), "{out}");
    assert!(
        !out.contains("strict-transport-security"),
        "HSTS is the app's own choice: {out}"
    );
}

#[test]
fn renewal_is_due_when_a_third_of_the_lifetime_is_left() {
    let (e, _) = self_signed("a.test");
    let life = e.not_after - e.not_before;
    assert!(life > 0);
    assert!(!e.due_for_renewal(e.not_before + life / 2, 1.0 / 3.0));
    assert!(e.due_for_renewal(e.not_before + life * 2 / 3 + 1, 1.0 / 3.0));
    assert_eq!(e.secs_until_due(e.not_after, 1.0 / 3.0), 0);
}

// ADR 0021 row "TLS: certs": certificates are loaded from disk, so a restart does not ask
// Let's Encrypt again (its rate limits are real).
#[test]
fn certificates_survive_a_restart_and_broken_files_are_skipped() {
    let dir =
        std::env::temp_dir().join(format!("crabploy-certs-{}-{}", std::process::id(), line!()));
    let _ = std::fs::remove_dir_all(&dir);

    let (store, notes) = CertStore::with_dir(&dir);
    assert!(notes.is_empty() && !store.has("a.test"));
    let (entry, _) = self_signed("a.test");
    let serial = entry.serial_hex.clone();
    store.put("A.Test", entry); // host names are case-insensitive
    assert!(dir.join("a.test.crt").exists() && dir.join("a.test.key").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.join("a.test.key"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "private keys must not be readable by others");
    }

    // "restart": a new store over the same directory has the certificate again
    std::fs::write(dir.join("broken.test.crt"), "not pem").unwrap();
    std::fs::write(dir.join("broken.test.key"), "not pem").unwrap();
    let (store2, notes) = CertStore::with_dir(&dir);
    assert_eq!(store2.get("a.test").unwrap().serial_hex, serial);
    assert!(!store2.has("broken.test"));
    assert_eq!(notes.len(), 1, "{notes:?}");

    store2.remove("a.test");
    assert!(!store2.has("a.test") && !dir.join("a.test.crt").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

// Task P3: the zero-downtime swap, but over HTTPS. Workers do a full TLS handshake per request
// while a.test is switched to a new backend; none may fail.
#[tokio::test(flavor = "multi_thread")]
async fn swap_over_https_under_load_has_zero_failures() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let (p, addr, _a, _b) = https_proxy().await;
    let (ca, ca_der) = self_signed("a.test");
    p.store.put("a.test", ca);
    let new_backend = backend("NEW").await;

    let stop = Arc::new(AtomicBool::new(false));
    let (ok, failed) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let workers: Vec<_> = (0..6)
        .map(|_| {
            let (stop, ok, failed) = (stop.clone(), ok.clone(), failed.clone());
            let trusted = [ca_der.clone()];
            tokio::spawn(async move {
                while !stop.load(Ordering::SeqCst) {
                    match https_get(addr, "a.test", "a.test", &trusted).await {
                        Ok(r) if r.starts_with("HTTP/1.1 200") => {
                            ok.fetch_add(1, Ordering::SeqCst);
                        }
                        other => {
                            eprintln!("failure: {other:?}");
                            failed.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                }
            })
        })
        .collect();
    wait_until("the load is running", Duration::from_secs(10), || {
        ok.load(Ordering::SeqCst) >= 10
    })
    .await;
    let report = p
        .router
        .swap(
            "a.test",
            new_backend.addr,
            &fast_health(),
            Duration::from_secs(3),
        )
        .await
        .unwrap();
    // like a real deploy: the old container is stopped right after the drain
    _a.kill();
    wait_until(
        "the new backend served some of the load",
        Duration::from_secs(10),
        || new_backend.hits.load(Ordering::SeqCst) >= 10 && ok.load(Ordering::SeqCst) > 30,
    )
    .await;
    stop.store(true, Ordering::SeqCst);
    for w in workers {
        let _ = w.await;
    }
    assert_eq!(report.abandoned, 0);
    assert_eq!(
        failed.load(Ordering::SeqCst),
        0,
        "requests failed over TLS during the swap"
    );
    assert!(
        ok.load(Ordering::SeqCst) > 30,
        "the loop barely ran: {}",
        ok.load(Ordering::SeqCst)
    );
    assert!(
        new_backend.hits.load(Ordering::SeqCst) > 0,
        "the new backend never got a request"
    );
}
