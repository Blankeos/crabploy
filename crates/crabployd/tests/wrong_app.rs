//! While an app's container is down, Docker can hand its address to a different container. The
//! proxy must then answer "restarting" for that app and never forward its visitors to whatever
//! now answers at the old address. Real Docker; skipped (and saying so) without it.

mod common;

use std::time::Duration;

use crate::common::*;
use crabploy_types::{network_name, Health, StatusResponse, StreamLine};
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

/// The restart test runs the real start-up clean-up of its daemon, so the tests here never run
/// at the same time.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn ok(lines: &[StreamLine]) {
    assert!(
        matches!(result_of(lines), StreamLine::Ok(_)),
        "expected a successful deploy, got {lines:#?}"
    );
}

fn docker(args: &[&str]) -> String {
    let out = std::process::Command::new("docker")
        .args(args)
        .output()
        .expect("docker cli");
    assert!(
        out.status.success(),
        "docker {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn ip_of(container: &str, network: &str) -> String {
    docker(&[
        "inspect",
        "-f",
        &format!("{{{{(index .NetworkSettings.Networks \"{network}\").IPAddress}}}}"),
        container,
    ])
}

/// Another app's container on the same network, answering "B" on the same port as the test app.
/// Docker gives it the lowest free address, which is the one the stopped app just left.
fn intruder(name: &str, network: &str) -> String {
    docker(&[
        "run",
        "-d",
        "--name",
        name,
        "--label",
        &format!("crabploy.app={name}"),
        "--network",
        network,
        &busybox_image(),
        "sh",
        "-c",
        "mkdir -p /www && echo B > /www/index.html && echo ok > /www/up && httpd -f -p 3000 -h /www",
    ])
}

async fn health_of(d: &Daemon, app: &str) -> Health {
    let r = call(d.api, Method::GET, "/v1/status", Some(KEY), None).await;
    let st: StatusResponse = serde_json::from_str(&r.body).unwrap();
    st.apps.into_iter().find(|a| a.name == app).unwrap().health
}

/// What visitors of `host` get right now.
async fn visit(d: &Daemon, host: &str) -> (u16, String) {
    get(d.proxy, host, "/").await.unwrap_or((0, String::new()))
}

/// Keep visiting `host` for `rounds` requests: none may ever see B's page.
async fn never_b(d: &Daemon, host: &str, rounds: usize) -> Vec<u16> {
    let mut seen = Vec::new();
    for _ in 0..rounds {
        let (status, body) = visit(d, host).await;
        assert_ne!(body, "B", "a visitor of {host} was sent to another app");
        seen.push(status);
    }
    seen
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_app_answers_restarting_and_never_the_app_that_took_its_address() {
    need_docker!();
    let _serial = ONE_AT_A_TIME.lock().await;
    let d = start_daemon().await;
    let app = unique("wa");
    let host = format!("{app}.test");
    let _leftovers = Leftovers(app.clone());
    ok(&deploy(&d, &spec(&app, &host), "v1", &[]).await);
    let container = containers_of(&d, &app).await.remove(0);
    let network = network_name("");
    let old_ip = ip_of(&container, &network);
    assert_eq!(visit(&d, &host).await, (200, "v1".into()));

    // A's container stops (a crash, a restart): visitors get "restarting" at once
    docker(&["stop", "-t", "1", &container]);
    let wait = Deadline::new(
        "the app's routes to be marked down",
        Duration::from_secs(10),
    );
    while visit(&d, &host).await.0 != 503 {
        wait.tick().await;
    }

    // another app's container takes the address A left
    let b = unique("intruder");
    let _b_leftovers = Leftovers(b.clone());
    intruder(&b, &network);
    assert_eq!(
        ip_of(&b, &network),
        old_ip,
        "the test needs the other container on A's old address"
    );
    let b_ip = ip_of(&b, &network);
    let wait = Deadline::new(
        "the other app to answer at A's old address",
        Duration::from_secs(15),
    );
    while !std::net::TcpStream::connect(format!("{b_ip}:3000")).is_ok() {
        wait.tick().await;
    }
    let seen = never_b(&d, &host, 50).await;
    assert!(seen.iter().all(|s| *s == 503), "A's visitors got {seen:?}");
    // B answers A's health check at that address, and `status` still says A is down
    assert_eq!(health_of(&d, &app).await, Health::Unhealthy);

    // A comes back (on a new address, since B holds its old one): traffic goes back to A
    docker(&["start", &container]);
    assert_ne!(ip_of(&container, &network), old_ip);
    let wait = Deadline::new("visitors to reach A again", Duration::from_secs(30));
    loop {
        let (status, body) = visit(&d, &host).await;
        assert_ne!(body, "B", "a visitor of {host} was sent to another app");
        if (status, body.as_str()) == (200, "v1") {
            break;
        }
        wait.tick().await;
    }
    assert_eq!(health_of(&d, &app).await, Health::Healthy);
    cleanup(&d, &app).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_that_restarts_while_the_app_is_down_never_sends_its_visitors_elsewhere() {
    need_docker!();
    let _serial = ONE_AT_A_TIME.lock().await;
    let dir = std::env::temp_dir().join(unique("crabploy-wa"));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("state.db");
    let cfg = test_config(18080);
    let first = start_daemon_with(cfg.clone(), crabployd::store::Store::open(&db).unwrap()).await;
    let app = unique("wa");
    let host = format!("{app}.test");
    let _leftovers = Leftovers(app.clone());
    ok(&deploy(&first, &spec(&app, &host), "v1", &[]).await);
    let container = containers_of(&first, &app).await.remove(0);
    let network = network_name("");
    let old_ip = ip_of(&container, &network);
    drop(first);

    // While the daemon is down (a host reboot), A stops and another container takes its address.
    docker(&["stop", "-t", "1", &container]);
    let b = unique("intruder");
    let _b_leftovers = Leftovers(b.clone());
    intruder(&b, &network);
    assert_eq!(
        ip_of(&b, &network),
        old_ip,
        "the test needs B on A's old address"
    );

    // The daemon starts again: it starts A (on a new address) and must never route to B.
    let second = start_daemon_with(cfg, crabployd::store::Store::open(&db).unwrap()).await;
    crabployd::engine::restore_on_start(&second.state).await;
    let wait = Deadline::new("visitors to reach A again", Duration::from_secs(30));
    loop {
        let (status, body) = visit(&second, &host).await;
        assert_ne!(body, "B", "a visitor of {host} was sent to another app");
        if (status, body.as_str()) == (200, "v1") {
            break;
        }
        wait.tick().await;
    }
    never_b(&second, &host, 20).await;
    cleanup(&second, &app).await;
    let _ = std::fs::remove_dir_all(&dir);
}
