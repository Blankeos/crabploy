//! Sign in with Google: OpenID Connect, bring your own client (ADR 0032).
//!
//! The daemon is a relying party using the authorization code flow with PKCE, `state` and
//! `nonce`. The CLI never talks to Google: it asks the daemon for a short code
//! (`POST /v1/login/device`), the person opens the approval page on the server
//! (`/login/device?code=...`), confirms the code and signs in with Google, and the CLI, polling
//! with its secret device code (`POST /v1/login/device/poll`), receives an ordinary session
//! token. One flow works on a laptop and over SSH.
//!
//! ID tokens are always verified here: RS256 signature against the provider's JWKS (cached,
//! refetched on an unknown key id at most once a minute), `iss`, `aud`, `exp`/`iat` with 60 s of
//! skew, `nonce`, and `email_verified`. The account is found by the provider's `sub`; the email
//! is used once, to match an invitation. Provider tokens are never stored or logged.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use crabploy_types::{code, DevicePending, DevicePoll, DeviceStart, DeviceStarted, ErrorBody};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::{CACHE_CONTROL, CONTENT_TYPE, LOCATION};
use hyper::{Method, Request, Response, StatusCode};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::TokioExecutor;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::accounts::PeerIp;
use crate::api::{error, error_for, json, read_json, ApiBody};
use crate::state::State;
use crate::store::{OidcSettings, UserRow};
use crate::util::random_hex;

/// Google's issuer, the preset for `crabployd auth google set`.
pub const GOOGLE_ISSUER: &str = "https://accounts.google.com";
/// How long a device code and a pending browser sign-in live.
const PENDING_SECS: i64 = 600;
/// How often the CLI polls.
const POLL_SECS: u64 = 2;
/// Clock skew allowed on `exp` and `iat`.
const SKEW_SECS: i64 = 60;
/// Device codes one address may start per window, and failed callbacks per address.
const MAX_STARTS_IP: u32 = 30;
const MAX_CALLBACK_FAILS_IP: u32 = 20;
const WINDOW_SECS: i64 = 15 * 60;
/// At most this many pending sign-ins are kept (oldest dropped), so a flood cannot grow memory.
const MAX_PENDING: usize = 2_000;
/// The JWKS is refetched for an unknown key id at most this often.
const JWKS_REFETCH_SECS: i64 = 60;
/// Discovery is reread after this long.
const DISCOVERY_SECS: i64 = 3600;
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

/// The path Google sends the browser back to. Register `https://<server>` + this.
pub const CALLBACK_PATH: &str = "/auth/oidc/google/callback";
const START_PATH: &str = "/auth/oidc/google/start";
/// The cookie that proves "Continue with Google" was pressed on the approval page itself.
const APPROVAL_COOKIE: &str = "crabploy_approval";

// ---------------------------------------------------------------------------------------------
// base64url
// ---------------------------------------------------------------------------------------------

pub fn b64url_encode(data: &[u8]) -> String {
    crabploy_types::b64::encode(data)
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_")
}

pub fn b64url_decode(text: &str) -> Result<Vec<u8>, String> {
    let mut s = text.replace('-', "+").replace('_', "/");
    while !s.len().is_multiple_of(4) {
        s.push('=');
    }
    crabploy_types::b64::decode(&s)
}

// ---------------------------------------------------------------------------------------------
// ID token verification (pure: no network, testable with fixed keys)
// ---------------------------------------------------------------------------------------------

/// One RSA public key from a JWKS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Jwk {
    pub n: Vec<u8>,
    pub e: Vec<u8>,
}

/// Parse a JWKS document: the RSA signing keys by `kid`.
pub fn parse_jwks(doc: &Value) -> HashMap<String, Jwk> {
    let mut out = HashMap::new();
    for k in doc
        .get("keys")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
    {
        let s = |f: &str| k.get(f).and_then(|v| v.as_str());
        if s("kty") != Some("RSA") || s("use").is_some_and(|u| u != "sig") {
            continue;
        }
        if s("alg").is_some_and(|a| a != "RS256") {
            continue;
        }
        let (Some(kid), Some(n), Some(e)) = (s("kid"), s("n"), s("e")) else {
            continue;
        };
        if let (Ok(n), Ok(e)) = (b64url_decode(n), b64url_decode(e)) {
            out.insert(kid.to_owned(), Jwk { n, e });
        }
    }
    out
}

/// What a valid ID token must say.
pub struct Expect<'a> {
    /// Accepted `iss` values (Google uses two spellings).
    pub issuers: &'a [String],
    pub client_id: &'a str,
    pub nonce: &'a str,
    pub now: i64,
}

/// The claims Crabploy uses from a verified ID token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claims {
    pub sub: String,
    pub email: String,
    pub name: Option<String>,
    pub hd: Option<String>,
}

/// Why an ID token was refused. `UnknownKey` means: refetch the JWKS and try once more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyError {
    UnknownKey(String),
    Invalid(String),
}

impl std::fmt::Display for VerifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VerifyError::UnknownKey(k) => {
                write!(f, "the ID token is signed with an unknown key ({k})")
            }
            VerifyError::Invalid(m) => f.write_str(m),
        }
    }
}

fn bad(m: impl Into<String>) -> VerifyError {
    VerifyError::Invalid(m.into())
}

/// The header's `kid`, without verifying anything (to pick the key).
pub fn token_kid(token: &str) -> Option<String> {
    let header = token.split('.').next()?;
    let h: Value = serde_json::from_slice(&b64url_decode(header).ok()?).ok()?;
    h.get("kid").and_then(|v| v.as_str()).map(str::to_owned)
}

