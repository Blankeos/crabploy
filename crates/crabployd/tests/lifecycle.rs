//! ADR 0021 row "Start/stop errors": a port that is already taken gives a clear error, and a
//! SIGTERM shuts the daemon down cleanly. Needs no Docker.

use std::net::TcpListener as StdListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn init(dir: &std::path::Path, http: u16, api: u16) -> std::path::PathBuf {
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
            &format!("127.0.0.1:{http}"),
            "--api-listen",
            &format!("127.0.0.1:{api}"),
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    config
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "crabploy-{name}-{}-{}",
        std::process::id(),
        line!()
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn a_port_that_is_already_bound_is_a_clear_error_not_a_hang() {
    let dir = tmp("bind");
    let taken = StdListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let config = init(&dir, port, 0);
    let started = Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_crabployd"))
        .args(["run", "--config", config.to_str().unwrap()])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains(&format!("bind 127.0.0.1:{port}")), "{err}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[cfg(unix)]
#[test]
fn sigterm_stops_the_daemon_cleanly() {
    let dir = tmp("term");
    let (http, api) = (
        StdListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port(),
        StdListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port(),
    );
    let config = init(&dir, http, api);
    let mut child = Command::new(env!("CARGO_BIN_EXE_crabployd"))
        .args(["run", "--config", config.to_str().unwrap()])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    for _ in 0..100 {
        if std::net::TcpStream::connect(("127.0.0.1", api)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap()
        .success());
    let started = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the daemon did not stop on SIGTERM"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(
        status.success(),
        "a SIGTERM shutdown exits 0, got {status:?}"
    );
}
