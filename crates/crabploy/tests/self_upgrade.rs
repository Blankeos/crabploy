//! `crabploy upgrade` (ADR 0036): the client replaces itself with a release it downloaded and
//! checked, and a download whose checksum does not match changes nothing. A copy of the built
//! binary is upgraded, against a GitHub-shaped stand-in on loopback (`CRABPLOY_API_URL`).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http_body_util::Full;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use sha2::Digest;

type Files = Arc<Mutex<BTreeMap<String, Vec<u8>>>>;

async fn serve(files: Files) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let files = files.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                    let body = files.lock().unwrap().get(req.uri().path()).cloned();
                    async move {
                        let (status, body) =
                            body.map(|b| (200, b)).unwrap_or((404, b"{}".to_vec()));
                        Ok::<_, std::convert::Infallible>(
                            hyper::Response::builder()
                                .status(status)
                                .body(Full::new(Bytes::from(body)))
                                .unwrap(),
                        )
                    }
                });
                let _ = http1::Builder::new()
                    .serve_connection(TokioIo::new(tcp), svc)
                    .await;
            });
        }
    });
    addr
}

/// Publish `binary` as `crabploy` in release `tag`; `checksum_ok = false` ships a wrong `.sha256`.
fn publish(files: &Files, addr: SocketAddr, tag: &str, binary: &[u8], checksum_ok: bool) {
    let target = crabploy_release::this_target().expect("a release target");
    let name = crabploy_release::archive_name("crabploy", target);
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    {
        let mut b = tar::Builder::new(&mut gz);
        let mut h = tar::Header::new_gnu();
        h.set_size(binary.len() as u64);
        h.set_mode(0o755);
        h.set_cksum();
        b.append_data(&mut h, format!("crabploy-{target}/crabploy"), binary)
            .unwrap();
        b.finish().unwrap();
    }
    let archive = gz.finish().unwrap();
    let sum: String = if checksum_ok {
        sha2::Sha256::digest(&archive)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    } else {
        "0".repeat(64)
    };
    let base = format!("http://{addr}/files");
    let release = serde_json::json!({"tag_name": tag, "assets": [
        {"name": name, "url": format!("{base}/{name}"), "browser_download_url": format!("{base}/{name}")},
        {"name": format!("{name}.sha256"), "url": format!("{base}/{name}.sha256"), "browser_download_url": format!("{base}/{name}.sha256")},
    ]});
    let mut f = files.lock().unwrap();
    f.insert(
        "/repos/Blankeos/crabploy/releases/latest".into(),
        release.to_string().into_bytes(),
    );
    f.insert(format!("/files/{name}"), archive);
    f.insert(
        format!("/files/{name}.sha256"),
        format!("{sum}  {name}\n").into_bytes(),
    );
}

/// A copy of the built client in a folder of its own (the one that gets replaced).
fn installed_copy(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "crabploy-self-upgrade-{tag}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let bin = dir.join("crabploy");
    // Copied by another process: a child that another test starts while this one has the file open
    // for writing holds it open too, and running it then fails with "Text file busy".
    let copied = Command::new("cp")
        .arg(env!("CARGO_BIN_EXE_crabploy"))
        .arg(&bin)
        .status();
    assert!(copied.unwrap().success());
    bin
}

fn run(bin: &Path, api: SocketAddr, args: &[&str]) -> (i32, String) {
    let o = Command::new(bin)
        .args(args)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("CRABPLOY_CONFIG_DIR", bin.with_file_name("cfg"))
        .env("CRABPLOY_API_URL", format!("http://{api}"))
        .output()
        .unwrap();
    (
        o.status.code().unwrap_or(-1),
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
    )
}

fn inode(p: &Path) -> u64 {
    std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(p).unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_client_replaces_itself_with_a_checked_release_and_a_bad_checksum_changes_nothing() {
    let files: Files = Default::default();
    let api = serve(files.clone()).await;
    let this = env!("CARGO_PKG_VERSION");
    let original = std::fs::read(env!("CARGO_BIN_EXE_crabploy")).unwrap();

    // a newer release is reported, and nothing is downloaded for --check
    publish(&files, api, "v99.0.0", b"not used", true);
    let bin = installed_copy("check");
    let (code, out) = tokio::task::spawn_blocking({
        let b = bin.clone();
        move || run(&b, api, &["upgrade", "--check"])
    })
    .await
    .unwrap();
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("99.0.0 is available"), "{out}");

    // the same version, forced: downloaded, checked, swapped by a rename, and it runs
    publish(&files, api, &format!("v{this}"), &original, true);
    let before = inode(&bin);
    let (code, out) = tokio::task::spawn_blocking({
        let b = bin.clone();
        move || run(&b, api, &["upgrade", "--force"])
    })
    .await
    .unwrap();
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(&format!("upgraded crabploy {this} -> {this}")),
        "{out}"
    );
    assert_ne!(
        inode(&bin),
        before,
        "replaced by a rename, never written in place"
    );
    let v = Command::new(&bin).arg("--version").output().unwrap();
    assert!(String::from_utf8_lossy(&v.stdout).contains(this));

    // a wrong checksum: refused, the binary untouched, nothing left next to it
    publish(
        &files,
        api,
        &format!("v{this}"),
        b"#!/bin/sh\necho tampered\n",
        false,
    );
    let before = inode(&bin);
    let (code, out) = tokio::task::spawn_blocking({
        let b = bin.clone();
        move || run(&b, api, &["upgrade", "--force"])
    })
    .await
    .unwrap();
    assert_ne!(code, 0, "{out}");
    assert!(
        out.contains("checksum mismatch") && out.contains("Nothing was changed"),
        "{out}"
    );
    assert_eq!(inode(&bin), before);
    assert_eq!(std::fs::read(&bin).unwrap(), original);
    assert!(!bin.with_file_name(".crabploy.new").exists());
    let _ = std::fs::remove_dir_all(bin.parent().unwrap());
}