/// Verify a compact JWS ID token and its claims.
pub fn verify_id_token(
    token: &str,
    keys: &HashMap<String, Jwk>,
    want: &Expect<'_>,
) -> Result<Claims, VerifyError> {
    let parts: Vec<&str> = token.split('.').collect();
    let [h64, p64, s64] = parts.as_slice() else {
        return Err(bad("the ID token is not a signed JWT"));
    };
    let header: Value = serde_json::from_slice(
        &b64url_decode(h64).map_err(|_| bad("the ID token header is not base64url"))?,
    )
    .map_err(|_| bad("the ID token header is not JSON"))?;
    if header.get("alg").and_then(|v| v.as_str()) != Some("RS256") {
        return Err(bad("the ID token is not signed with RS256"));
    }
    let kid = header
        .get("kid")
        .and_then(|v| v.as_str())
        .ok_or_else(|| bad("the ID token has no key id"))?;
    let key = keys
        .get(kid)
        .ok_or_else(|| VerifyError::UnknownKey(kid.to_owned()))?;
    let sig = b64url_decode(s64).map_err(|_| bad("the ID token signature is not base64url"))?;
    let signed = format!("{h64}.{p64}");
    let public = ring::signature::RsaPublicKeyComponents {
        n: &key.n,
        e: &key.e,
    };
    public
        .verify(
            &ring::signature::RSA_PKCS1_2048_8192_SHA256,
            signed.as_bytes(),
            &sig,
        )
        .map_err(|_| bad("the ID token signature does not verify"))?;
    let c: Value = serde_json::from_slice(
        &b64url_decode(p64).map_err(|_| bad("the ID token payload is not base64url"))?,
    )
    .map_err(|_| bad("the ID token payload is not JSON"))?;
    let s = |f: &str| c.get(f).and_then(|v| v.as_str());
    let iss = s("iss").ok_or_else(|| bad("the ID token has no issuer"))?;
    if !want.issuers.iter().any(|i| i == iss) {
        return Err(bad(format!(
            "the ID token comes from another issuer ({iss})"
        )));
    }
    let aud_ok = match c.get("aud") {
        Some(Value::String(a)) => a == want.client_id,
        Some(Value::Array(list)) => {
            list.iter().any(|a| a.as_str() == Some(want.client_id))
                && (list.len() == 1 || s("azp") == Some(want.client_id))
        }
        _ => false,
    };
    if !aud_ok {
        return Err(bad("the ID token is for another client (aud)"));
    }
    let num = |f: &str| c.get(f).and_then(|v| v.as_i64());
    let exp = num("exp").ok_or_else(|| bad("the ID token has no expiry"))?;
    if exp + SKEW_SECS < want.now {
        return Err(bad("the ID token has expired"));
    }
    if let Some(iat) = num("iat") {
        if iat - SKEW_SECS > want.now {
            return Err(bad("the ID token is issued in the future"));
        }
    }
    let nonce = s("nonce").ok_or_else(|| bad("the ID token has no nonce"))?;
    if !constant_eq(nonce.as_bytes(), want.nonce.as_bytes()) {
        return Err(bad("the ID token nonce does not match this sign-in"));
    }
    let sub = s("sub")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| bad("the ID token has no subject"))?;
    let email = s("email").ok_or_else(|| bad("the ID token has no email (the `email` scope)"))?;
    let verified = match c.get("email_verified") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(t)) => t == "true",
        _ => false,
    };
    if !verified {
        return Err(bad(format!("Google has not verified the email {email}")));
    }
    Ok(Claims {
        sub: sub.to_owned(),
        email: email.to_lowercase(),
        name: s("name").map(str::to_owned),
        hd: s("hd").map(str::to_owned),
    })
}

pub(crate) fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The issuers an ID token may name for these settings (Google uses two spellings).
pub fn accepted_issuers(issuer: &str) -> Vec<String> {
    let mut v = vec![issuer.trim_end_matches('/').to_owned()];
    if issuer.trim_end_matches('/') == GOOGLE_ISSUER {
        v.push("accounts.google.com".into());
    }
    v
}

/// May the daemon talk to this issuer? HTTPS always; plain HTTP only to this machine (tests and
/// local providers).
pub fn issuer_allowed(issuer: &str) -> Result<(), String> {
    let u: url::Url = issuer
        .parse()
        .map_err(|e| format!("the issuer {issuer:?} is not a URL: {e}"))?;
    match u.scheme() {
        "https" => Ok(()),
        "http" if matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")) => Ok(()),
        _ => Err(format!(
            "the issuer {issuer:?} must use https (plain http only for 127.0.0.1)"
        )),
    }
}

// ---------------------------------------------------------------------------------------------
// The provider: discovery and keys, fetched over HTTPS and cached
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Provider {
    issuer: String,
    settings_at: i64,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    keys: HashMap<String, Jwk>,
    discovered_at: i64,
    keys_at: i64,
}

#[derive(Debug, Clone)]
enum DeviceStatus {
    Pending,
    Approved(Box<crabploy_types::LoginResponse>),
    Denied(String),
}

#[derive(Debug, Clone)]
struct Device {
    user_code: String,
    label: Option<String>,
    ip: PeerIp,
    user_agent: Option<String>,
    expires_at: i64,
    status: DeviceStatus,
}

/// Who a browser sign-in is for: a terminal waiting on `crabploy login --google`, or the web
/// dashboard (ADR 0035), which gets its cookie session straight from the callback.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SignInFor {
    Device(String),
    /// `binding` is also in a short-lived cookie set when the sign-in started, so a callback link
    /// made by someone else cannot sign this browser in to their account.
    Dashboard {
        binding: String,
    },
}

#[derive(Debug, Clone)]
struct BrowserSignIn {
    for_: SignInFor,
    nonce: String,
    verifier: String,
    expires_at: i64,
}

/// Per-daemon OpenID Connect state: pending sign-ins (in memory: a restart only cancels sign-ins
/// in progress) and the provider cache.
pub struct Oidc {
    devices: Mutex<HashMap<String, Device>>,
    by_user_code: Mutex<HashMap<String, String>>,
    browser: Mutex<HashMap<String, BrowserSignIn>>,
    provider: tokio::sync::Mutex<Option<Provider>>,
    client: Client<HttpsConnector<HttpConnector>, Full<Bytes>>,
}

impl Default for Oidc {
    fn default() -> Self {
        Self::new()
    }
}

impl Oidc {
    pub fn new() -> Self {
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let https = HttpsConnectorBuilder::new()
            .with_provider_and_webpki_roots(provider)
            .expect("tls roots")
            .https_or_http()
            .enable_http1()
            .build();
        Self {
            devices: Mutex::new(HashMap::new()),
            by_user_code: Mutex::new(HashMap::new()),
            browser: Mutex::new(HashMap::new()),
            provider: tokio::sync::Mutex::new(None),
            client: Client::builder(TokioExecutor::new()).build(https),
        }
    }

    fn prune(&self, now: i64) {
        let mut d = self.devices.lock().expect("lock");
        let mut u = self.by_user_code.lock().expect("lock");
        d.retain(|_, v| v.expires_at > now);
        u.retain(|_, h| d.contains_key(h));
        self.browser
            .lock()
            .expect("lock")
            .retain(|_, v| v.expires_at > now);
    }

