//! The few GitHub REST calls the server makes (ADR 0037). The base URL comes from server.toml
//! (`github_api_url`, `https://api.github.com` unless a test points it at a fake). No token ever
//! appears in an error message or a log line: errors carry GitHub's own `message` only.

use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{Method, Request, StatusCode};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::TokioExecutor;
use serde_json::{json, Value};

const HTTP_TIMEOUT: Duration = Duration::from_secs(20);

pub struct Gh {
    client: Client<HttpsConnector<HttpConnector>, Full<Bytes>>,
    pub api: String,
}

/// How a request authenticates.
pub enum Auth<'a> {
    None,
    /// As the app (an RS256 JWT).
    App(&'a str),
    /// As one installation (a token from [`Gh::installation_token`]).
    Installation(&'a str),
}

/// What the manifest conversion gives back: the new app and its secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewApp {
    pub id: u64,
    pub slug: String,
    pub name: String,
    pub owner: String,
    pub html_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub webhook_secret: String,
    pub pem: String,
}

impl Gh {
    pub fn new(api: &str) -> Self {
        #[allow(deprecated)]
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let https = HttpsConnectorBuilder::new()
            .with_provider_and_webpki_roots(provider)
            .expect("tls roots")
            .https_or_http()
            .enable_http1()
            .build();
        Self {
            client: Client::builder(TokioExecutor::new()).build(https),
            api: api.trim_end_matches('/').to_owned(),
        }
    }

