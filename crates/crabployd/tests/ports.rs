//! ADR 0027: a service can publish raw TCP and UDP ports on the server (game servers, relays),
//! against real Docker. Run through `scripts/test-in-linux.sh` (the test container shares the
//! Docker host's network, so 127.0.0.1:<port> is the server's own port, like on a VPS).
//!
//! Each test uses its own host ports so the tests can run side by side.

use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

use crate::common::*;
use crabploy_types::{code, AppSpec, StatusResponse, StreamLine};
use hyper::Method;

macro_rules! need_docker {
    () => {
        if let Some(why) = skip_reason() {
            eprintln!("SKIPPED: {why}");
            return;
        }
        ensure_test_images();
    };
}

fn ok(lines: &[StreamLine]) -> &crabploy_types::DeployOk {
    match result_of(lines) {
        StreamLine::Ok(o) => o,
        other => panic!("expected a successful deploy, got {other:?}\nall lines: {lines:#?}"),
    }
}

fn err(lines: &[StreamLine]) -> &crabploy_types::ErrorBody {
    match result_of(lines) {
        StreamLine::Err(e) => &e.error,
        other => panic!("expected a rejected deploy, got {other:?}"),
    }
}

fn events(lines: &[StreamLine]) -> Vec<String> {
    lines
        .iter()
        .filter_map(|l| match l {
            StreamLine::Event(e) => Some(format!("{}:{}", e.event, e.status)),
            _ => None,
        })
        .collect()
}

/// An internal service (no web address) that serves its own version over HTTP on `tcp` and
/// echoes UDP datagrams on `udp`.
fn game(app: &str, tcp: u16, udp: u16) -> AppSpec {
    let mut s = spec(app, "");
    s.port = tcp;
    s.health = "tcp".into();
    s.strategy = crabploy_types::Strategy::Recreate;
    s.ports = vec![tcp.to_string(), format!("{udp}/udp")];
    s.command = Some(vec![
        "sh".into(),
        "-c".into(),
        format!("httpd -f -p {tcp} -h /www & while true; do nc -u -l -p {udp} -e cat; done"),
    ]);
    s
}

fn http_body(port: u16) -> Result<String, String> {
    use std::io::{Read, Write};
    let mut c = TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_secs(2),
    )
    .map_err(|e| e.to_string())?;
    c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    c.write_all(b"GET / HTTP/1.0\r\n\r\n")
        .map_err(|e| e.to_string())?;
    let mut out = String::new();
    c.read_to_string(&mut out).map_err(|e| e.to_string())?;
    Ok(out
        .rsplit("\r\n\r\n")
        .next()
        .unwrap_or("")
        .trim()
        .to_owned())
}

fn udp_echo(port: u16) -> Result<String, String> {
    let s = UdpSocket::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    s.send_to(b"ping-from-test", ("127.0.0.1", port))
        .map_err(|e| e.to_string())?;
    let mut buf = [0u8; 64];
    let n = s.recv(&mut buf).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&buf[..n]).trim().to_owned())
}

fn tcp_open(port: u16) -> bool {
    TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_millis(500),
    )
    .is_ok()
}

fn wait_until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting for: {what}");
}

