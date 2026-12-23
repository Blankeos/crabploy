//! A fake GitHub (the REST calls the server makes, with GitHub's payload shapes) and local git
//! repositories served over `file://`, for the push-to-deploy tests (ADR 0037). No real GitHub.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::{Request, Response};
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::{TokioExecutor, TokioIo};
use serde_json::{json, Value};
use tokio::net::TcpListener;

use super::{call, Reply, KEY};

/// The throwaway key the fake GitHub hands out as the app's private key.
pub const APP_KEY: &str = include_str!("../../src/github/testdata/test-app-key.pem");
pub const WEBHOOK_SECRET: &str = "whsec-fake-github-0123456789";
pub const CLIENT_ID: &str = "Iv23liFakeClient";
pub const INSTALLATION: u64 = 77;
pub const INSTALL_TOKEN: &str = "ghs_fakeInstallationToken0123456789";
pub const GOOD_CODE: &str = "good-code-123";

/// One request the fake received.
#[derive(Debug, Clone)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub auth: String,
    pub body: Value,
}

pub struct FakeGithub {
    pub addr: SocketAddr,
    pub seen: Arc<Mutex<Vec<Seen>>>,
    /// `owner/name` -> its bare repository; only these are "installed".
    repos: Arc<Mutex<HashMap<String, PathBuf>>>,
}

impl FakeGithub {
    pub async fn start() -> FakeGithub {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let repos: Arc<Mutex<HashMap<String, PathBuf>>> = Arc::default();
        let next_comment = Arc::new(std::sync::atomic::AtomicU64::new(1000));
        let (s2, r2) = (seen.clone(), repos.clone());
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let (seen, repos, next) = (s2.clone(), r2.clone(), next_comment.clone());
                tokio::spawn(async move {
                    let svc = hyper::service::service_fn(move |req: Request<Incoming>| {
                        let (seen, repos, next) = (seen.clone(), repos.clone(), next.clone());
                        async move {
                            let method = req.method().to_string();
                            let path = req.uri().path().to_owned();
                            let auth = req
                                .headers()
                                .get("authorization")
                                .and_then(|v| v.to_str().ok())
                                .unwrap_or("")
                                .to_owned();
                            let bytes = req.into_body().collect().await.unwrap().to_bytes();
                            let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                            seen.lock().unwrap().push(Seen {
                                method: method.clone(),
                                path: path.clone(),
                                auth: auth.clone(),
                                body: body.clone(),
                            });
                            let (status, v) = answer(&method, &path, &auth, &body, &repos, &next);
                            Ok::<_, std::convert::Infallible>(
                                Response::builder()
                                    .status(status)
                                    .header("content-type", "application/json")
                                    .body(Full::new(Bytes::from(v.to_string())))
                                    .unwrap(),
                            )
                        }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), svc)
                        .await;
                });
            }
        });
        FakeGithub { addr, seen, repos }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Make `repo` reachable by the app's installation.
    pub fn install(&self, repo: &Repo) {
        self.repos
            .lock()
            .unwrap()
            .insert(repo.full_name.clone(), repo.bare.clone());
    }

    /// The commit statuses posted for `sha`: (state, description).
    pub fn statuses(&self, sha: &str) -> Vec<(String, String)> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.method == "POST" && s.path.ends_with(&format!("/statuses/{sha}")))
            .map(|s| {
                (
                    s.body["state"].as_str().unwrap_or("").to_owned(),
                    s.body["description"].as_str().unwrap_or("").to_owned(),
                )
            })
            .collect()
    }

    /// Bodies written to pull request comments (created or edited), in order.
    pub fn comments(&self) -> Vec<(String, String)> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.path.contains("/comments"))
            .map(|s| {
                (
                    format!("{} {}", s.method, s.path),
                    s.body["body"].as_str().unwrap_or("").to_owned(),
                )
            })
            .collect()
    }
}

fn jwt_iss(auth: &str) -> Option<String> {
    let jwt = auth.strip_prefix("Bearer ")?;
    let claims = jwt.split('.').nth(1)?;
    let v: Value = serde_json::from_slice(&crabployd::oidc::b64url_decode(claims).ok()?).ok()?;
    v["iss"].as_str().map(str::to_owned)
}

