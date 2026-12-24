//! A fake OpenID Connect provider for the Google sign-in tests (ADR 0032): discovery, a JWKS and
//! a token endpoint, with fixed throwaway RSA keys from `tests/fixtures`. No real Google.
#![allow(dead_code)]

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use ring::rand::SystemRandom;
use ring::signature::{RsaKeyPair, RSA_PKCS1_SHA256};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;

use crabployd::oidc::b64url_encode;

pub const CLIENT_ID: &str = "test-client.apps.example";
pub const CLIENT_SECRET: &str = "GOCSPX-test-secret-do-not-leak";

pub fn key(n: u8) -> RsaKeyPair {
    let der = match n {
        1 => &include_bytes!("../fixtures/oidc_test_rsa_1.pk8")[..],
        _ => &include_bytes!("../fixtures/oidc_test_rsa_2.pk8")[..],
    };
    RsaKeyPair::from_pkcs8(der).expect("test key")
}

pub fn jwk(kid: &str, kp: &RsaKeyPair) -> Value {
    let c: ring::rsa::PublicKeyComponents<Vec<u8>> = kp.public().into();
    json!({
        "kty": "RSA", "use": "sig", "alg": "RS256", "kid": kid,
        "n": b64url_encode(&c.n),
        "e": b64url_encode(&c.e),
    })
}

/// Sign a JWT with RS256.
pub fn sign(kid: &str, kp: &RsaKeyPair, claims: &Value) -> String {
    let header = json!({"alg": "RS256", "kid": kid, "typ": "JWT"});
    let msg = format!(
        "{}.{}",
        b64url_encode(header.to_string().as_bytes()),
        b64url_encode(claims.to_string().as_bytes())
    );
    let mut sig = vec![0u8; kp.public().modulus_len()];
    kp.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        msg.as_bytes(),
        &mut sig,
    )
    .expect("sign");
    format!("{msg}.{}", b64url_encode(&sig))
}

/// Who the fake provider says signs in, for one authorization code.
#[derive(Clone, Debug)]
pub struct Person {
    pub sub: String,
    pub email: String,
    pub email_verified: bool,
}

#[derive(Clone)]
struct Grant {
    person: Person,
    nonce: String,
    challenge: String,
    redirect_uri: String,
}

#[derive(Default)]
struct Inner {
    /// The key that signs new tokens: (kid, key number).
    signing: (String, u8),
    /// The keys the JWKS publishes.
    published: Vec<(String, u8)>,
    grants: HashMap<String, Grant>,
    jwks_fetches: usize,
    token_requests: Vec<String>,
}

#[derive(Clone)]
pub struct FakeProvider {
    pub issuer: String,
    inner: Arc<Mutex<Inner>>,
}