#[tokio::test(flavor = "multi_thread")]
async fn tcp_and_udp_ports_answer_on_the_server_and_destroy_frees_them() {
    need_docker!();
    let d = start_daemon().await;
    let app = unique("gs-basic");
    let s = game(&app, 19101, 19102);

    let lines = deploy(&d, &s, "v1", &[]).await;
    ok(&lines);
    assert!(events(&lines).contains(&"health:ok".to_string()));
    assert_eq!(http_body(19101).unwrap(), "v1", "TCP port");
    assert_eq!(udp_echo(19102).unwrap(), "ping-from-test", "UDP port");

    // status lists the ports
    let r = call(d.api, Method::GET, "/v1/status", Some(KEY), None).await;
    let st: StatusResponse = serde_json::from_str(&r.body).unwrap();
    let me = st.apps.iter().find(|a| a.name == app).unwrap();
    assert_eq!(me.ports, ["19101", "19102/udp"]);

    // destroy gives the ports back
    cleanup(&d, &app).await;
    wait_until("tcp port freed", || !tcp_open(19101));
    assert!(containers_of(&d, &app).await.is_empty());
    assert!(
        udp_echo(19102).is_err(),
        "nothing should answer on the UDP port after destroy"
    );
    std::net::TcpListener::bind("127.0.0.1:19101").expect("the host port can be bound again");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_port_range_is_published_in_full() {
    need_docker!();
    let d = start_daemon().await;
    let app = unique("gs-range");
    let mut s = game(&app, 19111, 19112);
    s.ports = vec!["19111".into(), "19112-19116/udp".into()];
    ok(&deploy(&d, &s, "v1", &[]).await);
    // every UDP port of the range reaches the container; only 19112 has a listener, so we check
    // the Docker side: the container publishes six UDP ports and one TCP port
    let published = d.state.docker.published_ports().await.unwrap();
    let mine: Vec<_> = published
        .iter()
        .filter(|(_, name, _)| name.starts_with(&app))
        .map(|(_, _, p)| (p.host, p.proto))
        .collect();
    for port in 19112..=19116u16 {
        assert!(
            mine.contains(&(port, crabploy_types::Proto::Udp)),
            "udp {port} missing in {mine:?}"
        );
    }
    assert!(mine.contains(&(19111, crabploy_types::Proto::Tcp)));
    cleanup(&d, &app).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_app_wanting_the_same_host_port_is_refused_and_nothing_is_stopped() {
    need_docker!();
    let d = start_daemon().await;
    let (first, second) = (unique("gs-one"), unique("gs-two"));
    ok(&deploy(&d, &game(&first, 19121, 19122), "v1", &[]).await);

    // same TCP port, different UDP port
    let lines = deploy(&d, &game(&second, 19121, 19123), "v1", &[]).await;
    let e = err(&lines);
    assert_eq!(e.code, code::START_FAILED);
    assert!(
        e.message.contains("19121") && e.message.contains(&first),
        "the message names the port and who holds it: {}",
        e.message
    );
    assert!(
        containers_of(&d, &second).await.is_empty(),
        "nothing was started for the refused app"
    );
    // the first one never noticed
    assert_eq!(http_body(19121).unwrap(), "v1");
    assert_eq!(udp_echo(19122).unwrap(), "ping-from-test");
    cleanup(&d, &first).await;
    cleanup(&d, &second).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_container_that_is_not_ours_on_the_port_is_named() {
    need_docker!();
    let d = start_daemon().await;
    let holder = format!("crabploy-test-holder-{}", crabployd::util::random_hex(3));
    let started = std::process::Command::new("docker")
        .args([
            "run",
            "-d",
            "--name",
            &holder,
            "-p",
            "19131:80",
            &busybox_image(),
            "httpd",
            "-f",
            "-p",
            "80",
        ])
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let app = unique("gs-foreign");
    let lines = deploy(&d, &game(&app, 19131, 19132), "v1", &[]).await;
    let e = err(&lines);
    let _ = std::process::Command::new("docker")
        .args(["rm", "-f", &holder])
        .output();
    assert_eq!(e.code, code::START_FAILED);
    assert!(e.message.contains(&holder), "{}", e.message);
    assert!(containers_of(&d, &app).await.is_empty());
    cleanup(&d, &app).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_proxy_ports_cannot_be_taken() {
    need_docker!();
    let d = start_daemon().await;
    let app = unique("gs-proxy");
    let mut s = game(&app, 19141, 19142);
    s.ports = vec!["18080".into()]; // the test daemon's http_listen
    let lines = deploy(&d, &s, "v1", &[]).await;
    let e = err(&lines);
    assert!(e.message.contains("HTTP proxy"), "{}", e.message);
    // port 80/443 never get past validation: the API answers 400 before any stream starts
    s.ports = vec!["443".into()];
    assert!(s.validate().unwrap_err().contains("HTTP proxy"));
    cleanup(&d, &app).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_redeploy_replaces_the_service_with_a_short_gap() {
    need_docker!();
    let d = start_daemon().await;
    let app = unique("gs-redeploy");
    let s = game(&app, 19151, 19152);
    ok(&deploy(&d, &s, "v1", &[]).await);
    assert_eq!(http_body(19151).unwrap(), "v1");

    // a probe that connects every 25 ms while the redeploy runs
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let probe = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let (mut down_since, mut longest) = (None::<Instant>, Duration::ZERO);
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                if tcp_open(19151) {
                    if let Some(t) = down_since.take() {
                        longest = longest.max(t.elapsed());
                    }
                } else if down_since.is_none() {
                    down_since = Some(Instant::now());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            longest
        })
    };
    let lines = deploy(&d, &s, "v2", &[]).await;
    let o = ok(&lines).clone();
    // the probe records a gap only once the port answers again: wait for that, then stop it
    let wait = Deadline::new(
        "the raw port to answer after the deploy",
        Duration::from_secs(10),
    );
    while !tcp_open(19151) {
        wait.tick().await;
    }
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let gap = probe.join().unwrap();
    eprintln!("redeploy gap of the TCP port: {gap:?}");

    assert!(o.previous.is_some());
    assert_eq!(http_body(19151).unwrap(), "v2");
    assert_eq!(udp_echo(19152).unwrap(), "ping-from-test");
    let ev = events(&lines);
    assert!(ev.contains(&"stop:ok".to_string()), "{ev:?}");
    assert!(
        gap < Duration::from_secs(15),
        "the gap should be the stop plus the start, was {gap:?}"
    );
    // the old container is gone: one container left
    assert_eq!(containers_of(&d, &app).await.len(), 1);
    cleanup(&d, &app).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_redeploy_starts_the_previous_version_again() {
    need_docker!();
    let mut cfg = test_config(18080);
    cfg.health_deadline_secs = 3;
    let d = start_daemon_with(cfg, crabployd::store::Store::open_memory().unwrap()).await;
    let app = unique("gs-rollback");
    let good = game(&app, 19161, 19162);
    ok(&deploy(&d, &good, "v1", &[]).await);
    assert_eq!(http_body(19161).unwrap(), "v1");

    // v2 starts but never listens
    let mut broken = good.clone();
    broken.command = Some(vec!["sleep".into(), "3600".into()]);
    let lines = deploy(&d, &broken, "v2", &[]).await;
    let e = err(&lines);
    assert_eq!(e.code, code::HEALTH_CHECK_FAILED, "{e:?}");
    assert!(
        e.message.contains("running again"),
        "the message says the old version is back: {}",
        e.message
    );
    assert!(events(&lines).contains(&"restore:ok".to_string()));

    wait_until("old version answering again", || {
        http_body(19161).is_ok_and(|b| b == "v1")
    });
    assert_eq!(udp_echo(19162).unwrap(), "ping-from-test");
    assert_eq!(
        containers_of(&d, &app).await.len(),
        1,
        "only the old one is left"
    );
    let r = call(d.api, Method::GET, "/v1/status", Some(KEY), None).await;
    let st: StatusResponse = serde_json::from_str(&r.body).unwrap();
    let me = st.apps.iter().find(|a| a.name == app).unwrap();
    assert!(me.image.ends_with(":v1"), "still on v1: {}", me.image);
    cleanup(&d, &app).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_udp_only_service_passes_the_running_check_and_a_crash_is_rejected() {
    need_docker!();
    let mut cfg = test_config(18080);
    cfg.health_deadline_secs = 8;
    let d = start_daemon_with(cfg, crabployd::store::Store::open_memory().unwrap()).await;
    let app = unique("gs-udp");
    let mut s = spec(&app, "");
    s.health = "running".into();
    s.strategy = crabploy_types::Strategy::Recreate;
    s.ports = vec!["19171/udp".into()];
    s.command = Some(vec![
        "sh".into(),
        "-c".into(),
        "while true; do nc -u -l -p 19171 -e cat; done".into(),
    ]);
    let started = Instant::now();
    ok(&deploy(&d, &s, "v1", &[]).await);
    assert!(
        started.elapsed() >= Duration::from_secs(3),
        "the check waits a few seconds for the service to stay up"
    );
    assert_eq!(udp_echo(19171).unwrap(), "ping-from-test");

    // a version that exits is rejected, and the working one comes back
    let mut crash = s.clone();
    crash.command = Some(vec!["sh".into(), "-c".into(), "exit 1".into()]);
    let lines = deploy(&d, &crash, "v2", &[]).await;
    let e = err(&lines);
    assert_eq!(e.code, code::HEALTH_CHECK_FAILED);
    assert!(e.message.contains("running again"), "{}", e.message);
    wait_until("udp service back", || udp_echo(19171).is_ok());
    cleanup(&d, &app).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rollback_works_for_a_service_with_ports() {
    need_docker!();
    let d = start_daemon().await;
    let app = unique("gs-rb");
    let s = game(&app, 19181, 19182);
    ok(&deploy(&d, &s, "v1", &[]).await);
    ok(&deploy(&d, &s, "v2", &[]).await);
    assert_eq!(http_body(19181).unwrap(), "v2");
    let r = call(
        d.api,
        Method::POST,
        &format!("/v1/apps/{app}/rollback"),
        Some(KEY),
        Some("{}"),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let lines = parse_stream(&r.body);
    ok(&lines);
    assert_eq!(http_body(19181).unwrap(), "v1");
    cleanup(&d, &app).await;
}

/// `game` on the server's own network (ADR 0048), with a web address.
fn host_game(app: &str, tcp: u16, udp: u16) -> AppSpec {
    let mut s = game(app, tcp, udp);
    s.network = Some(crabploy_types::Network::Host);
    s.domain = format!("{app}.test");
    s
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_network_app_deploys_fails_safely_and_rolls_back() {
    need_docker!();
    let mut cfg = test_config(18080);
    cfg.health_deadline_secs = 3;
    let d = start_daemon_with(cfg, crabployd::store::Store::open_memory().unwrap()).await;
    let app = unique("gs-host");
    let published = game(&app, 19201, 19202);
    let host = host_game(&app, 19201, 19202);
    ok(&deploy(&d, &published, "v1", &[]).await);

    // a switch that fails leaves the published version running, and status says so
    let mut broken = host.clone();
    broken.command = Some(vec!["sleep".into(), "3600".into()]);
    err(&deploy(&d, &broken, "v2", &[]).await);
    let r = call(d.api, Method::GET, "/v1/status", Some(KEY), None).await;
    let st: StatusResponse = serde_json::from_str(&r.body).unwrap();
    let me = st.apps.iter().find(|a| a.name == app).unwrap();
    assert_eq!(me.network, None);

    // over to the server's network: same ports, nothing published, and the proxy reaches it
    let o = ok(&deploy(&d, &host, "v2", &[]).await).clone();
    assert_eq!(o.network, Some(crabploy_types::Network::Host));
    assert_eq!(http_body(19201).unwrap(), "v2");
    assert_eq!(udp_echo(19202).unwrap(), "ping-from-test");
    let ours = d.state.docker.published_ports().await.unwrap();
    assert!(!ours.iter().any(|(_, name, _)| name.starts_with(&app)));
    let routes = d.state.router.snapshot();
    let local = SocketAddr::from(([127, 0, 0, 1], 19201));
    assert!(routes.contains(&(host.domain.clone(), local)), "{routes:?}");

    // a version that never listens is taken back
    let lines = deploy(&d, &broken, "v1", &[]).await;
    assert_eq!(err(&lines).code, code::HEALTH_CHECK_FAILED);
    wait_until("the old version back", || {
        http_body(19201).is_ok_and(|b| b == "v2")
    });

    // and back to published ports
    let r = call(
        d.api,
        Method::POST,
        &format!("/v1/apps/{app}/rollback"),
        Some(KEY),
        Some("{}"),
    )
    .await;
    ok(&parse_stream(&r.body));
    assert_eq!(http_body(19201).unwrap(), "v1");
    let ours = d.state.docker.published_ports().await.unwrap();
    assert!(ours.iter().any(|(_, name, _)| name.starts_with(&app)));
    cleanup(&d, &app).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_network_app_is_refused_a_port_that_any_program_holds() {
    need_docker!();
    let d = start_daemon().await;
    let app = unique("gs-host-taken");
    ok(&deploy(&d, &game(&app, 19211, 19212), "v1", &[]).await);
    // no container: a program on the server itself, like SSH
    let _held = UdpSocket::bind("127.0.0.1:19213").unwrap();
    let lines = deploy(&d, &host_game(&app, 19211, 19213), "v2", &[]).await;
    let e = err(&lines);
    assert!(e.message.contains("19213/udp"), "{}", e.message);
    assert!(!events(&lines).contains(&"stop:ok".to_string()));
    assert_eq!(http_body(19211).unwrap(), "v1", "never stopped");

    // a running host-network version may hold a port its `publish` forgot, so listing it later
    // works; a port that something else holds brings the old version back
    ok(&deploy(&d, &host_game(&app, 19211, 19212), "v1", &[]).await);
    let mut forgot = host_game(&app, 19211, 19212);
    forgot.ports = vec!["19212/udp".into()];
    forgot.port = 19212;
    forgot.domain.clear();
    forgot.health = "running".into();
    ok(&deploy(&d, &forgot, "v1", &[]).await);
    ok(&deploy(&d, &host_game(&app, 19211, 19212), "v2", &[]).await);
    let lines = deploy(&d, &host_game(&app, 19211, 19213), "v1", &[]).await;
    assert!(err(&lines).message.contains("19213/udp"));
    assert!(events(&lines).contains(&"restore:ok".to_string()));
    wait_until("the old version back", || {
        http_body(19211).is_ok_and(|b| b == "v2")
    });
    cleanup(&d, &app).await;
}
