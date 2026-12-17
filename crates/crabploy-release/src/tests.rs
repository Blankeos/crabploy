use super::*;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use http_body_util::Full;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;

#[test]
fn versions_are_read_from_tags_and_version_lines() {
    let v = |a, b, c| {
        Some(Version {
            major: a,
            minor: b,
            patch: c,
        })
    };
    for (text, want) in [
        ("v0.3.1", v(0, 3, 1)),
        ("0.3.1", v(0, 3, 1)),
        ("crabployd 0.3.1 (abc123def456)", v(0, 3, 1)),
        ("crabploy 1.0.0-rc.2", v(1, 0, 0)),
        ("0.3", None),
        ("0.3.1.4", None),
        ("latest", None),
    ] {
        assert_eq!(Version::parse(text), want, "{text}");
    }
    assert!(
        Version::parse("0.10.0") > Version::parse("0.9.9"),
        "numbers, not text"
    );
}

#[test]
fn same_minor_is_compatible_and_the_warning_says_which_side_to_update() {
    let p = |s| Version::parse(s).unwrap();
    assert!(compatible(p("0.3.1"), p("0.3.9")));
    assert!(!compatible(p("0.3.1"), p("0.4.0")));
    assert!(!compatible(p("1.3.0"), p("2.3.0")));
    let older_client = compatibility_warning(p("0.3.1"), p("0.4.0")).unwrap();
    assert!(
        older_client.contains("`crabploy upgrade`"),
        "{older_client}"
    );
    let older_server = compatibility_warning(p("0.5.0"), p("0.4.2")).unwrap();
    assert!(
        older_server.contains("`crabploy server upgrade`"),
        "{older_server}"
    );
}

#[test]
fn a_checksum_file_gives_its_first_word_only_when_it_is_a_sha256() {
    let h = "a".repeat(64);
    assert_eq!(
        parse_sha256(&format!("{h}  crabployd.tar.gz\n")),
        Some(h.clone())
    );
    assert_eq!(parse_sha256(&format!("{}  x", h.to_uppercase())), Some(h));
    assert_eq!(parse_sha256("not-a-hash  x"), None);
    assert_eq!(parse_sha256(""), None);
}

/// What a stand-in server saw: (path, Authorization header).
type Seen = Arc<Mutex<Vec<(String, Option<String>)>>>;
/// What it answers per path: (status, headers, body).
type Routes = Arc<Mutex<BTreeMap<String, (u16, Vec<(String, String)>, Vec<u8>)>>>;

async fn serve(routes: Routes) -> (SocketAddr, Seen) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen: Seen = Default::default();
    let s = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let (routes, seen) = (routes.clone(), s.clone());
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let path = req.uri().path().to_owned();
                    let auth = req
                        .headers()
                        .get("authorization")
                        .map(|v| v.to_str().unwrap().to_owned());
                    seen.lock().unwrap().push((path.clone(), auth));
                    let (status, headers, body) = routes
                        .lock()
                        .unwrap()
                        .get(&path)
                        .cloned()
                        .unwrap_or((404, vec![], b"{\"message\":\"Not Found\"}".to_vec()));
                    async move {
                        let mut r = Response::builder().status(status);
                        for (k, v) in headers {
                            r = r.header(k, v);
                        }
                        Ok::<_, std::convert::Infallible>(
                            r.body(Full::new(Bytes::from(body))).unwrap(),
                        )
                    }
                });
                let _ = http1::Builder::new()
                    .serve_connection(TokioIo::new(tcp), svc)
                    .await;
            });
        }
    });
    (addr, seen)
}

fn tar_gz_with(app: &str, content: &[u8]) -> Vec<u8> {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    {
        let mut b = tar::Builder::new(&mut gz);
        let mut h = tar::Header::new_gnu();
        h.set_size(content.len() as u64);
        h.set_mode(0o755);
        h.set_cksum();
        b.append_data(
            &mut h,
            format!("{app}-x86_64-unknown-linux-musl/{app}"),
            content,
        )
        .unwrap();
        b.finish().unwrap();
    }
    gz.finish().unwrap()
}