fn form(body: &str) -> HashMap<String, String> {
    url::form_urlencoded::parse(body.as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

impl FakeProvider {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr: SocketAddr = listener.local_addr().unwrap();
        let issuer = format!("http://127.0.0.1:{}", addr.port());
        let inner = Arc::new(Mutex::new(Inner {
            signing: ("k1".into(), 1),
            published: vec![("k1".into(), 1)],
            ..Default::default()
        }));
        let me = FakeProvider {
            issuer: issuer.clone(),
            inner: inner.clone(),
        };
        let srv = me.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let srv = srv.clone();
                tokio::spawn(async move {
                    let svc = service_fn(move |req| {
                        let srv = srv.clone();
                        async move { Ok::<_, Infallible>(srv.handle(req).await) }
                    });
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), svc)
                        .await;
                });
            }
        });
        me
    }

    async fn handle(&self, req: Request<hyper::body::Incoming>) -> Response<Full<Bytes>> {
        let path = req.uri().path().to_owned();
        let body = String::from_utf8_lossy(&req.into_body().collect().await.unwrap().to_bytes())
            .into_owned();
        let (status, v) = match path.as_str() {
            "/.well-known/openid-configuration" => (
                200,
                json!({
                    "issuer": self.issuer,
                    "authorization_endpoint": format!("{}/authorize", self.issuer),
                    "token_endpoint": format!("{}/token", self.issuer),
                    "jwks_uri": format!("{}/jwks", self.issuer),
                    "code_challenge_methods_supported": ["S256"],
                }),
            ),
            "/jwks" => {
                let mut i = self.inner.lock().unwrap();
                i.jwks_fetches += 1;
                let keys: Vec<Value> = i
                    .published
                    .iter()
                    .map(|(kid, n)| jwk(kid, &key(*n)))
                    .collect();
                (200, json!({ "keys": keys }))
            }
            "/token" => self.token(&body),
            _ => (404, json!({"error": "not_found"})),
        };
        Response::builder()
            .status(status)
            .header("content-type", "application/json")
            .body(Full::new(Bytes::from(v.to_string())))
            .unwrap()
    }

    fn token(&self, body: &str) -> (u16, Value) {
        let f = form(body);
        let mut i = self.inner.lock().unwrap();
        i.token_requests.push(body.to_owned());
        let get = |k: &str| f.get(k).cloned().unwrap_or_default();
        if get("grant_type") != "authorization_code"
            || get("client_id") != CLIENT_ID
            || get("client_secret") != CLIENT_SECRET
        {
            return (401, json!({"error": "invalid_client"}));
        }
        let Some(g) = i.grants.remove(&get("code")) else {
            return (400, json!({"error": "invalid_grant"}));
        };
        let challenge = b64url_encode(&Sha256::digest(get("code_verifier").as_bytes()));
        if challenge != g.challenge || get("redirect_uri") != g.redirect_uri {
            return (400, json!({"error": "invalid_grant"}));
        }
        let now = crabployd::util::now_secs();
        let claims = json!({
            "iss": self.issuer, "aud": CLIENT_ID, "sub": g.person.sub,
            "email": g.person.email, "email_verified": g.person.email_verified,
            "nonce": g.nonce, "iat": now, "exp": now + 3600, "name": "Test Person",
        });
        let (kid, n) = i.signing.clone();
        (
            200,
            json!({"id_token": sign(&kid, &key(n), &claims), "access_token": "ya29.fake", "token_type": "Bearer", "expires_in": 3599}),
        )
    }

    /// Play Google's consent screen: given the URL the daemon redirected the browser to, return
    /// the callback path (with `code` and `state`) Google would send the browser back to.
    pub fn authorize(&self, location: &str, person: Person) -> String {
        let u: url::Url = location.parse().unwrap();
        assert!(
            location.starts_with(&self.issuer),
            "redirected to {location}"
        );
        let q: HashMap<String, String> = u
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(q["client_id"], CLIENT_ID);
        assert_eq!(q["response_type"], "code");
        assert_eq!(q["code_challenge_method"], "S256");
        assert!(q["scope"].contains("openid") && q["scope"].contains("email"));
        let code = format!("code-{}", crabployd::util::random_hex(8));
        self.inner.lock().unwrap().grants.insert(
            code.clone(),
            Grant {
                person,
                nonce: q["nonce"].clone(),
                challenge: q["code_challenge"].clone(),
                redirect_uri: q["redirect_uri"].clone(),
            },
        );
        let cb: url::Url = q["redirect_uri"].parse().unwrap();
        format!("{}?code={}&state={}", cb.path(), code, q["state"])
    }

    /// Rotate: publish key 2 under a new kid and sign with it from now on.
    pub fn rotate(&self) {
        let mut i = self.inner.lock().unwrap();
        i.signing = ("k2".into(), 2);
        i.published = vec![("k2".into(), 2)];
    }

    pub fn jwks_fetches(&self) -> usize {
        self.inner.lock().unwrap().jwks_fetches
    }
}