    async fn fetch_json(
        &self,
        method: Method,
        url: &str,
        form: Option<String>,
    ) -> Result<Value, String> {
        let mut b = Request::builder()
            .method(method)
            .uri(url)
            .header("accept", "application/json")
            .header(
                "user-agent",
                concat!("crabployd/", env!("CARGO_PKG_VERSION")),
            );
        let body = match form {
            Some(f) => {
                b = b.header(CONTENT_TYPE, "application/x-www-form-urlencoded");
                Full::new(Bytes::from(f))
            }
            None => Full::new(Bytes::new()),
        };
        let req = b.body(body).map_err(|e| e.to_string())?;
        let resp = tokio::time::timeout(HTTP_TIMEOUT, self.client.request(req))
            .await
            .map_err(|_| "the sign-in provider did not answer in time".to_string())?
            .map_err(|e| format!("cannot reach the sign-in provider: {e}"))?;
        let status = resp.status();
        let bytes = tokio::time::timeout(HTTP_TIMEOUT, resp.into_body().collect())
            .await
            .map_err(|_| "the sign-in provider did not answer in time".to_string())?
            .map_err(|e| e.to_string())?
            .to_bytes();
        if bytes.len() > 1 << 20 {
            return Err("the sign-in provider sent too much".into());
        }
        let v: Value = serde_json::from_slice(&bytes)
            .map_err(|_| format!("the sign-in provider answered {status} without JSON"))?;
        if !status.is_success() {
            // the error code only: an error body never carries a token we would log
            let e = v.get("error").and_then(|x| x.as_str()).unwrap_or("error");
            return Err(format!("the sign-in provider refused ({status}): {e}"));
        }
        Ok(v)
    }

    /// Discovery plus keys, refreshed when the settings changed or the cache is old.
    async fn provider(&self, s: &OidcSettings, now: i64) -> Result<Provider, String> {
        let mut slot = self.provider.lock().await;
        if let Some(p) = slot.as_ref() {
            if p.issuer == s.issuer
                && p.settings_at == s.updated_at
                && now - p.discovered_at < DISCOVERY_SECS
            {
                return Ok(p.clone());
            }
        }
        issuer_allowed(&s.issuer)?;
        let base = s.issuer.trim_end_matches('/');
        let d = self
            .fetch_json(
                Method::GET,
                &format!("{base}/.well-known/openid-configuration"),
                None,
            )
            .await?;
        let field = |k: &str| {
            d.get(k)
                .and_then(|v| v.as_str())
                .map(str::to_owned)
                .ok_or_else(|| format!("the provider's discovery document has no {k}"))
        };
        let p = Provider {
            issuer: s.issuer.clone(),
            settings_at: s.updated_at,
            authorization_endpoint: field("authorization_endpoint")?,
            token_endpoint: field("token_endpoint")?,
            jwks_uri: field("jwks_uri")?,
            keys: HashMap::new(),
            discovered_at: now,
            keys_at: 0,
        };
        for u in [&p.authorization_endpoint, &p.token_endpoint, &p.jwks_uri] {
            issuer_allowed(u).map_err(|_| format!("the provider endpoint {u} must use https"))?;
        }
        let keys = parse_jwks(&self.fetch_json(Method::GET, &p.jwks_uri, None).await?);
        let p = Provider {
            keys,
            keys_at: now,
            ..p
        };
        *slot = Some(p.clone());
        Ok(p)
    }

    /// Refetch the keys (an unknown key id: the provider rotated), at most once a minute.
    async fn refresh_keys(&self, now: i64) -> Result<Option<Provider>, String> {
        let mut slot = self.provider.lock().await;
        let Some(p) = slot.as_mut() else {
            return Ok(None);
        };
        if now - p.keys_at < JWKS_REFETCH_SECS {
            return Ok(None);
        }
        p.keys = parse_jwks(&self.fetch_json(Method::GET, &p.jwks_uri, None).await?);
        p.keys_at = now;
        Ok(Some(p.clone()))
    }
}

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

fn sha256_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn pkce_challenge(verifier: &str) -> String {
    b64url_encode(&Sha256::digest(verifier.as_bytes()))
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    url::form_urlencoded::parse(query.unwrap_or("").as_bytes())
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}

/// The server's own public URL (the API hostname), the base of the redirect URI.
pub fn public_base(state: &State) -> String {
    state.url_for(&state.cfg.host)
}

pub fn redirect_uri(state: &State) -> String {
    format!("{}{CALLBACK_PATH}", public_base(state))
}

/// The redirect URI for a server config, as `crabployd auth google set` prints it (the same
/// rule as [`State::url_for`]).
pub fn redirect_uri_for(cfg: &crate::config::Config) -> String {
    let base = if cfg.tls {
        match cfg.https_listen.port() {
            443 => format!("https://{}", cfg.host),
            p => format!("https://{}:{p}", cfg.host),
        }
    } else {
        match cfg.http_listen.port() {
            80 => format!("http://{}", cfg.host),
            p => format!("http://{}:{p}", cfg.host),
        }
    };
    format!("{base}{CALLBACK_PATH}")
}

/// Why Google would refuse this server's address as a redirect, if it would: Google wants a
/// real domain (not an IP address, not a shared generated name) and HTTPS.
pub fn redirect_problem(cfg: &crate::config::Config) -> Option<String> {
    let host = cfg.host.trim_end_matches('.');
    if host.parse::<std::net::IpAddr>().is_ok() || host == "localhost" {
        return Some(format!(
            "{host} is an IP address or localhost; Google only accepts a redirect to a real domain"
        ));
    }
    if host.ends_with(&format!(".{}", crate::wildcard_dns::PROVIDER)) {
        return Some(format!(
            "{host} is a generated address under {}; Google only accepts a redirect to your own domain",
            crate::wildcard_dns::PROVIDER
        ));
    }
    if !cfg.tls {
        return Some(
            "this server runs without HTTPS; Google only accepts an https redirect".into(),
        );
    }
    None
}

fn not_configured() -> ErrorBody {
    ErrorBody::new(code::NOT_FOUND, "Google sign-in is not set up on this server")
        .hint("Log in with your email and password, or ask the Owner to run `sudo crabployd auth google set` on the server.")
}

fn peer(req: &Request<Incoming>) -> PeerIp {
    req.extensions()
        .get::<PeerIp>()
        .cloned()
        .unwrap_or_default()
}

fn user_agent_of(req: &Request<Incoming>) -> Option<String> {
    req.headers()
        .get(hyper::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.chars().filter(|c| !c.is_control()).take(200).collect())
        .filter(|v: &String| !v.is_empty())
}

// ---------------------------------------------------------------------------------------------
// The CLI side: start and poll
// ---------------------------------------------------------------------------------------------