/// A release like GitHub's: the API answers the release and redirects asset downloads to another
/// host (another port here), which serves the files.
async fn github_like(checksum_ok: bool) -> (Source, Seen, Seen, Vec<u8>) {
    let app_bytes = b"#!/bin/sh\necho crabployd 0.4.0\n".to_vec();
    let archive = tar_gz_with("crabployd", &app_bytes);
    let mut sum: String = Sha256::digest(&archive)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if !checksum_ok {
        sum = "0".repeat(64);
    }
    let files: Arc<Mutex<BTreeMap<_, _>>> = Default::default();
    let (files_addr, files_seen) = serve(files.clone()).await;
    let api: Arc<Mutex<BTreeMap<_, _>>> = Default::default();
    let (api_addr, api_seen) = serve(api.clone()).await;
    let name = "crabployd-x86_64-unknown-linux-musl.tar.gz";
    files
        .lock()
        .unwrap()
        .insert(format!("/dl/{name}"), (200, vec![], archive));
    files.lock().unwrap().insert(
        format!("/dl/{name}.sha256"),
        (200, vec![], format!("{sum}  {name}\n").into_bytes()),
    );
    let release = serde_json::json!({
        "tag_name": "v0.4.0",
        "html_url": "https://github.com/o/r/releases/tag/v0.4.0",
        "assets": [
            {"name": name, "url": format!("http://{api_addr}/assets/1"),
             "browser_download_url": format!("http://{files_addr}/dl/{name}"), "size": 1},
            {"name": format!("{name}.sha256"), "url": format!("http://{api_addr}/assets/2"),
             "browser_download_url": format!("http://{files_addr}/dl/{name}.sha256"), "size": 1},
        ]
    });
    let mut a = api.lock().unwrap();
    a.insert(
        "/repos/o/r/releases/latest".into(),
        (200, vec![], release.to_string().into_bytes()),
    );
    for (id, file) in [("1", name.to_owned()), ("2", format!("{name}.sha256"))] {
        a.insert(
            format!("/assets/{id}"),
            (
                302,
                vec![("location".into(), format!("http://{files_addr}/dl/{file}"))],
                vec![],
            ),
        );
    }
    drop(a);
    let src = Source {
        api: format!("http://{api_addr}"),
        repo: "o/r".into(),
        token: Some("ghp_secret".into()),
    };
    (src, api_seen, files_seen, app_bytes)
}

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "crabploy-release-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[tokio::test]
async fn a_private_release_is_downloaded_with_the_token_and_the_token_never_follows_a_redirect() {
    let (src, api_seen, files_seen, app_bytes) = github_like(true).await;
    let rel = latest(&src).await.unwrap();
    assert_eq!(rel.version(), Version::parse("0.4.0"));
    let dir = scratch("ok");
    let bin = fetch_binary(&src, &rel, "crabployd", "x86_64-unknown-linux-musl", &dir)
        .await
        .unwrap();
    assert_eq!(std::fs::read(&bin).unwrap(), app_bytes);
    let api = api_seen.lock().unwrap().clone();
    assert!(
        api.iter()
            .all(|(_, a)| a.as_deref() == Some("Bearer ghp_secret")),
        "the API gets the token: {api:?}"
    );
    assert!(
        api.iter().any(|(p, _)| p == "/assets/1"),
        "a private download goes through the API"
    );
    let files = files_seen.lock().unwrap().clone();
    assert!(!files.is_empty());
    assert!(
        files.iter().all(|(_, a)| a.is_none()),
        "the download host never sees the token: {files:?}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_checksum_mismatch_installs_nothing() {
    let (src, _, _, _) = github_like(false).await;
    let rel = latest(&src).await.unwrap();
    let dir = scratch("bad");
    let e = fetch_binary(&src, &rel, "crabployd", "x86_64-unknown-linux-musl", &dir)
        .await
        .unwrap_err();
    assert!(e.contains("checksum mismatch"), "{e}");
    assert!(!dir.join("crabployd").exists(), "no binary is unpacked");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn without_a_token_a_missing_release_says_a_private_repository_needs_one() {
    let (mut src, _, _, _) = github_like(true).await;
    src.token = None;
    src.repo = "o/private".into();
    let e = latest(&src).await.unwrap_err();
    assert!(e.contains("private") && e.contains("token"), "{e}");
}