/// What a browser does on the approval page: load it (keeping its cookie), then press
/// "Continue with Google" (a form POST carrying the page's token). Returns the approval page and
/// the answer to the POST: its status and `Location`.
pub async fn continue_with_google(
    api: SocketAddr,
    user_code: &str,
) -> (String, u16, Option<String>) {
    continue_with(api, user_code, "google").await
}

/// The `Origin` a browser sends with a form from a page with these headers to the page's own host:
/// `null` when the page's referrer policy is `no-referrer` (the Fetch standard, "append a request
/// `Origin` header").
fn form_origin(api: SocketAddr, page: &hyper::HeaderMap) -> String {
    match page.get("referrer-policy").map(|v| v.to_str().unwrap()) {
        Some("no-referrer") => "null".to_owned(),
        _ => format!("http://{api}"),
    }
}

/// [`continue_with_google`] for any provider the page offers: press "Continue with <provider>".
/// The form carries the `Origin` a browser would send from that page.
pub async fn continue_with(
    api: SocketAddr,
    user_code: &str,
    provider: &str,
) -> (String, u16, Option<String>) {
    use hyper_util::client::legacy::{connect::HttpConnector, Client};
    use hyper_util::rt::TokioExecutor;
    let c: Client<HttpConnector, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    let req = Request::builder()
        .uri(format!("http://{api}/login/device?code={user_code}"))
        .body(Full::new(Bytes::new()))
        .unwrap();
    let r = c.request(req).await.unwrap();
    assert_eq!(r.status().as_u16(), 200, "the approval page");
    let cookie = r
        .headers()
        .get("set-cookie")
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_owned())
        .expect("the approval page sets its cookie");
    let origin = form_origin(api, r.headers());
    let page =
        String::from_utf8_lossy(&r.into_body().collect().await.unwrap().to_bytes()).into_owned();
    let token = page
        .split("name=\"t\" value=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("the form's token")
        .to_owned();
    let (status, location) = post_start_from(
        api,
        provider,
        Some(&cookie),
        &format!("code={user_code}&t={token}"),
        Some(&origin),
    )
    .await;
    (page, status, location)
}

/// `POST /auth/oidc/google/start` with this cookie and form body.
pub async fn post_start(
    api: SocketAddr,
    cookie: Option<&str>,
    form: &str,
) -> (u16, Option<String>) {
    post_start_for(api, "google", cookie, form).await
}

/// `POST /auth/oidc/<provider>/start` with this cookie and form body.
pub async fn post_start_for(
    api: SocketAddr,
    provider: &str,
    cookie: Option<&str>,
    form: &str,
) -> (u16, Option<String>) {
    post_start_from(api, provider, cookie, form, None).await
}

/// [`post_start_for`] as a browser sends it from a page of `origin`.
pub async fn post_start_from(
    api: SocketAddr,
    provider: &str,
    cookie: Option<&str>,
    form: &str,
    origin: Option<&str>,
) -> (u16, Option<String>) {
    use hyper_util::client::legacy::{connect::HttpConnector, Client};
    use hyper_util::rt::TokioExecutor;
    let c: Client<HttpConnector, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    let mut req = Request::builder()
        .method(hyper::Method::POST)
        .uri(format!("http://{api}/auth/oidc/{provider}/start"))
        .header("content-type", "application/x-www-form-urlencoded");
    if let Some(c) = cookie {
        req = req.header("cookie", c);
    }
    if let Some(o) = origin {
        req = req.header("origin", o);
    }
    let r = c
        .request(req.body(Full::new(Bytes::from(form.to_owned()))).unwrap())
        .await
        .unwrap();
    let status = r.status().as_u16();
    let location = r
        .headers()
        .get("location")
        .map(|v| v.to_str().unwrap().to_owned());
    // what the browser keeps for the way back: the cookie that ties the sign-in to it
    let cookie = r
        .headers()
        .get("set-cookie")
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_owned());
    if let (Some(cookie), Some(state)) = (cookie, location.as_deref().and_then(state_of)) {
        BROWSER_COOKIES.lock().unwrap().insert(state, cookie);
    }
    (status, location)
}

