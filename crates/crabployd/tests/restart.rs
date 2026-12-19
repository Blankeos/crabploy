//! Task S1.9: restart safety, with the real `crabployd` binary and `kill -9`.
//! Needs Docker and a Linux-like network: see `skip_reason` in common.

use std::net::TcpListener as StdListener;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::common::*;
use crabploy_types::{DeploysResponse, StreamLine};
use hyper::Method;

fn free_port() -> u16 {
    StdListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct Server {
    child: Child,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn(config: &std::path::Path) -> Server {
    let child = Command::new(env!("CARGO_BIN_EXE_crabployd"))
        .args(["run", "--config", config.to_str().unwrap()])
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn crabployd");
    Server { child }
}

async fn wait_for_api(addr: std::net::SocketAddr) {
    for _ in 0..100 {
        let client: hyper_util::client::legacy::Client<_, http_body_util::Empty<bytes::Bytes>> =
            hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
                .build_http();
        if client
            .get(format!("http://{addr}/v1/health").parse().unwrap())
            .await
            .is_ok()
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the daemon never answered on {addr}");
}

#[tokio::test(flavor = "multi_thread")]
async fn kill_9_mid_deploy_leaves_the_old_version_serving_and_nothing_orphaned() {
    if let Some(why) = skip_reason() {
        eprintln!("SKIPPED: {why}");
        return;
    }
    ensure_test_images();

    let dir = std::env::temp_dir().join(format!(
        "crabploy-restart-{}",
        crabployd::util::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let (http_port, api_port) = (free_port(), free_port());
    let config = dir.join("server.toml");
    let out = Command::new(env!("CARGO_BIN_EXE_crabployd"))
        .args([
            "init",
            "--host",
            "deploy.test",
            "--no-tls",
            "--config",
            config.to_str().unwrap(),
            "--data-dir",
            dir.join("data").to_str().unwrap(),
            "--http-listen",
            &format!("127.0.0.1:{http_port}"),
            "--api-listen",
            &format!("127.0.0.1:{api_port}"),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    fast_health_probes(&config);
    let key = String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| {
            l.rsplit(": ")
                .next()
                .filter(|k| k.starts_with("cb_"))
                .map(str::to_owned)
        })
        .expect("init prints the key");
    let (api, proxy): (std::net::SocketAddr, std::net::SocketAddr) = (
        format!("127.0.0.1:{api_port}").parse().unwrap(),
        format!("127.0.0.1:{http_port}").parse().unwrap(),
    );

    let (app, host) = (unique("kill9"), format!("{}.test", unique("kill9")));
    let s = spec(&app, &host);
    let post = |tag: &'static str| {
        let (s, key) = (s.clone(), key.clone());
        async move {
            let req = crabploy_types::DeployRequest {
                app: s.clone(),
                tag: tag.into(),
                env: Default::default(),
                registry: None,
                build: None,
            };
            call(
                api,
                Method::POST,
                &format!("/v1/apps/{}/deploys", s.name),
                Some(&key),
                Some(&serde_json::to_string(&req).unwrap()),
            )
            .await
        }
    };

    let mut server = spawn(&config);
    wait_for_api(api).await;
    let first = post("v1").await;
    assert!(
        matches!(parse_stream(&first.body).last(), Some(StreamLine::Ok(_))),
        "{}",
        first.body
    );
    assert_eq!(get(proxy, &host, "/").await.unwrap().1, "v1");

    // Start a deploy of a slow app, then kill -9 the daemon while it waits for health.
    let slow = tokio::spawn(post("slow"));
    // the slow version's container exists (next to the live one) while it waits for health
    let docker = crabployd::docker::Docker::new("/var/run/docker.sock");
    let wait = Deadline::new("the slow version's container", Duration::from_secs(30));
    while docker
        .list_by_label(crabployd::docker::LABEL_APP, Some(&app))
        .await
        .map(|c| c.len())
        .unwrap_or(0)
        < 2
    {
        wait.tick().await;
    }
    server.child.kill().unwrap(); // SIGKILL
    server.child.wait().unwrap();
    let _ = slow.await;
    let during = docker
        .list_by_label(crabployd::docker::LABEL_APP, Some(&app))
        .await
        .unwrap();
    assert_eq!(
        during.len(),
        2,
        "before restart: the live container and the half-deployed one exist"
    );

    // Restart: old version serves again, the half-deployed one is gone.
    let server2 = spawn(&config);
    wait_for_api(api).await;
    let mut ok = false;
    for _ in 0..50 {
        if get(proxy, &host, "/")
            .await
            .map(|(c, b)| c == 200 && b == "v1")
            .unwrap_or(false)
        {
            ok = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(ok, "the old version must serve again after the restart");
    let after = docker
        .list_by_label(crabployd::docker::LABEL_APP, Some(&app))
        .await
        .unwrap();
    assert_eq!(after.len(), 1, "nothing orphaned: {after:?}");

    let r = call(
        api,
        Method::GET,
        &format!("/v1/apps/{app}/deploys"),
        Some(&key),
        None,
    )
    .await;
    let history: DeploysResponse = serde_json::from_str(&r.body).unwrap();
    assert_eq!(history.deploys[0].status, "interrupted");
    assert_eq!(history.deploys[1].status, "live");

    // and the system is healthy: a normal deploy works again
    let again = post("v2").await;
    assert!(
        matches!(parse_stream(&again.body).last(), Some(StreamLine::Ok(_))),
        "{}",
        again.body
    );
    assert_eq!(get(proxy, &host, "/").await.unwrap().1, "v2");

    let _ = call(
        api,
        Method::DELETE,
        &format!("/v1/apps/{app}"),
        Some(&key),
        None,
    )
    .await;
    drop(server2);
}
