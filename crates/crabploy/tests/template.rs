//! `crabploy template ls | info | use` against a stand-in for the templates repository.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
const VARS: &str = "[inputs.DOMAIN]\ndescription = \"Public hostname\"\nrequired = true\n\n[generate]\nDB_PASSWORD = \"password:32\"\n";
const TOML: &str = "name = \"shop\"\n\n[services.web]\nimage = \"nginx:1\"\ndomain = \"${DOMAIN}\"\nport = 80\nvolumes = [ \"./files/a b.conf:/etc/a.conf\" ]\n\n[services.web.env]\nDB_PASSWORD = \"${DB_PASSWORD}\"\n";

type Pages = Arc<Mutex<BTreeMap<String, Vec<u8>>>>;

/// Serves fixed pages (404 for anything else) and records what was asked for.
struct Repo {
    addr: SocketAddr,
    pages: Pages,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Repo {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (pages, asked) = (Pages::default(), Arc::new(Mutex::new(Vec::new())));
        let (p, a) = (pages.clone(), asked.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let (mut head, mut byte) = (Vec::new(), [0u8]);
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("").to_owned();
                a.lock().unwrap().push(path.clone());
                let page = p.lock().unwrap().get(&path).cloned();
                let status = if page.is_some() {
                    "200 OK"
                } else {
                    "404 Not Found"
                };
                let body = page.unwrap_or_default();
                let head = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        let repo = Self { addr, pages, asked };
        repo.page(
            "/index/index.json",
            serde_json::json!({"version": 1, "templates": [
                {"slug": "shop", "name": "Shop", "description": "Sells things.", "category": "Business", "status": "deployed"},
                {"slug": "uptime-kuma", "name": "Uptime Kuma", "description": "Watches sites.", "category": "Monitoring", "status": "validated"},
            ]})
            .to_string(),
        );
        repo.shop(&[
            ("crabploy.toml", TOML),
            ("files/a b.conf", "a = 1\n"),
            ("vars.toml", VARS),
        ]);
        repo
    }

    fn page(&self, path: &str, body: impl Into<Vec<u8>>) {
        self.pages.lock().unwrap().insert(path.into(), body.into());
    }

    /// Publish the `shop` template with these files.
    fn shop(&self, files: &[(&str, &str)]) {
        let listed: Vec<_> = files
            .iter()
            .map(|(path, text)| {
                let sha: String = Sha256::digest(text)
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                self.page(
                    &format!("/{COMMIT}/templates/shop/{}", path.replace(' ', "%20")),
                    *text,
                );
                serde_json::json!({"path": path, "size": text.len(), "sha256": sha})
            })
            .collect();
        self.page(
            "/index/templates/shop.json",
            serde_json::json!({
                "version": 1, "slug": "shop", "name": "Shop", "description": "Sells things.",
                "category": "Business", "status": "deployed", "commit": COMMIT,
                "inputs": [{"name": "DOMAIN", "description": "Public hostname", "required": true}],
                "files": listed,
            })
            .to_string(),
        );
    }

    fn run(&self, cwd: &Path, args: &[&str]) -> (i32, String, String) {
        crabploy(&format!("http://{}", self.addr), cwd, args)
    }
}

fn crabploy(url: &str, cwd: &Path, args: &[&str]) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_crabploy"))
        .current_dir(cwd)
        .args(args)
        .env_clear()
        .env("CRABPLOY_CONFIG_DIR", cwd.join("../cfg"))
        .env("CRABPLOY_TEMPLATES_URL", url)
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (
        o.status.code().unwrap_or(-1),
        text(&o.stdout),
        text(&o.stderr),
    )
}

/// An empty folder to run in.
fn cwd(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "crabploy-template-{name}-{}/work",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn is_empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).unwrap().next().is_none()
}

#[test]
fn use_downloads_one_template_and_leaves_it_ready_to_deploy() {
    let (repo, dir) = (Repo::new(), cwd("use"));
    let (code, out, err) = repo.run(
        &dir,
        &[
            "template",
            "use",
            "shop",
            "--set",
            "DOMAIN=shop.example.com",
        ],
    );
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out,
        "Shop is in shop (3 files, 1 secret generated).\nKeep .env out of git; it holds your secrets.\n\nNext:\n  cd shop\n  crabploy deploy\n"
    );
    for (path, text) in [
        ("crabploy.toml", TOML),
        ("files/a b.conf", "a = 1\n"),
        ("vars.toml", VARS),
    ] {
        assert_eq!(
            std::fs::read_to_string(dir.join("shop").join(path)).unwrap(),
            text
        );
    }
    // the whole list is not needed to use one template
    assert!(!repo
        .asked
        .lock()
        .unwrap()
        .iter()
        .any(|p| p == "/index/index.json"));
    let (code, out, err) = repo.run(&dir.join("shop"), &["deploy", "--dry-run", "--json"]);
    assert_eq!(code, 0, "{err}{out}");
    assert!(out.contains("shop.example.com"), "{out}");
}