/// The cookies of the browsers that pressed Continue, by the `state` of the sign-in each started.
static BROWSER_COOKIES: std::sync::Mutex<std::collections::BTreeMap<String, String>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

fn state_of(url: &str) -> Option<String> {
    url.split(['?', '&'])
        .find_map(|kv| kv.strip_prefix("state="))
        .map(str::to_owned)
}

/// The cookie header the browser that started this sign-in sends when the provider sends it back
/// to `callback` (a path with `state=`). `None` for any other browser.
pub fn cookie_for(callback: &str) -> Option<String> {
    BROWSER_COOKIES
        .lock()
        .unwrap()
        .get(&state_of(callback)?)
        .cloned()
}

/// The browser that started the sign-in follows the provider's redirect back: status and page.
pub async fn come_back(api: SocketAddr, callback: &str) -> (u16, String) {
    use hyper_util::client::legacy::{connect::HttpConnector, Client};
    use hyper_util::rt::TokioExecutor;
    let c: Client<HttpConnector, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    let mut req = Request::builder().uri(format!("http://{api}{callback}"));
    if let Some(cookie) = cookie_for(callback) {
        req = req.header("cookie", cookie);
    }
    let r = c
        .request(req.body(Full::new(Bytes::new())).unwrap())
        .await
        .unwrap();
    let status = r.status().as_u16();
    let page =
        String::from_utf8_lossy(&r.into_body().collect().await.unwrap().to_bytes()).into_owned();
    (status, page)
}

// ---------------------------------------------------------------------------------------------
// A stand-in GitHub for "Sign in with GitHub" (ADR 0039): the OAuth token endpoint (with PKCE),
// `/user` and `/user/emails`. One server plays github.com and api.github.com.
// ---------------------------------------------------------------------------------------------

pub const GH_CLIENT_ID: &str = "Ov23li-test-client";
pub const GH_CLIENT_SECRET: &str = "gh-test-secret-do-not-leak";

/// Who signs in at the stand-in GitHub: their numeric id and their email addresses as
/// (address, primary, verified).
#[derive(Clone, Debug)]
pub struct GhPerson {
    pub id: u64,
    pub emails: Vec<(String, bool, bool)>,
}

impl GhPerson {
    /// One primary, verified address.
    pub fn verified(id: u64, email: &str) -> Self {
        Self {
            id,
            emails: vec![(email.into(), true, true)],
        }
    }
}

#[derive(Clone)]
struct GhGrant {
    person: GhPerson,
    challenge: String,
    redirect_uri: String,
}

#[derive(Default)]
struct GhInner {
    grants: HashMap<String, GhGrant>,
    tokens: HashMap<String, GhPerson>,
    /// Every request the stand-in saw: (method, path, body).
    seen: Vec<(String, String, String)>,
}

#[derive(Clone)]
pub struct FakeGithubOauth {
    pub url: String,
    inner: Arc<Mutex<GhInner>>,
}

impl FakeGithubOauth {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let inner = Arc::new(Mutex::new(GhInner::default()));
        let i2 = inner.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let inner = i2.clone();
                tokio::spawn(async move {
                    let svc = service_fn(move |req: Request<hyper::body::Incoming>| {
                        let inner = inner.clone();
                        async move { Ok::<_, Infallible>(gh_answer(&inner, req).await) }
                    });
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), svc)
                        .await;
                });
            }
        });
        Self { url, inner }
    }

    /// Play GitHub's consent screen: given the URL the daemon sent the browser to, return the
    /// callback path (with `code` and `state`) GitHub would send the browser back to.
    pub fn authorize(&self, location: &str, person: GhPerson) -> String {
        assert!(
            location.starts_with(&format!("{}/login/oauth/authorize?", self.url)),
            "redirected to {location}"
        );
        let u: url::Url = location.parse().unwrap();
        let q: HashMap<String, String> = u
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(q["client_id"], GH_CLIENT_ID);
        assert_eq!(
            q["scope"], "user:email",
            "only the email scope is asked for"
        );
        assert_eq!(q["code_challenge_method"], "S256");
        assert!(
            !q.contains_key("nonce"),
            "GitHub gets no OpenID Connect nonce"
        );
        let code = format!("ghcode-{}", crabployd::util::random_hex(8));
        self.inner.lock().unwrap().grants.insert(
            code.clone(),
            GhGrant {
                person,
                challenge: q["code_challenge"].clone(),
                redirect_uri: q["redirect_uri"].clone(),
            },
        );
        let cb: url::Url = q["redirect_uri"].parse().unwrap();
        format!("{}?code={}&state={}", cb.path(), code, q["state"])
    }

    pub fn seen(&self) -> Vec<(String, String, String)> {
        self.inner.lock().unwrap().seen.clone()
    }
}