/// `POST /v1/login/device` (no token): start a Google sign-in for a CLI.
pub async fn device_start(state: Arc<State>, req: Request<Incoming>) -> Response<ApiBody> {
    let ip = peer(&req);
    let ua = user_agent_of(&req);
    let body: DeviceStart = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    match state.store.oidc_get() {
        Ok(Some(_)) => {}
        Ok(None) => return error(StatusCode::NOT_FOUND, not_configured()),
        Err(e) => return error_for(ErrorBody::new(code::INTERNAL, e.to_string())),
    }
    let now = state.now();
    let ip_key = format!("oidc-start:{}", ip.0.as_deref().unwrap_or("?"));
    if state
        .accounts
        .blocked(&ip_key, MAX_STARTS_IP, WINDOW_SECS, now)
    {
        return error(
            StatusCode::TOO_MANY_REQUESTS,
            ErrorBody::new(
                code::RATE_LIMITED,
                "too many sign-ins started from this address",
            )
            .hint("Wait 15 minutes and try again."),
        );
    }
    state.accounts.fail(&ip_key, WINDOW_SECS, now);
    state.oidc.prune(now);
    {
        // Full: the address holding the most pending sign-ins gives up its oldest one, so
        // whoever is flooding pays for it and someone signing in once always gets a place.
        let mut devices = state.oidc.devices.lock().expect("lock");
        if devices.len() >= MAX_PENDING {
            if let Some(victim) = oldest_of_busiest_address(&devices) {
                devices.remove(&victim);
            }
        }
    }
    let device_code = format!("cbd_{}", random_hex(32));
    let user_code = crate::auth::new_setup_code();
    let label = body
        .label
        .map(|l| {
            l.chars()
                .filter(|c| !c.is_control())
                .take(60)
                .collect::<String>()
        })
        .filter(|l| !l.is_empty());
    let hash = sha256_hex(&device_code);
    state.oidc.devices.lock().expect("lock").insert(
        hash.clone(),
        Device {
            user_code: user_code.clone(),
            label,
            ip,
            user_agent: ua,
            expires_at: now + PENDING_SECS,
            status: DeviceStatus::Pending,
        },
    );
    state
        .oidc
        .by_user_code
        .lock()
        .expect("lock")
        .insert(user_code.clone(), hash);
    json(
        StatusCode::OK,
        &DeviceStarted {
            ok: true,
            provider: "google".into(),
            verification_url: format!(
                "{}/login/device?code={}",
                public_base(&state),
                enc(&user_code)
            ),
            device_code,
            user_code,
            interval_secs: POLL_SECS,
            expires_in_secs: PENDING_SECS as u64,
        },
    )
}