fn answer(
    method: &str,
    path: &str,
    auth: &str,
    _body: &Value,
    repos: &Mutex<HashMap<String, PathBuf>>,
    next: &std::sync::atomic::AtomicU64,
) -> (u16, Value) {
    let not_found = (404, json!({"message": "Not Found"}));
    let as_app = jwt_iss(auth).as_deref() == Some(CLIENT_ID);
    let as_installation = auth == format!("Bearer {INSTALL_TOKEN}");
    let seg: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let repo_of = |o: &str, n: &str| -> Option<PathBuf> {
        repos.lock().unwrap().get(&format!("{o}/{n}")).cloned()
    };
    match (method, seg.as_slice()) {
        ("POST", ["app-manifests", code, "conversions"]) => {
            if *code != GOOD_CODE {
                return not_found;
            }
            (
                201,
                json!({
                    "id": 4242, "slug": "crabploy-deploy-test", "node_id": "x", "name": "Crabploy deploy.test",
                    "owner": {"login": "acme"}, "html_url": "https://github.com/apps/crabploy-deploy-test",
                    "client_id": CLIENT_ID, "client_secret": "fake-client-secret",
                    "webhook_secret": WEBHOOK_SECRET, "pem": APP_KEY
                }),
            )
        }
        (_, ["app", ..]) | (_, ["repos", _, _, "installation"]) if !as_app => (
            401,
            json!({"message": "A JSON web token could not be decoded"}),
        ),
        ("GET", ["repos", o, n, "installation"]) => match repo_of(o, n) {
            Some(_) => (200, json!({"id": INSTALLATION, "account": {"login": o}})),
            None => not_found,
        },
        ("POST", ["app", "installations", id, "access_tokens"])
            if *id == INSTALLATION.to_string() =>
        {
            (
                201,
                json!({"token": INSTALL_TOKEN, "expires_at": "2099-01-01T00:00:00Z"}),
            )
        }
        ("GET", ["app", "installations"]) => (
            200,
            json!([{"id": INSTALLATION, "account": {"login": "acme"}}]),
        ),
        _ if !as_installation => (401, json!({"message": "Bad credentials"})),
        ("GET", ["installation", "repositories"]) => {
            let list: Vec<Value> = repos
                .lock()
                .unwrap()
                .keys()
                .map(|r| json!({"full_name": r, "private": true, "default_branch": "main"}))
                .collect();
            (
                200,
                json!({"total_count": list.len(), "repositories": list}),
            )
        }
        ("GET", ["repos", o, n]) => match repo_of(o, n) {
            Some(_) => (
                200,
                json!({"full_name": format!("{o}/{n}"), "default_branch": "main"}),
            ),
            None => not_found,
        },
        ("GET", ["repos", o, n, "branches", branch @ ..]) => {
            let Some(bare) = repo_of(o, n) else {
                return not_found;
            };
            match git_out(
                &bare,
                &["rev-parse", &format!("refs/heads/{}", branch.join("/"))],
            ) {
                Some(sha) => (
                    200,
                    json!({"name": branch.join("/"), "commit": {"sha": sha}}),
                ),
                None => (404, json!({"message": "Branch not found"})),
            }
        }
        ("POST", ["repos", _, _, "statuses", _]) => (201, json!({"state": "ok"})),
        ("POST", ["repos", _, _, "issues", _, "comments"]) => {
            let id = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            (201, json!({"id": id}))
        }
        ("PATCH", ["repos", _, _, "issues", "comments", id]) => {
            (200, json!({"id": id.parse::<u64>().unwrap_or(0)}))
        }
        _ => not_found,
    }
}

// ---- local repositories ----------------------------------------------------------------------

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// A repository `owner/name` under `root` (served as `file://<root>/owner/name.git`), with a
/// working copy to commit from.
pub struct Repo {
    pub full_name: String,
    pub bare: PathBuf,
    work: PathBuf,
}

impl Repo {
    /// A new repository whose `main` holds `files`. Returns it and the first commit.
    pub fn create(root: &Path, full_name: &str, files: &[(&str, &str)]) -> (Repo, String) {
        let bare = root.join(format!("{full_name}.git"));
        std::fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "-q", "--bare", "-b", "main"]);
        // GitHub lets a fetch name any commit; a plain git server needs this
        git(&bare, &["config", "uploadpack.allowAnySHA1InWant", "true"]);
        let work = root.join(format!("{full_name}.work"));
        std::fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "-q", "-b", "main"]);
        let url = format!("file://{}", bare.display());
        git(&work, &["remote", "add", "origin", &url]);
        let repo = Repo {
            full_name: full_name.to_owned(),
            bare,
            work,
        };
        let sha = repo.commit("main", files, "First commit");
        (repo, sha)
    }

    /// On a new `branch`, make `name` a link to `target`, commit, push. Returns the commit.
    pub fn link(&self, branch: &str, name: &str, target: &str) -> String {
        git(&self.work, &["checkout", "-q", "-b", branch, "main"]);
        let p = self.work.join(name);
        let _ = std::fs::remove_file(&p);
        std::os::unix::fs::symlink(target, &p).unwrap();
        self.commit(branch, &[], "Add a link")
    }

    /// Write `files` on `branch` (made from main if new), commit, push. Returns the commit.
    pub fn commit(&self, branch: &str, files: &[(&str, &str)], message: &str) -> String {
        let exists = git_out(
            &self.work,
            &[
                "rev-parse",
                "--verify",
                "-q",
                &format!("refs/heads/{branch}"),
            ],
        )
        .is_some();
        if exists {
            git(&self.work, &["checkout", "-q", branch]);
        } else if git_out(&self.work, &["rev-parse", "--verify", "-q", "HEAD"]).is_some() {
            git(&self.work, &["checkout", "-q", "-b", branch, "main"]);
        }
        for (name, text) in files {
            let p = self.work.join(name);
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d).unwrap();
            }
            std::fs::write(p, text).unwrap();
        }
        git(&self.work, &["add", "-A"]);
        git(
            &self.work,
            &["commit", "-q", "--allow-empty", "-m", message],
        );
        git(&self.work, &["push", "-q", "origin", branch]);
        git_out(&self.work, &["rev-parse", "HEAD"]).unwrap()
    }
}