    pub async fn call(
        &self,
        method: Method,
        path: &str,
        auth: Auth<'_>,
        body: Option<Value>,
    ) -> Result<(StatusCode, Value), String> {
        let mut b = Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.api))
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
            .header(
                "user-agent",
                concat!("crabployd/", env!("CARGO_PKG_VERSION")),
            );
        match auth {
            Auth::None => {}
            Auth::App(t) | Auth::Installation(t) => {
                b = b.header("authorization", format!("Bearer {t}"));
            }
        }
        let body = match body {
            Some(v) => {
                b = b.header("content-type", "application/json");
                Full::new(Bytes::from(v.to_string()))
            }
            None => Full::new(Bytes::new()),
        };
        let req = b.body(body).map_err(|e| e.to_string())?;
        let resp = tokio::time::timeout(HTTP_TIMEOUT, self.client.request(req))
            .await
            .map_err(|_| "GitHub did not answer in time".to_string())?
            .map_err(|e| format!("cannot reach GitHub: {e}"))?;
        let status = resp.status();
        let bytes = tokio::time::timeout(HTTP_TIMEOUT, resp.into_body().collect())
            .await
            .map_err(|_| "GitHub did not answer in time".to_string())?
            .map_err(|e| e.to_string())?
            .to_bytes();
        if bytes.len() > 8 << 20 {
            return Err("GitHub sent too much".into());
        }
        let v: Value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .map_err(|_| format!("GitHub answered {status} without JSON"))?
        };
        Ok((status, v))
    }

    /// Like [`Gh::call`], and anything but 2xx is an error with GitHub's message.
    pub async fn ok(
        &self,
        method: Method,
        path: &str,
        auth: Auth<'_>,
        body: Option<Value>,
    ) -> Result<Value, String> {
        let (status, v) = self.call(method, path, auth, body).await?;
        if status.is_success() {
            Ok(v)
        } else {
            Err(refusal(status, &v))
        }
    }

    /// Step 3 of the manifest flow: the one-hour code becomes the app and its secrets.
    pub async fn convert_manifest(&self, code: &str) -> Result<NewApp, String> {
        if code.is_empty()
            || !code
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err("GitHub sent back an odd code".into());
        }
        let v = self
            .ok(
                Method::POST,
                &format!("/app-manifests/{code}/conversions"),
                Auth::None,
                None,
            )
            .await?;
        let s = |k: &str| v[k].as_str().unwrap_or("").to_owned();
        let app = NewApp {
            id: v["id"].as_u64().unwrap_or(0),
            slug: s("slug"),
            name: s("name"),
            owner: v["owner"]["login"].as_str().unwrap_or("").to_owned(),
            html_url: s("html_url"),
            client_id: s("client_id"),
            client_secret: s("client_secret"),
            webhook_secret: s("webhook_secret"),
            pem: s("pem"),
        };
        if app.id == 0 || app.slug.is_empty() || app.pem.is_empty() || app.webhook_secret.is_empty()
        {
            return Err(
                "GitHub's answer is missing the app id, its key or its webhook secret".into(),
            );
        }
        Ok(app)
    }

    /// A token for one installation, valid for an hour. Never stored.
    pub async fn installation_token(&self, jwt: &str, installation: u64) -> Result<String, String> {
        let v = self
            .ok(
                Method::POST,
                &format!("/app/installations/{installation}/access_tokens"),
                Auth::App(jwt),
                None,
            )
            .await
            .map_err(|e| format!("cannot get a token for the GitHub App's installation: {e}"))?;
        v["token"]
            .as_str()
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| "GitHub's token answer has no token".into())
    }

    /// The installation of the app that can reach `repo` (`owner/name`), if any.
    pub async fn repo_installation(&self, jwt: &str, repo: &str) -> Result<Option<u64>, String> {
        let (status, v) = self
            .call(
                Method::GET,
                &format!("/repos/{repo}/installation"),
                Auth::App(jwt),
                None,
            )
            .await?;
        match status.as_u16() {
            200 => Ok(v["id"].as_u64()),
            404 => Ok(None),
            _ => Err(refusal(status, &v)),
        }
    }

    /// Every installation of the app: (id, account login).
    pub async fn installations(&self, jwt: &str) -> Result<Vec<(u64, String)>, String> {
        let v = self
            .ok(
                Method::GET,
                "/app/installations?per_page=100",
                Auth::App(jwt),
                None,
            )
            .await?;
        Ok(v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|i| {
                        Some((
                            i["id"].as_u64()?,
                            i["account"]["login"].as_str().unwrap_or("").to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// The repositories one installation may reach: (full name, private, default branch).
    pub async fn installation_repos(
        &self,
        token: &str,
    ) -> Result<Vec<(String, bool, String)>, String> {
        let mut out = Vec::new();
        for page in 1..=10 {
            let v = self
                .ok(
                    Method::GET,
                    &format!("/installation/repositories?per_page=100&page={page}"),
                    Auth::Installation(token),
                    None,
                )
                .await?;
            let list = v["repositories"].as_array().cloned().unwrap_or_default();
            let n = list.len();
            for r in list {
                out.push((
                    r["full_name"].as_str().unwrap_or("").to_owned(),
                    r["private"].as_bool().unwrap_or(false),
                    r["default_branch"].as_str().unwrap_or("main").to_owned(),
                ));
            }
            if n < 100 {
                break;
            }
        }
        Ok(out)
    }

    /// The default branch of a repository.
    pub async fn default_branch(&self, token: &str, repo: &str) -> Result<String, String> {
        let v = self
            .ok(
                Method::GET,
                &format!("/repos/{repo}"),
                Auth::Installation(token),
                None,
            )
            .await?;
        Ok(v["default_branch"].as_str().unwrap_or("main").to_owned())
    }

    /// The commit at the head of a branch.
    pub async fn branch_head(
        &self,
        token: &str,
        repo: &str,
        branch: &str,
    ) -> Result<String, String> {
        let (status, v) = self
            .call(
                Method::GET,
                &format!("/repos/{repo}/branches/{}", enc(branch)),
                Auth::Installation(token),
                None,
            )
            .await?;
        if status.as_u16() == 404 {
            return Err(format!("{repo} has no branch {branch}"));
        }
        if !status.is_success() {
            return Err(refusal(status, &v));
        }
        v["commit"]["sha"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("GitHub sent no commit for {repo}@{branch}"))
    }

    /// A commit status: `pending`, `success`, `failure` or `error`, with a short reason.
    #[allow(clippy::too_many_arguments)]
    pub async fn set_status(
        &self,
        token: &str,
        repo: &str,
        sha: &str,
        state: &str,
        description: &str,
        target_url: &str,
        context: &str,
    ) -> Result<(), String> {
        let description: String = description.chars().take(140).collect();
        let mut body = json!({ "state": state, "description": description, "context": context });
        if !target_url.is_empty() {
            body["target_url"] = json!(target_url);
        }
        self.ok(
            Method::POST,
            &format!("/repos/{repo}/statuses/{sha}"),
            Auth::Installation(token),
            Some(body),
        )
        .await
        .map(|_| ())
    }

    /// Create the pull request's Crabploy comment, or update it when `existing` is known (and
    /// still there). Returns the comment id.
    pub async fn upsert_comment(
        &self,
        token: &str,
        repo: &str,
        pr: u64,
        existing: Option<u64>,
        body: &str,
    ) -> Result<u64, String> {
        if let Some(id) = existing {
            let (status, v) = self
                .call(
                    Method::PATCH,
                    &format!("/repos/{repo}/issues/comments/{id}"),
                    Auth::Installation(token),
                    Some(json!({ "body": body })),
                )
                .await?;
            if status.is_success() {
                return Ok(id);
            }
            if status.as_u16() != 404 {
                return Err(refusal(status, &v));
            }
            // someone deleted it: write a new one
        }
        let v = self
            .ok(
                Method::POST,
                &format!("/repos/{repo}/issues/{pr}/comments"),
                Auth::Installation(token),
                Some(json!({ "body": body })),
            )
            .await?;
        v["id"]
            .as_u64()
            .ok_or_else(|| "GitHub sent no comment id".into())
    }
}

fn refusal(status: StatusCode, v: &Value) -> String {
    let m = v["message"].as_str().unwrap_or("no reason given");
    format!("GitHub refused ({status}): {m}")
}

/// A branch name in a URL path: each segment encoded, the slashes kept (`feature/x`).
fn enc(s: &str) -> String {
    s.split('/')
        .map(|seg| url::form_urlencoded::byte_serialize(seg.as_bytes()).collect::<String>())
        .collect::<Vec<_>>()
        .join("/")
}