async fn gh_answer(
    inner: &Arc<Mutex<GhInner>>,
    req: Request<hyper::body::Incoming>,
) -> Response<Full<Bytes>> {
    let method = req.method().to_string();
    let path = req.uri().path().to_owned();
    let auth = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let body =
        String::from_utf8_lossy(&req.into_body().collect().await.unwrap().to_bytes()).into_owned();
    let mut i = inner.lock().unwrap();
    i.seen.push((method.clone(), path.clone(), body.clone()));
    let reply = |status: u16, v: Value| {
        Response::builder()
            .status(status)
            .header("content-type", "application/json")
            .body(Full::new(Bytes::from(v.to_string())))
            .unwrap()
    };
    let person = |i: &GhInner| {
        auth.strip_prefix("Bearer ")
            .and_then(|t| i.tokens.get(t).cloned())
    };
    match (method.as_str(), path.as_str()) {
        ("POST", "/login/oauth/access_token") => {
            let f = form(&body);
            // GitHub answers a bad exchange with 200 and an `error` field
            let refuse = |e: &str| reply(200, json!({"error": e}));
            if f.get("client_id").map(String::as_str) != Some(GH_CLIENT_ID)
                || f.get("client_secret").map(String::as_str) != Some(GH_CLIENT_SECRET)
            {
                return refuse("incorrect_client_credentials");
            }
            let Some(g) = f.get("code").and_then(|c| i.grants.remove(c)) else {
                return refuse("bad_verification_code");
            };
            let challenge = b64url_encode(&Sha256::digest(
                f.get("code_verifier").cloned().unwrap_or_default().as_bytes(),
            ));
            if challenge != g.challenge {
                return refuse("bad_verification_code");
            }
            if f.get("redirect_uri") != Some(&g.redirect_uri) {
                return refuse("redirect_uri_mismatch");
            }
            let token = format!("gho_{}", crabployd::util::random_hex(12));
            i.tokens.insert(token.clone(), g.person);
            reply(
                200,
                json!({"access_token": token, "token_type": "bearer", "scope": "user:email"}),
            )
        }
        ("GET", "/user") => match person(&i) {
            Some(p) => reply(200, json!({"id": p.id, "login": format!("user{}", p.id)})),
            None => reply(401, json!({"message": "Bad credentials"})),
        },
        ("GET", "/user/emails") => match person(&i) {
            Some(p) => reply(
                200,
                Value::Array(
                    p.emails
                        .iter()
                        .map(|(e, primary, verified)| {
                            json!({"email": e, "primary": primary, "verified": verified, "visibility": null})
                        })
                        .collect(),
                ),
            ),
            None => reply(401, json!({"message": "Bad credentials"})),
        },
        _ => reply(404, json!({"message": "Not Found"})),
    }
}

/// A `server.env` with these values, in a folder of its own, for a test daemon's config.
pub fn server_env(values: &[(&str, &str)]) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "crabploy-server-env-{}",
        crabployd::util::random_hex(6)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("server.env");
    let text: String = values.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
    std::fs::write(&path, text).unwrap();
    path
}
