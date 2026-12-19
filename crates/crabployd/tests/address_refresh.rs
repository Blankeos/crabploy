//! A container that Docker restarts can come back with a different IP address on its network
//! (a crash under the restart policy, a Docker daemon restart, a host reboot). The proxy and
//! `status` must follow it, both while the daemon keeps running and when the daemon itself
//! starts again. Real Docker; skipped (and saying so) without it.

use std::future::Future;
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

/// The restart test runs the real start-up clean-up, which removes every Crabploy container its
/// own database does not know, so the two tests in this file never run at the same time.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn ok(lines: &[StreamLine]) {
    assert!(
        matches!(result_of(lines), StreamLine::Ok(_)),
        "expected a successful deploy, got {lines:#?}"
    );
}

/// Poll `check` every 200 ms until it is true or `timeout` passes. Returns whether it became true.
async fn eventually<F, Fut>(timeout: Duration, mut check: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if check().await {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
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

/// Stop the app's container, let another container take its address, start it again: it comes
/// back on a different IP. Returns the filler container (remove it when done) and the new IP.
fn move_to_a_new_ip(container: &str, network: &str) -> (String, String) {
    let old = ip_of(container, network);
    // Other tests take addresses on Docker at the same time, so now and then the freed address
    // goes elsewhere and the container gets its old one back: then try again.
    let mut fillers = Vec::new();
    for _ in 0..5 {
        docker(&["stop", "-t", "1", container]);
        fillers.push(docker(&[
            "run",
            "-d",
            "--network",
            network,
            // swept up after the run if this test stops before removing it
            "--label",
            "crabploy.test=1",
            &busybox_image(),
            "sleep",
            "600",
        ]));
        docker(&["start", container]);
        let new = ip_of(container, network);
        if new != old {
            let filler = fillers.pop().unwrap();
            for f in &fillers {
                docker(&["rm", "-f", f]);
            }
            return (filler, new);
        }
    }
    panic!("the container kept its address {old} after five tries");
}

async fn health_of(d: &Daemon, app: &str) -> Health {
    let r = call(d.api, Method::GET, "/v1/status", Some(KEY), None).await;
    let st: StatusResponse = serde_json::from_str(&r.body).unwrap();
    st.apps.into_iter().find(|a| a.name == app).unwrap().health
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_daemon_follows_a_container_that_comes_back_on_a_new_ip() {
    need_docker!();
    let _serial = ONE_AT_A_TIME.lock().await;
    let d = start_daemon().await;
    let app = unique("addr");
    let host = format!("{app}.test");
    ok(&deploy(&d, &spec(&app, &host), "v1", &[]).await);
    let container = containers_of(&d, &app).await.remove(0);
    let network = network_name("");

    let (filler, _) = move_to_a_new_ip(&container, &network);

    let routed = eventually(Duration::from_secs(15), || async {
        matches!(get(d.proxy, &host, "/").await, Ok((200, ref b)) if b == "v1")
    })
    .await;
    let healthy = eventually(Duration::from_secs(15), || async {
        health_of(&d, &app).await == Health::Healthy
    })
    .await;
    docker(&["rm", "-f", &filler]);
    cleanup(&d, &app).await;
    assert!(routed, "the proxy kept sending traffic to the old address");
    assert!(healthy, "status kept probing the old address");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_daemon_routes_to_the_address_a_container_has_now() {
    need_docker!();
    let _serial = ONE_AT_A_TIME.lock().await;
    let dir = std::env::temp_dir().join(unique("crabploy-addr"));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("state.db");
    let first = start_daemon_with(
        test_config(18080),
        crabployd::store::Store::open(&db).unwrap(),
    )
    .await;
    let app = unique("addr");
    let host = format!("{app}.test");
    ok(&deploy(&first, &spec(&app, &host), "v1", &[]).await);
    let container = containers_of(&first, &app).await.remove(0);
    drop(first);

    // While the daemon is down (a host reboot), the container comes back on another address.
    let (filler, _) = move_to_a_new_ip(&container, &network_name(""));

    let second = start_daemon_with(
        test_config(18080),
        crabployd::store::Store::open(&db).unwrap(),
    )
    .await;
    crabployd::engine::restore_on_start(&second.state).await;
    // routes come back once the container answers its health check (they say "restarting" until
    // then), so this waits (bounded) instead of asking once
    let routed = eventually(Duration::from_secs(15), || async {
        matches!(get(second.proxy, &host, "/").await, Ok((200, ref b)) if b == "v1")
    })
    .await;
    let healthy = health_of(&second, &app).await == Health::Healthy;
    docker(&["rm", "-f", &filler]);
    cleanup(&second, &app).await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        routed,
        "after a restart the proxy routed to a stale address"
    );
    assert!(healthy, "after a restart status probed a stale address");
}
