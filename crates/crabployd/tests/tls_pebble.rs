//! Task S1.5 against Pebble (Let's Encrypt's test CA): the real daemon issues certificates for
//! the hosts it serves (an app and its own API host), serves them over TLS, redirects HTTP to
//! HTTPS, refuses unknown names, and after a `kill -9` reuses the certificates from disk
//! instead of asking again.
//!
//! What this does NOT prove: a real Let's Encrypt order (task P1, needs a public host and DNS).

use std::net::TcpListener as StdListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::common::*;

const PEBBLE: &str = "crabploy-test-pebble";

fn sh(cmd: &str) -> (bool, String) {
    let o = Command::new("sh").args(["-c", cmd]).output().unwrap();
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr),
    )
}

struct Pebble;
impl Drop for Pebble {
    fn drop(&mut self) {
        sh(&format!("docker rm -f {PEBBLE}"));
    }
}

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    StdListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn spawn(config: &Path, log: &Path) -> Server {
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .unwrap();
    Server(
        Command::new(env!("CARGO_BIN_EXE_crabployd"))
            .args(["run", "--config", config.to_str().unwrap()])
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap(),
    )
}

/// The serial of the certificate served for `host` (SNI) on `port`, or None if none is served.
fn served_serial(port: u16, host: &str) -> Option<String> {
    let (_, out) = sh(&format!(
        "echo | openssl s_client -connect 127.0.0.1:{port} -servername {host} 2>/dev/null | openssl x509 -noout -serial 2>/dev/null"
    ));
    out.trim().strip_prefix("serial=").map(str::to_owned)
}