#[test]
fn a_missing_input_writes_nothing_and_prints_the_command_to_run() {
    let (repo, dir) = (Repo::new(), cwd("missing"));
    let (code, _, err) = repo.run(
        &dir,
        &["template", "use", "shop", "my shop", "--set", "NOTE=a b"],
    );
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains(
            "Run: crabploy template use shop 'my shop' --set 'NOTE=a b' --set DOMAIN=auto"
        ),
        "{err}"
    );
    assert!(is_empty(&dir));
}

#[test]
fn a_domain_the_app_also_needs_in_its_settings_is_not_suggested_as_auto() {
    let (repo, dir) = (Repo::new(), cwd("auto"));
    let toml = TOML.replace(
        "DB_PASSWORD = \"",
        "PUBLIC_URL = \"https://${DOMAIN}\"\nDB_PASSWORD = \"",
    );
    repo.shop(&[("crabploy.toml", &toml), ("vars.toml", VARS)]);
    let (_, _, err) = repo.run(&dir, &["template", "use", "shop"]);
    assert!(err.contains("--set DOMAIN=..."), "{err}");
    let (code, _, err) = repo.run(&dir, &["template", "use", "shop", "--set", "DOMAIN=auto"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("PUBLIC_URL would say \"auto\""), "{err}");
}

#[test]
fn a_folder_with_something_in_it_is_never_touched() {
    let (repo, dir) = (Repo::new(), cwd("taken"));
    std::fs::create_dir(dir.join("shop")).unwrap();
    std::fs::write(dir.join("shop/mine.txt"), "mine").unwrap();
    let args = ["template", "use", "shop", "--set", "DOMAIN=auto"];
    let (code, _, err) = repo.run(&dir, &args);
    assert_eq!(code, 2);
    assert!(
        err.contains("shop already exists and is not empty"),
        "{err}"
    );
    assert_eq!(std::fs::read_dir(dir.join("shop")).unwrap().count(), 1);
}

#[test]
fn a_file_that_does_not_match_its_hash_stops_everything() {
    let (repo, dir) = (Repo::new(), cwd("hash"));
    repo.page(
        &format!("/{COMMIT}/templates/shop/vars.toml"),
        VARS.replace("32", "33"),
    );
    let (code, _, err) = repo.run(&dir, &["template", "use", "shop", "--set", "DOMAIN=auto"]);
    assert_eq!(code, 1, "{err}");
    assert!(
        err.contains("vars.toml is not the file the index describes"),
        "{err}"
    );
    assert!(is_empty(&dir));
}

#[test]
fn an_index_that_points_outside_the_folder_is_refused() {
    let (repo, dir) = (Repo::new(), cwd("escape"));
    repo.shop(&[("vars.toml", VARS), ("../escaped.txt", "x")]);
    let (code, _, err) = repo.run(&dir, &["template", "use", "shop", "--set", "DOMAIN=auto"]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("outside the template"), "{err}");
    assert!(is_empty(&dir) && !dir.join("../escaped.txt").exists());
}

#[test]
fn an_unknown_template_suggests_close_names() {
    let (repo, dir) = (Repo::new(), cwd("unknown"));
    for typed in ["uptimekuma", "Uptime Kuma"] {
        let (code, _, err) = repo.run(&dir, &["template", "info", typed]);
        assert_eq!(code, 2);
        assert!(err.contains("Did you mean uptime-kuma?"), "{err}");
    }
}

#[test]
fn ls_filters_by_words_and_info_shows_what_to_run() {
    let (repo, dir) = (Repo::new(), cwd("ls"));
    let (code, out, _) = repo.run(&dir, &["template", "ls", "sites", "monitoring"]);
    assert_eq!(
        (code, out.as_str()),
        (0, "uptime-kuma  validated  Monitoring  Watches sites.\n")
    );
    let (_, out, _) = repo.run(&dir, &["template", "ls", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["templates"].as_array().unwrap().len(), 2);
    let (_, out, _) = repo.run(&dir, &["template", "info", "shop"]);
    assert!(
        out.contains("Use it: crabploy template use shop --set DOMAIN=shop.example.com"),
        "{out}"
    );
}

#[test]
fn offline_and_newer_formats_say_what_to_do() {
    let (repo, dir) = (Repo::new(), cwd("offline"));
    // a port nothing listens on any more
    let gone = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let (code, _, err) = crabploy(&format!("http://{gone}"), &dir, &["template", "ls"]);
    assert_eq!(code, 5);
    assert!(err.contains("cannot reach 127.0.0.1"), "{err}");
    repo.page("/index/index.json", r#"{"version":2,"apps":{}}"#);
    let (code, _, err) = repo.run(&dir, &["template", "ls"]);
    assert_eq!(code, 2);
    assert!(err.contains("Run: crabploy upgrade"), "{err}");
}