// ---- webhooks --------------------------------------------------------------------------------

/// GitHub's `push` payload, the fields that matter.
pub fn push(repo: &str, branch: &str, sha: &str, message: &str) -> Value {
    json!({
        "ref": format!("refs/heads/{branch}"), "before": "0000000000000000000000000000000000000000",
        "after": sha, "deleted": false, "created": false,
        "repository": {"full_name": repo, "private": true, "default_branch": "main"},
        "head_commit": {"id": sha, "message": message, "author": {"name": "Test"}},
        "pusher": {"name": "octo"}, "sender": {"login": "octo"}
    })
}

/// GitHub's `pull_request` payload. `head_repo` is the repository the branch lives in (a fork
/// when it differs).
pub fn pull_request(repo: &str, action: &str, number: u64, sha: &str, head_repo: &str) -> Value {
    json!({
        "action": action, "number": number,
        "repository": {"full_name": repo},
        "pull_request": {
            "number": number, "title": "A change", "state": if action == "closed" { "closed" } else { "open" },
            "head": {"sha": sha, "ref": "feature", "repo": {"full_name": head_repo}},
            "base": {"ref": "main", "repo": {"full_name": repo}}
        },
        "sender": {"login": "octo"}
    })
}

/// Send a delivery. `signature`: `None` signs it properly, `Some(x)` sends `x` (or nothing for
/// an empty string).
pub async fn deliver_as(
    api: SocketAddr,
    event: &str,
    delivery: &str,
    body: &str,
    signature: Option<&str>,
) -> Reply {
    let client: Client<HttpConnector, Full<Bytes>> =
        Client::builder(TokioExecutor::new()).build_http();
    let mut req = Request::builder()
        .method("POST")
        .uri(format!("http://{api}/hooks/github"))
        .header("content-type", "application/json")
        .header("x-github-event", event)
        .header("x-github-delivery", delivery);
    let sig = match signature {
        None => Some(crabployd::github::sign::webhook_signature(
            WEBHOOK_SECRET,
            body.as_bytes(),
        )),
        Some("") => None,
        Some(s) => Some(s.to_owned()),
    };
    if let Some(s) = sig {
        req = req.header("x-hub-signature-256", s);
    }
    let resp = client
        .request(req.body(Full::new(Bytes::from(body.to_owned()))).unwrap())
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let body =
        String::from_utf8_lossy(&resp.into_body().collect().await.unwrap().to_bytes()).into_owned();
    Reply { status, body }
}

/// Send a properly signed delivery with a fresh id.
pub async fn deliver(api: SocketAddr, event: &str, payload: &Value) -> Reply {
    let id = format!(
        "{}-{}",
        crabployd::util::random_hex(4),
        crabployd::util::random_hex(4)
    );
    deliver_as(api, event, &id, &payload.to_string(), None).await
}

/// `crabploy git setup` end to end against the fake: the link, the page, GitHub's way back.
pub async fn set_up(api: SocketAddr) {
    let r = call(
        api,
        hyper::Method::POST,
        "/v1/github/setup",
        Some(KEY),
        Some(r#"{"force":true}"#),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let link: Value = serde_json::from_str(&r.body).unwrap();
    let url = link["url"].as_str().unwrap();
    let path = &url[url.find("/github/setup").unwrap()..];
    let page = call(api, hyper::Method::GET, path, None, None).await;
    assert_eq!(page.status, 200, "{}", page.body);
    let state = page
        .body
        .split("state=")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .expect("the form posts with a state")
        .to_owned();
    let back = call(
        api,
        hyper::Method::GET,
        &format!("/github/setup/callback?code={GOOD_CODE}&state={state}"),
        None,
        None,
    )
    .await;
    assert_eq!(back.status, 302, "{}", back.body);
}

/// Connect `app` to `repo` and return the server's answer.
pub async fn connect(api: SocketAddr, app: &str, body: &str) -> Reply {
    call(
        api,
        hyper::Method::PUT,
        &format!("/v1/apps/{app}/git"),
        Some(KEY),
        Some(body),
    )
    .await
}
