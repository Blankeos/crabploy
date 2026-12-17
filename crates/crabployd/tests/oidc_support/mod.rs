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
    let page =
        String::from_utf8_lossy(&r.into_body().collect().await.unwrap().to_bytes()).into_owned();
    let token = page
        .split("name=\"t\" value=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("the form's token")
        .to_owned();
    let (status, location) =
        post_start(api, Some(&cookie), &format!("code={user_code}&t={token}")).await;
    (page, status, location)
}

/// `POST /auth/oidc/google/start` with this cookie and form body.
pub async fn post_start(
    api: SocketAddr,
    cookie: Option<&str>,
    form: &str,
) -> (u16, Option<String>) {
    use hyper_util::client::legacy::{connect::HttpConnector, Client};
    use hyper_util::rt::TokioExecutor;
    let c: Client<HttpConnector, Full<Bytes>> = Client::builder(TokioExecutor::new()).build_http();
    let mut req = Request::builder()
        .method(hyper::Method::POST)
        .uri(format!("http://{api}/auth/oidc/google/start"))
        .header("content-type", "application/x-www-form-urlencoded");
    if let Some(c) = cookie {
        req = req.header("cookie", c);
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
    (status, location)
}