/// `POST /v1/login/device/poll` (no token): pending, the session token (once), or why not.
pub async fn device_poll(state: Arc<State>, req: Request<Incoming>) -> Response<ApiBody> {
    let body: DevicePoll = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let now = state.now();
    state.oidc.prune(now);
    let hash = sha256_hex(&body.device_code);
    let mut devices = state.oidc.devices.lock().expect("lock");
    let Some(d) = devices.get(&hash).cloned() else {
        return error(
            StatusCode::UNAUTHORIZED,
            ErrorBody::new(code::UNAUTHORIZED, "this sign-in expired or is unknown")
                .hint("Run `crabploy login` again."),
        );
    };
    match d.status {
        DeviceStatus::Pending => json(
            StatusCode::OK,
            &DevicePending {
                ok: true,
                status: "pending".into(),
            },
        ),
        DeviceStatus::Approved(resp) => {
            // the token is handed out once
            devices.remove(&hash);
            state
                .oidc
                .by_user_code
                .lock()
                .expect("lock")
                .remove(&d.user_code);
            json(StatusCode::OK, &*resp)
        }
        DeviceStatus::Denied(msg) => {
            devices.remove(&hash);
            state
                .oidc
                .by_user_code
                .lock()
                .expect("lock")
                .remove(&d.user_code);
            error(
                StatusCode::UNAUTHORIZED,
                ErrorBody::new(code::UNAUTHORIZED, msg),
            )
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The browser side: the approval page, the redirect to the provider, the callback
// ---------------------------------------------------------------------------------------------

/// Is this a path the sign-in pages answer? (`/login/device`, `/auth/oidc/...`)
pub fn is_web_path(path: &str) -> bool {
    path == "/login/device" || path.starts_with("/auth/oidc/")
}

pub async fn web(state: Arc<State>, req: Request<Incoming>) -> Response<ApiBody> {
    let path = req.uri().path().to_owned();
    let query = req.uri().query().map(str::to_owned);
    if req.method() == Method::POST && path == START_PATH {
        return start_browser(&state, req).await;
    }
    if req.method() != Method::GET {
        return page(
            StatusCode::METHOD_NOT_ALLOWED,
            "Not allowed",
            "<p>Use the link from your terminal.</p>",
        );
    }
    match path.as_str() {
        "/login/device" => approval_page(&state, query.as_deref()),
        // An old or forwarded link straight to Google: show the approval page first, so nobody
        // signs in for a code they never saw next to who asked for it.
        START_PATH => match query_param(query.as_deref(), "code") {
            Some(c) => redirect(&format!("/login/device?code={}", enc(&c))),
            None => redirect("/login/device"),
        },
        DASHBOARD_START_PATH => start_dashboard(&state, &peer(&req)).await,
        CALLBACK_PATH => {
            let ua = user_agent_of(&req);
            callback(
                &state,
                query.as_deref(),
                &peer(&req),
                req.headers(),
                ua.as_deref(),
            )
            .await
        }
        _ => page(
            StatusCode::NOT_FOUND,
            "Not found",
            "<p>There is nothing here.</p>",
        ),
    }
}

fn find_pending(state: &State, user_code: &str, now: i64) -> Option<(String, Device)> {
    let code = crate::auth::normalize_setup_code(user_code);
    let hash = state
        .oidc
        .by_user_code
        .lock()
        .expect("lock")
        .get(&code)
        .cloned()?;
    let d = state
        .oidc
        .devices
        .lock()
        .expect("lock")
        .get(&hash)
        .cloned()?;
    (d.expires_at > now && matches!(d.status, DeviceStatus::Pending)).then_some((hash, d))
}

fn approval_page(state: &State, query: Option<&str>) -> Response<ApiBody> {
    let now = state.now();
    state.oidc.prune(now);
    let host = html_escape(&state.cfg.host);
    let Some(code) = query_param(query, "code").filter(|c| !c.is_empty()) else {
        return page(
            StatusCode::OK,
            "Sign in to Crabploy",
            &format!(
                "<h1>Sign in to {host}</h1><p>Type the code your terminal shows.</p>\
                 <form method=\"get\" action=\"/login/device\"><input name=\"code\" autocomplete=\"off\" \
                 autocapitalize=\"characters\" placeholder=\"XXXXX-XXXXX\" aria-label=\"Code\" required>\
                 <button type=\"submit\">Continue</button></form>"
            ),
        );
    };
    let Some((_, d)) = find_pending(state, &code, now) else {
        return page(
            StatusCode::NOT_FOUND,
            "Code not found",
            "<h1>That code is not valid</h1><p>It may have expired (codes last 10 minutes) or been used. Run <code>crabploy login</code> again.</p>",
        );
    };
    let code = html_escape(&d.user_code);
    // Who asked, as the server saw it: the address and program are facts, the name is whatever
    // the requester typed, so it is shown as such.
    let ago = (now - (d.expires_at - PENDING_SECS)).max(0);
    let mut from = format!(
        "<p class=\"muted\">Started {} from <strong>{}</strong>{}.</p>",
        if ago < 60 {
            "just now".to_owned()
        } else {
            format!("{} minutes ago", ago / 60)
        },
        html_escape(d.ip.0.as_deref().unwrap_or("an unknown address")),
        d.user_agent
            .as_deref()
            .map(|u| format!(" ({})", html_escape(u)))
            .unwrap_or_default(),
    );
    if let Some(l) = d.label.as_deref() {
        from.push_str(&format!(
            "<p class=\"muted\">Device name it gave: {}</p>",
            html_escape(l)
        ));
    }
    let token = random_hex(16);
    let secure = if public_base(state).starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    let cookie = format!(
        "{APPROVAL_COOKIE}={token}; Path={START_PATH}; Max-Age={PENDING_SECS}; HttpOnly; SameSite=Strict{secure}"
    );
    let mut resp = page_for(
        StatusCode::OK,
        "Sign in to Crabploy",
        &format!(
            "<h1>Sign in to {host}</h1>\
             <p>Check that this code matches the one in your terminal:</p>\
             <p class=\"code\">{code}</p>{from}\
             <p class=\"muted\">If you did not just run <code>crabploy login</code> yourself, close this page: \
             someone else would get your account.</p>\
             <form method=\"post\" action=\"{START_PATH}\">\
             <input type=\"hidden\" name=\"code\" value=\"{code}\">\
             <input type=\"hidden\" name=\"t\" value=\"{token}\">\
             <button type=\"submit\">Continue with Google</button></form>"
        ),
        provider_origin(state).as_deref(),
    );
    resp.headers_mut().insert(
        hyper::header::SET_COOKIE,
        hyper::header::HeaderValue::from_str(&cookie).expect("ascii cookie"),
    );
    resp
}

/// The scheme and host of the configured issuer: the approval form may hand over to it (browsers
/// apply the page's `form-action` to the redirect that follows the form).
fn provider_origin(state: &State) -> Option<String> {
    let issuer = state.store.oidc_get().ok().flatten()?.issuer;
    let u = url::Url::parse(&issuer).ok()?;
    Some(u.origin().ascii_serialization())
}

fn redirect(to: &str) -> Response<ApiBody> {
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(LOCATION, to)
        .header(CACHE_CONTROL, "no-store")
        .body(Full::new(Bytes::new()).boxed())
        .expect("response")
}

/// The approval form's code, if its token matches the cookie the approval page set.
async fn approved_code(req: Request<Incoming>) -> Option<String> {
    let cookie = req
        .headers()
        .get_all(hyper::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| {
            kv.trim()
                .strip_prefix(&format!("{APPROVAL_COOKIE}="))
                .map(str::to_owned)
        })?;
    let body = http_body_util::Limited::new(req.into_body(), 4096)
        .collect()
        .await
        .ok()?
        .to_bytes();
    let form = std::str::from_utf8(&body).ok()?;
    let token = query_param(Some(form), "t")?;
    (!cookie.is_empty() && constant_eq(cookie.as_bytes(), token.as_bytes()))
        .then(|| query_param(Some(form), "code"))
        .flatten()
}

async fn start_browser(state: &State, req: Request<Incoming>) -> Response<ApiBody> {
    let now = state.now();
    let Some(code) = approved_code(req).await else {
        return page(
            StatusCode::FORBIDDEN,
            "Start again",
            "<h1>Start from the approval page</h1><p>Open the link your terminal shows, check the code, then press Continue with Google.</p>",
        );
    };
    let Some((hash, _)) = find_pending(state, &code, now) else {
        return page(
            StatusCode::NOT_FOUND,
            "Code not found",
            "<h1>That code is not valid</h1><p>Run <code>crabploy login</code> again.</p>",
        );
    };
    let settings = match state.store.oidc_get() {
        Ok(Some(s)) => s,
        Ok(None) => {
            return page(
                StatusCode::NOT_FOUND,
                "Not set up",
                "<h1>Google sign-in is not set up</h1><p>Ask the Owner to run <code>sudo crabployd auth google set</code> on the server.</p>",
            )
        }
        Err(e) => return failure_page(&e.to_string()),
    };
    redirect_to_provider(state, &settings, SignInFor::Device(hash), now)
        .await
        .unwrap_or_else(|r| r)
}

/// Remember a pending sign-in and send the browser to the provider (code flow with PKCE and a
/// nonce). `Err` is a page to show instead.
async fn redirect_to_provider(
    state: &State,
    settings: &OidcSettings,
    for_: SignInFor,
    now: i64,
) -> Result<Response<ApiBody>, Response<ApiBody>> {
    let provider = match state.oidc.provider(settings, now).await {
        Ok(p) => p,
        Err(e) => return Err(failure_page(&e)),
    };
    let st = random_hex(32);
    let nonce = random_hex(32);
    let verifier = b64url_encode(&random_bytes(32));
    {
        let mut b = state.oidc.browser.lock().expect("lock");
        b.retain(|_, p| p.expires_at > now);
        if b.len() >= MAX_PENDING {
            // full: the oldest unfinished browser step gives way
            if let Some(oldest) = b
                .iter()
                .min_by_key(|(_, v)| v.expires_at)
                .map(|(k, _)| k.clone())
            {
                b.remove(&oldest);
            }
        }
        b.insert(
            st.clone(),
            BrowserSignIn {
                for_,
                nonce: nonce.clone(),
                verifier: verifier.clone(),
                expires_at: now + PENDING_SECS,
            },
        );
    }
    let sep = if provider.authorization_endpoint.contains('?') {
        '&'
    } else {
        '?'
    };
    let url = format!(
        "{}{sep}response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&nonce={}&code_challenge={}&code_challenge_method=S256&prompt=select_account",
        provider.authorization_endpoint,
        enc(&settings.client_id),
        enc(&redirect_uri(state)),
        enc("openid email profile"),
        st,
        nonce,
        pkce_challenge(&verifier),
    );
    Ok(Response::builder()
        .status(StatusCode::FOUND)
        .header(LOCATION, url)
        .header(CACHE_CONTROL, "no-store")
        .body(Full::new(Bytes::new()).boxed())
        .expect("response"))
}

/// The cookie that ties a dashboard sign-in to the browser that started it. `SameSite=Lax`: it
/// must come back on the provider's top-level redirect to the callback.
const BINDING_COOKIE: &str = "crabploy_oidc";
/// The dashboard's own Google sign-in start (ADR 0035).
pub const DASHBOARD_START_PATH: &str = "/auth/oidc/google/dashboard";

fn binding_cookie(value: &str, max_age: i64, secure: bool) -> String {
    format!(
        "{BINDING_COOKIE}={value}; Path=/auth/oidc/; HttpOnly; SameSite=Lax; Max-Age={max_age}{}",
        if secure { "; Secure" } else { "" }
    )
}

fn cookie_value(headers: &hyper::HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(hyper::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| {
            let (k, v) = kv.trim().split_once('=')?;
            (k == name && !v.is_empty()).then(|| v.to_owned())
        })
}

/// Back to the dashboard: `/` when signed in, or the sign-in screen with a fixed reason code
/// (never provider text, so nobody can put words on the page through a crafted link).
fn back_to_dashboard(location: &str, cookies: &[String]) -> Response<ApiBody> {
    let mut b = Response::builder()
        .status(StatusCode::FOUND)
        .header(LOCATION, location)
        .header(CACHE_CONTROL, "no-store");
    for c in cookies {
        b = b.header(hyper::header::SET_COOKIE, c);
    }
    b.body(Full::new(Bytes::new()).boxed()).expect("response")
}

/// How many dashboard sign-ins one address may start per window: anyone can start one, and each
/// holds a slot of the pending list for 10 minutes.
const MAX_DASHBOARD_STARTS_IP: u32 = 30;

/// `GET /auth/oidc/google/dashboard`: the dashboard's "Continue with Google".
async fn start_dashboard(state: &State, ip: &PeerIp) -> Response<ApiBody> {
    let now = state.now();
    if !state.cfg.ui {
        return page(
            StatusCode::NOT_FOUND,
            "Not found",
            "<p>There is nothing here.</p>",
        );
    }
    let ip_key = format!("oidc-start:{}", ip.0.as_deref().unwrap_or("?"));
    if state
        .accounts
        .blocked(&ip_key, MAX_DASHBOARD_STARTS_IP, WINDOW_SECS, now)
    {
        return back_to_dashboard("/?google=busy", &[]);
    }
    state.accounts.fail(&ip_key, WINDOW_SECS, now);
    let settings = match state.store.oidc_get() {
        Ok(Some(s)) => s,
        Ok(None) => return back_to_dashboard("/?google=off", &[]),
        Err(e) => return failure_page(&e.to_string()),
    };
    let binding = random_hex(32);
    match redirect_to_provider(
        state,
        &settings,
        SignInFor::Dashboard {
            binding: binding.clone(),
        },
        now,
    )
    .await
    {
        Ok(mut r) => {
            r.headers_mut().append(
                hyper::header::SET_COOKIE,
                binding_cookie(&binding, PENDING_SECS, state.cfg.tls)
                    .parse()
                    .expect("cookie header"),
            );
            r
        }
        Err(page) => page,
    }
}

fn random_bytes(n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("os randomness");
    b
}

/// Mark the CLI's pending sign-in with the outcome.
fn settle(state: &State, device_hash: &str, status: DeviceStatus) {
    if let Some(d) = state
        .oidc
        .devices
        .lock()
        .expect("lock")
        .get_mut(device_hash)
    {
        if matches!(d.status, DeviceStatus::Pending) {
            d.status = status;
        }
    }
}

async fn callback(
    state: &State,
    query: Option<&str>,
    ip: &PeerIp,
    headers: &hyper::HeaderMap,
    user_agent: Option<&str>,
) -> Response<ApiBody> {
    let now = state.now();
    let ip_key = format!("oidc-cb:{}", ip.0.as_deref().unwrap_or("?"));
    if state
        .accounts
        .blocked(&ip_key, MAX_CALLBACK_FAILS_IP, WINDOW_SECS, now)
    {
        return page(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many attempts",
            "<h1>Too many failed sign-ins</h1><p>Wait 15 minutes and try again.</p>",
        );
    }
    let fail = |msg: &str| {
        state.accounts.fail(&ip_key, WINDOW_SECS, now);
        crate::accounts::record(state, None, ip, "login.google", "", "failed", msg);
    };
    // single use: the pending sign-in is taken out whatever happens next
    let pending = query_param(query, "state")
        .and_then(|st| state.oidc.browser.lock().expect("lock").remove(&st));
    let Some(p) = pending.filter(|p| p.expires_at > now) else {
        fail("unknown or expired state");
        if cookie_value(headers, BINDING_COOKIE).is_some() {
            return back_to_dashboard("/?google=expired", &[binding_cookie("", 0, state.cfg.tls)]);
        }
        return page(
            StatusCode::BAD_REQUEST,
            "Sign-in expired",
            "<h1>This sign-in expired</h1><p>Run <code>crabploy login</code> again.</p>",
        );
    };
    let device_hash = match &p.for_ {
        SignInFor::Device(h) => h.clone(),
        SignInFor::Dashboard { binding } => {
            let binding = binding.clone();
            return dashboard_callback(
                state, query, ip, headers, user_agent, &p, &binding, &ip_key,
            )
            .await;
        }
    };
    if let Some(e) = query_param(query, "error") {
        let msg = if e == "access_denied" {
            "you cancelled the sign-in at Google".to_string()
        } else {
            format!(
                "Google refused the sign-in ({})",
                e.chars().take(60).collect::<String>()
            )
        };
        fail(&msg);
        settle(state, &device_hash, DeviceStatus::Denied(msg.clone()));
        return page(
            StatusCode::OK,
            "Sign-in cancelled",
            &format!("<h1>Not signed in</h1><p>{}.</p>", html_escape(&msg)),
        );
    }
    let Some(code_) = query_param(query, "code").filter(|c| !c.is_empty()) else {
        fail("no code in the callback");
        return failure_page("the provider sent no code");
    };
    let settings = match state.store.oidc_get() {
        Ok(Some(s)) => s,
        Ok(None) => return failure_page("Google sign-in was turned off during the sign-in"),
        Err(e) => return failure_page(&e.to_string()),
    };
    let claims = match exchange_and_verify(state, &settings, &code_, &p, now).await {
        Ok(c) => c,
        Err(e) => {
            fail(&e);
            settle(
                state,
                &device_hash,
                DeviceStatus::Denied(format!("Google sign-in failed: {e}")),
            );
            return failure_page(&e);
        }
    };
    // find the account: by subject id, else an invitation by verified email
    let (user, linked) = match find_account(state, &claims) {
        Ok(found) => found,
        Err(e) => {
            fail(&format!("{}: {e}", claims.email));
            settle(state, &device_hash, DeviceStatus::Denied(e.clone()));
            return page(
                StatusCode::FORBIDDEN,
                "No access",
                &format!("<h1>No access</h1><p>{}</p>", html_escape(&e)),
            );
        }
    };
    let device = state
        .oidc
        .devices
        .lock()
        .expect("lock")
        .get(&device_hash)
        .cloned();
    let Some(device) = device.filter(|d| matches!(d.status, DeviceStatus::Pending)) else {
        return failure_page("the terminal's sign-in expired: run `crabploy login` again");
    };
    match crate::accounts::google_session(
        state,
        &user,
        device.label.as_deref(),
        &device.ip,
        device.user_agent.as_deref(),
        linked,
    ) {
        Ok(resp) => {
            state.accounts.clear(&ip_key);
            settle(state, &device_hash, DeviceStatus::Approved(Box::new(resp)));
            page(
                StatusCode::OK,
                "Signed in",
                &format!(
                    "<h1>You're signed in</h1><p>Signed in as <strong>{}</strong> ({}). Go back to your terminal; you can close this page.</p>",
                    html_escape(&user.username),
                    user.role.as_str()
                ),
            )
        }
        Err(e) => failure_page(&e.message),
    }
}

/// The end of a dashboard sign-in: the cookie session and back to the dashboard, or back to its
/// sign-in screen with a reason code.
#[allow(clippy::too_many_arguments)]
async fn dashboard_callback(
    state: &State,
    query: Option<&str>,
    ip: &PeerIp,
    headers: &hyper::HeaderMap,
    user_agent: Option<&str>,
    p: &BrowserSignIn,
    binding: &str,
    ip_key: &str,
) -> Response<ApiBody> {
    let now = state.now();
    let clear = binding_cookie("", 0, state.cfg.tls);
    let fail = |msg: &str| {
        state.accounts.fail(ip_key, WINDOW_SECS, now);
        crate::accounts::record(state, None, ip, "login.google", "", "failed", msg);
    };
    let back = |reason: &str| {
        back_to_dashboard(&format!("/?google={reason}"), std::slice::from_ref(&clear))
    };
    // The browser that comes back must be the one that started: otherwise a callback link made
    // with someone else's Google account could sign this browser in as them.
    let came_back_with = cookie_value(headers, BINDING_COOKIE).unwrap_or_default();
    if !constant_eq(came_back_with.as_bytes(), binding.as_bytes()) {
        fail("the sign-in came back to a different browser");
        return back("failed");
    }
    if let Some(e) = query_param(query, "error") {
        let cancelled = e == "access_denied";
        fail(if cancelled {
            "you cancelled the sign-in at Google"
        } else {
            "Google refused the sign-in"
        });
        return back(if cancelled { "cancelled" } else { "failed" });
    }
    let Some(code_) = query_param(query, "code").filter(|c| !c.is_empty()) else {
        fail("no code in the callback");
        return back("failed");
    };
    let settings = match state.store.oidc_get() {
        Ok(Some(s)) => s,
        _ => return back("off"),
    };
    let claims = match exchange_and_verify(state, &settings, &code_, p, now).await {
        Ok(c) => c,
        Err(e) => {
            fail(&e);
            return back("failed");
        }
    };
    let (user, linked) = match find_account(state, &claims) {
        Ok(found) => found,
        Err(e) => {
            fail(&format!("{}: {e}", claims.email));
            return back("no-access");
        }
    };
    match crate::accounts::google_session(state, &user, Some("browser"), ip, user_agent, linked) {
        Ok(resp) => {
            state.accounts.clear(ip_key);
            back_to_dashboard(
                "/",
                &[crate::ui::session_cookie(&resp.token, state.cfg.tls), clear],
            )
        }
        Err(e) => {
            fail(&e.message);
            back("failed")
        }
    }
}

async fn exchange_and_verify(
    state: &State,
    s: &OidcSettings,
    code_: &str,
    p: &BrowserSignIn,
    now: i64,
) -> Result<Claims, String> {
    let provider = state.oidc.provider(s, now).await?;
    let form = format!(
        "grant_type=authorization_code&code={}&redirect_uri={}&client_id={}&client_secret={}&code_verifier={}",
        enc(code_),
        enc(&redirect_uri(state)),
        enc(&s.client_id),
        enc(&s.client_secret),
        enc(&p.verifier),
    );
    let tok = state
        .oidc
        .fetch_json(Method::POST, &provider.token_endpoint, Some(form))
        .await?;
    let id_token = tok
        .get("id_token")
        .and_then(|v| v.as_str())
        .ok_or("the provider sent no ID token")?
        .to_owned();
    let issuers = accepted_issuers(&s.issuer);
    let want = Expect {
        issuers: &issuers,
        client_id: &s.client_id,
        nonce: &p.nonce,
        now,
    };
    match verify_id_token(&id_token, &provider.keys, &want) {
        Ok(c) => Ok(c),
        Err(VerifyError::UnknownKey(_)) => {
            // the provider rotated its keys: fetch them again (rate limited) and retry once
            match state.oidc.refresh_keys(now).await? {
                Some(fresh) => {
                    verify_id_token(&id_token, &fresh.keys, &want).map_err(|e| e.to_string())
                }
                None => Err("the ID token is signed with an unknown key".into()),
            }
        }
        Err(e) => Err(e.to_string()),
    }
}

/// The account for these claims: linked by subject id, or invited by email (then linked now).
fn find_account(state: &State, c: &Claims) -> Result<(UserRow, bool), String> {
    let store_err = |e: crate::store::StoreError| e.to_string();
    if let Some(u) = state.store.get_user_by_sub(&c.sub).map_err(store_err)? {
        return Ok((u, false));
    }
    let not_invited = format!(
        "{} is not invited to this server. Ask the Owner or an Admin to run `crabploy user add {}`.",
        c.email, c.email
    );
    let Some(u) = state.store.get_user_by_email(&c.email).map_err(store_err)? else {
        return Err(not_invited);
    };
    if u.oidc_sub.is_some() {
        // the email is taken by an account linked to another Google identity
        return Err(format!(
            "the account for {} is linked to a different Google account",
            c.email
        ));
    }
    if !state
        .store
        .link_sub(&u.username, &c.sub)
        .map_err(store_err)?
    {
        return Err(not_invited);
    }
    let u = state
        .store
        .get_user(&u.username)
        .map_err(store_err)?
        .ok_or(not_invited)?;
    Ok((u, true))
}

// ---------------------------------------------------------------------------------------------
// Pages: tiny, server-rendered, in the Crabploy look
// ---------------------------------------------------------------------------------------------

pub fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn failure_page(msg: &str) -> Response<ApiBody> {
    page(
        StatusCode::BAD_GATEWAY,
        "Sign-in failed",
        &format!(
            "<h1>Sign-in failed</h1><p>{}</p><p class=\"muted\">Run <code>crabploy login</code> again, or log in with a password.</p>",
            html_escape(msg)
        ),
    )
}

const CRAB_SVG: &str = "<svg width=\"26\" height=\"16\" viewBox=\"0 0 13 8\" aria-hidden=\"true\" shape-rendering=\"crispEdges\" style=\"color:var(--accent)\"><path fill=\"currentColor\" d=\"M2 0h1v1h-1zM10 0h1v1h-1zM1 1h1v1h-1zM11 1h1v1h-1zM0 2h2v1h-2zM4 2h1v1h-1zM8 2h1v1h-1zM11 2h2v1h-2zM0 3h1v1h-1zM3 3h7v1h-7zM12 3h1v1h-1zM2 4h9v1h-9zM1 5h11v1h-11zM2 6h1v1h-1zM4 6h1v1h-1zM8 6h1v1h-1zM10 6h1v1h-1zM1 7h1v1h-1zM3 7h1v1h-1zM9 7h1v1h-1zM11 7h1v1h-1z\"/></svg>";

fn page(status: StatusCode, title: &str, body: &str) -> Response<ApiBody> {
    page_for(status, title, body, None)
}

/// A page whose forms may also go to `form_origin` (the approval page's form ends at the
/// provider).
pub(crate) fn page_for(
    status: StatusCode,
    title: &str,
    body: &str,
    form_origin: Option<&str>,
) -> Response<ApiBody> {
    let csp = format!(
        "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data:; form-action 'self'{}; frame-ancestors 'none'; base-uri 'none'",
        form_origin.map(|o| format!(" {o}")).unwrap_or_default()
    );
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><meta name=\"robots\" content=\"noindex\">\
<title>{} · Crabploy</title><style>\
:root{{color-scheme:light dark;--bg:#fbf5ee;--fg:#221c18;--muted:#6f655d;--line:#e8ddd1;--accent:#c2412d}}\
@media (prefers-color-scheme:dark){{:root{{--bg:#171311;--fg:#f3ece6;--muted:#a3988f;--line:#2e2723;--accent:#e2644d}}}}\
*{{box-sizing:border-box}}body{{margin:0;background:var(--bg);color:var(--fg);font:16px/1.5 'Rethink Sans',ui-sans-serif,system-ui,-apple-system,sans-serif}}\
main{{max-width:28rem;margin:0 auto;padding:48px 24px}}header{{display:flex;align-items:center;gap:8px;margin-bottom:32px;font-weight:600}}\
h1{{font-size:24px;line-height:1.25;margin:0 0 12px}}p{{margin:0 0 16px}}.muted{{color:var(--muted);font-size:14px}}\
code{{font-family:'Fragment Mono',ui-monospace,monospace;font-size:14px}}\
.code{{font-family:'Fragment Mono',ui-monospace,monospace;font-size:28px;letter-spacing:.08em;padding:16px 0;border-top:1px solid var(--line);border-bottom:1px solid var(--line);text-align:center}}\
.button,button{{display:block;width:100%;min-height:44px;margin-top:24px;padding:12px 16px;border:0;border-radius:10px;background:var(--fg);color:var(--bg);font:inherit;font-weight:600;text-align:center;text-decoration:none;cursor:pointer}}\
.button:focus-visible,button:focus-visible,input:focus-visible{{outline:2px solid var(--accent);outline-offset:2px}}\
input{{width:100%;min-height:44px;padding:8px 12px;border:1px solid var(--line);border-radius:10px;background:transparent;color:inherit;font:20px 'Fragment Mono',ui-monospace,monospace;text-transform:uppercase}}\
</style></head><body><main><header>{CRAB_SVG}<span>crabploy</span></header>{}</main></body></html>",
        html_escape(title),
        body
    );
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "text/html; charset=utf-8")
        .header(CACHE_CONTROL, "no-store")
        .header("x-frame-options", "DENY")
        .header("referrer-policy", "no-referrer")
        .header("content-security-policy", csp)
        .body(Full::new(Bytes::from(html)).boxed())
        .expect("response")
}

/// The pending sign-in to drop when the table is full: the oldest one of the address that has
/// the most.
fn oldest_of_busiest_address(devices: &HashMap<String, Device>) -> Option<String> {
    let mut per_ip: HashMap<&str, usize> = HashMap::new();
    for d in devices.values() {
        *per_ip.entry(d.ip.0.as_deref().unwrap_or("?")).or_default() += 1;
    }
    let (busiest, _) = per_ip.into_iter().max_by_key(|(_, n)| *n)?;
    devices
        .iter()
        .filter(|(_, d)| d.ip.0.as_deref().unwrap_or("?") == busiest)
        .min_by_key(|(_, d)| d.expires_at)
        .map(|(k, _)| k.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// When the pending table is full, the flooding address loses its oldest entry; a lone
    /// sign-in from elsewhere is never the one dropped.
    #[test]
    fn a_full_table_drops_the_oldest_sign_in_of_the_busiest_address() {
        let device = |ip: &str, expires_at: i64| Device {
            user_code: String::new(),
            label: None,
            ip: PeerIp(Some(ip.into())),
            user_agent: None,
            expires_at,
            status: DeviceStatus::Pending,
        };
        let mut m = HashMap::new();
        m.insert("lone".to_owned(), device("198.51.100.7", 10));
        for i in 0..5 {
            m.insert(format!("flood-{i}"), device("203.0.113.9", 100 + i));
        }
        assert_eq!(oldest_of_busiest_address(&m).as_deref(), Some("flood-0"));
    }

    #[test]
    fn base64url_round_trips_without_padding() {
        for data in [&b""[..], b"f", b"fo", b"foo", b"\xff\xfe\xfd\xfc"] {
            let e = b64url_encode(data);
            assert!(
                !e.contains('=') && !e.contains('+') && !e.contains('/'),
                "{e}"
            );
            assert_eq!(b64url_decode(&e).unwrap(), data);
        }
    }

    #[test]
    fn pkce_challenge_matches_the_rfc_7636_example() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn issuers_need_https_except_on_this_machine() {
        assert!(issuer_allowed("https://accounts.google.com").is_ok());
        assert!(issuer_allowed("http://127.0.0.1:8080").is_ok());
        assert!(issuer_allowed("http://evil.example.com").is_err());
        assert!(issuer_allowed("not a url").is_err());
        assert_eq!(
            accepted_issuers("https://accounts.google.com/"),
            vec![
                "https://accounts.google.com".to_string(),
                "accounts.google.com".into()
            ]
        );
    }

    #[test]
    fn html_is_escaped() {
        assert_eq!(
            html_escape("<a href=\"x\">'&'</a>"),
            "&lt;a href=&quot;x&quot;&gt;&#39;&amp;&#39;&lt;/a&gt;"
        );
    }
}