#[tokio::test(flavor = "multi_thread")]
async fn certificates_are_issued_served_redirected_and_reused_after_a_crash() {
    if let Some(why) = skip_reason() {
        eprintln!("SKIPPED: {why}");
        return;
    }
    ensure_test_images();

    // Pebble, with the config copied in (no bind mounts: the Docker host may not share our paths).
    sh(&format!("docker rm -f {PEBBLE}"));
    let pebble_cfg =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../crabploy-proxy/pebble/pebble-config.json");
    let (ok, out) = sh(&format!(
        "docker create --name {PEBBLE} -p 14000:14000 -p 15000:15000 \
         --add-host a.test:host-gateway --add-host d.test:host-gateway -e PEBBLE_VA_NOSLEEP=1 \
         ghcr.io/letsencrypt/pebble:latest -config /test/config/pebble-config.json"
    ));
    assert!(ok, "docker create pebble: {out}");
    let _pebble = Pebble;
    let dir = std::env::temp_dir().join(format!("crabploy-tls-{}", crabployd::util::random_hex(4)));
    std::fs::create_dir_all(&dir).unwrap();
    assert!(
        sh(&format!(
            "docker cp {} {PEBBLE}:/test/config/pebble-config.json",
            pebble_cfg.display()
        ))
        .0
    );
    assert!(
        sh(&format!(
            "docker cp {PEBBLE}:/test/certs/pebble.minica.pem {}/minica.pem",
            dir.display()
        ))
        .0
    );
    assert!(sh(&format!("docker start {PEBBLE}")).0);
    let mut up = false;
    for _ in 0..40 {
        if sh("curl -sk https://localhost:14000/dir")
            .1
            .contains("newNonce")
        {
            up = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(up, "Pebble did not start");
    sh(&format!(
        "curl -sk https://localhost:15000/roots/0 > {}/root.pem",
        dir.display()
    ));

    // The daemon: HTTP on :5002 (where Pebble validates), TLS on a free port, API host d.test.
    let (https_port, api_port) = (free_port(), free_port());
    let config = dir.join("server.toml");
    let init = Command::new(env!("CARGO_BIN_EXE_crabployd"))
        .args([
            "init",
            "--host",
            "d.test",
            "--email",
            "ci@example.com",
            "--config",
            config.to_str().unwrap(),
            "--data-dir",
            dir.join("data").to_str().unwrap(),
            "--http-listen",
            "0.0.0.0:5002",
            "--https-listen",
            &format!("127.0.0.1:{https_port}"),
            "--api-listen",
            &format!("127.0.0.1:{api_port}"),
        ])
        .output()
        .unwrap();
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    fast_health_probes(&config);
    let key = String::from_utf8_lossy(&init.stdout)
        .lines()
        .find_map(|l| {
            l.rsplit(": ")
                .next()
                .filter(|k| k.starts_with("cb_"))
                .map(str::to_owned)
        })
        .unwrap();
    let text = std::fs::read_to_string(&config)
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with("acme_directory"))
        .map(|l| format!("{l}\n"))
        .collect::<String>()
        + &format!(
            "acme_directory = \"https://localhost:14000/dir\"\nacme_root = \"{}/minica.pem\"\n",
            dir.display()
        );
    std::fs::write(&config, text).unwrap();
    let log = dir.join("daemon.log");
    let server = spawn(&config, &log);
    let api: std::net::SocketAddr = format!("127.0.0.1:{api_port}").parse().unwrap();
    let mut api_up = false;
    for _ in 0..100 {
        if std::net::TcpStream::connect(api).is_ok() {
            api_up = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        api_up,
        "the daemon never came up. Its log:\n{}",
        std::fs::read_to_string(&log).unwrap_or_default()
    );

    // Deploy an app on a.test; the daemon should now get certificates for a.test and d.test.
    let s = spec(&unique("tls"), "a.test");
    let req = crabploy_types::DeployRequest {
        app: s.clone(),
        tag: "v1".into(),
        env: Default::default(),
        registry: None,
        build: None,
    };
    let r = call(
        api,
        hyper::Method::POST,
        &format!("/v1/apps/{}/deploys", s.name),
        Some(&key),
        Some(&serde_json::to_string(&req).unwrap()),
    )
    .await;
    assert!(r.body.contains("\"ok\":true"), "{}", r.body);

    let (mut a, mut d) = (None, None);
    for _ in 0..90 {
        a = served_serial(https_port, "a.test");
        d = served_serial(https_port, "d.test");
        if a.is_some() && d.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let (a, d) = (
        a.expect("no certificate for a.test"),
        d.expect("no certificate for d.test"),
    );
    assert_ne!(a, d);

    let root = dir.join("root.pem");
    let https = |host: &str, path: &str| {
        sh(&format!(
            "curl -s --max-time 5 --cacert {} --resolve {host}:{https_port}:127.0.0.1 https://{host}:{https_port}{path}",
            root.display()
        ))
        .1
    };
    assert_eq!(
        https("a.test", "/").trim(),
        "v1",
        "the app over verified TLS"
    );
    assert!(
        https("d.test", "/v1/health").contains("\"ok\":true"),
        "the API over verified TLS on its own host"
    );

    // HTTP redirects once there is a certificate; unknown names get no certificate at all.
    let redirect = sh("curl -s -o /dev/null -w '%{http_code} %{redirect_url}' -H 'Host: a.test' http://127.0.0.1:5002/x").1;
    assert!(
        redirect.starts_with("308") && redirect.contains(&format!("https://a.test:{https_port}/x")),
        "{redirect}"
    );
    assert_eq!(
        served_serial(https_port, "evil.test"),
        None,
        "no certificate for a name we do not serve"
    );
    assert!(
        std::fs::read_dir(dir.join("data/certs")).unwrap().count() >= 4,
        "certificates are saved to disk"
    );

    // kill -9: a restart serves the same certificates from disk, without ordering new ones.
    drop(server);
    let orders_before = std::fs::read_to_string(&log)
        .unwrap()
        .matches("certificate serial")
        .count();
    let _server2 = spawn(&config, &log);
    let (mut a2, mut d2) = (None, None);
    for _ in 0..60 {
        a2 = served_serial(https_port, "a.test");
        d2 = served_serial(https_port, "d.test");
        if a2.is_some() && d2.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(
        (a2.as_deref(), d2.as_deref()),
        (Some(a.as_str()), Some(d.as_str())),
        "same certificates after restart"
    );
    assert_eq!(
        std::fs::read_to_string(&log)
            .unwrap()
            .matches("certificate serial")
            .count(),
        orders_before,
        "no new order after restart"
    );
    let _ = call(
        api,
        hyper::Method::DELETE,
        &format!("/v1/apps/{}", s.name),
        Some(&key),
        None,
    )
    .await;
}
