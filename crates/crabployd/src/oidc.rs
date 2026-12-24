//! Sign in with Google (OpenID Connect, ADR 0032) and GitHub (OAuth 2.0, ADR 0039), each with
//! a client the Owner brings, in `server.env`.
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
//! is used once, to match an invitation. GitHub has no ID token: the daemon reads the person's
//! id and their primary email, which GitHub must have verified, with the user token, once.
//! Provider tokens are never stored or logged.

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
use crate::api::{error, json, read_json, ApiBody};
use crate::state::State;
use crate::store::{OidcSettings, UserRow};
use crate::util::random_hex;

/// Google's issuer (`google_issuer` in server.toml changes it, for tests).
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
/// The cookie that proves "Continue with ..." was pressed on the approval page itself.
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
// The providers: which are on, and Google's discovery and keys (fetched over HTTPS, cached)
// ---------------------------------------------------------------------------------------------

/// A sign-in provider. Both are a client ID and secret the Owner brings (ADR 0039), in
/// `server.env`. Google is OpenID Connect (an ID token, verified here); GitHub is OAuth 2.0 (the
/// verified primary email, read once from its API with the user's token).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Google,
    Github,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::Google, Kind::Github];

    /// The word in paths, the audit log and the API: `google`, `github`.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Google => "google",
            Kind::Github => "github",
        }
    }

    /// The name people read: `Google`, `GitHub`.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Google => "Google",
            Kind::Github => "GitHub",
        }
    }

    pub fn from_name(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == s)
    }

    /// Where the provider sends the browser back. Register `https://<server>` + this.
    pub fn callback_path(self) -> &'static str {
        match self {
            Kind::Google => CALLBACK_PATH,
            Kind::Github => GITHUB_CALLBACK_PATH,
        }
    }

    fn start_path(self) -> String {
        format!("/auth/oidc/{}/start", self.name())
    }
}

/// The path GitHub sends the browser back to. Register `https://<server>` + this as the OAuth
/// app's "Authorization callback URL".
pub const GITHUB_CALLBACK_PATH: &str = "/auth/oidc/github/callback";

/// Google's settings now: from `server.env`, or, on a server not moved yet, from the database
/// (`crabployd auth google set` before ADR 0039).
pub fn google(state: &State) -> Option<OidcSettings> {
    let (s, generation) = state.signin.current();
    if let Some(c) = &s.google {
        return Some(OidcSettings {
            provider: "google".into(),
            issuer: state.cfg.google_issuer.trim_end_matches('/').to_owned(),
            client_id: c.id.clone(),
            client_secret: c.secret.clone(),
            updated_at: generation as i64,
        });
    }
    state.store.oidc_get().ok().flatten()
}

/// GitHub's OAuth app, from `server.env`.
pub fn github(state: &State) -> Option<crate::server_env::Client> {
    state.signin.current().0.github.clone()
}

/// The providers people can sign in with on this server now.
pub fn configured(state: &State) -> Vec<Kind> {
    let mut on = Vec::new();
    if google(state).is_some() {
        on.push(Kind::Google);
    }
    if github(state).is_some() {
        on.push(Kind::Github);
    }
    on
}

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
    /// The provider the CLI asked for (`--google`, `--github`); `None` offers every one on.
    provider: Option<Kind>,
}

/// Who a browser sign-in is for: a terminal waiting on `crabploy login`, or the web dashboard
/// (ADR 0035), which gets its cookie session straight from the callback.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SignInFor {
    /// `binding` is also in a short-lived cookie set when the approval page's form was sent, so
    /// only the browser that saw the code and pressed Continue can finish the sign-in.
    Device { hash: String, binding: String },
    /// `binding` is also in a short-lived cookie set when the sign-in started, so a callback link
    /// made by someone else cannot sign this browser in to their account.
    Dashboard { binding: String },
}

#[derive(Debug, Clone)]
struct BrowserSignIn {
    kind: Kind,
    for_: SignInFor,
    nonce: String,
    verifier: String,
    expires_at: i64,
}

/// Who the provider says signed in: its stable id for the person, and their verified email.
#[derive(Debug, Clone)]
struct Who {
    id: String,
    email: String,
}

/// Per-daemon sign-in state: pending sign-ins (in memory: a restart only cancels sign-ins in
/// progress) and Google's provider cache.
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

    /// A JSON call to a provider. `bearer` is the person's token (GitHub's API), sent once and
    /// never logged.
    async fn fetch_json(
        &self,
        method: Method,
        url: &str,
        form: Option<String>,
        bearer: Option<&str>,
    ) -> Result<Value, String> {
        let mut b = Request::builder()
            .method(method)
            .uri(url)
            .header("accept", "application/json")
            .header(
                "user-agent",
                concat!("crabployd/", env!("CARGO_PKG_VERSION")),
            );
        if let Some(t) = bearer {
            b = b
                .header(hyper::header::AUTHORIZATION, format!("Bearer {t}"))
                .header("x-github-api-version", "2022-11-28");
        }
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
        let keys = parse_jwks(
            &self
                .fetch_json(Method::GET, &p.jwks_uri, None, None)
                .await?,
        );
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
        p.keys = parse_jwks(
            &self
                .fetch_json(Method::GET, &p.jwks_uri, None, None)
                .await?,
        );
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

/// The server's own public URL (the API hostname), the base of the callback URLs.
pub fn public_base(state: &State) -> String {
    state.url_for(&state.cfg.host)
}

pub(crate) fn redirect_uri(state: &State, kind: Kind) -> String {
    format!("{}{}", public_base(state), kind.callback_path())
}

/// The server's public URL for a server config, as `crabployd auth set` prints it (the same
/// rule as [`State::url_for`]).
pub fn base_for(cfg: &crate::config::Config) -> String {
    if cfg.tls {
        match cfg.https_listen.port() {
            443 => format!("https://{}", cfg.host),
            p => format!("https://{}:{p}", cfg.host),
        }
    } else {
        match cfg.http_listen.port() {
            80 => format!("http://{}", cfg.host),
            p => format!("http://{}:{p}", cfg.host),
        }
    }
}

/// Google's redirect URI for a server config.
pub fn redirect_uri_for(cfg: &crate::config::Config) -> String {
    format!("{}{CALLBACK_PATH}", base_for(cfg))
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

fn not_configured(kind: Option<Kind>) -> ErrorBody {
    let what = kind.map(Kind::label).unwrap_or("Google or GitHub");
    ErrorBody::new(code::NOT_FOUND, format!("{what} sign-in is not set up on this server"))
        .hint("Log in with your email and password, or ask the Owner to set it up on the server: `sudo crabployd auth set`.")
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

/// `POST /v1/login/device` (no token): start a browser sign-in for a CLI.
pub async fn device_start(state: Arc<State>, req: Request<Incoming>) -> Response<ApiBody> {
    let ip = peer(&req);
    let ua = user_agent_of(&req);
    let body: DeviceStart = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let wanted = match body.provider.as_deref() {
        None => None,
        Some(name) => match Kind::from_name(name) {
            Some(k) => Some(k),
            None => {
                return error(
                    StatusCode::BAD_REQUEST,
                    ErrorBody::new(
                        code::BAD_REQUEST,
                        format!("unknown provider {name:?}: use google or github"),
                    ),
                )
            }
        },
    };
    let on = configured(&state);
    let usable = match wanted {
        Some(k) => on.contains(&k),
        None => !on.is_empty(),
    };
    if !usable {
        return error(StatusCode::NOT_FOUND, not_configured(wanted));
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
            provider: wanted,
        },
    );
    state
        .oidc
        .by_user_code
        .lock()
        .expect("lock")
        .insert(user_code.clone(), hash);
    let offered: Vec<Kind> = match wanted {
        Some(k) => vec![k],
        None => on,
    };
    json(
        StatusCode::OK,
        &DeviceStarted {
            ok: true,
            provider: offered
                .iter()
                .map(|k| k.name())
                .collect::<Vec<_>>()
                .join(","),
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
    if path == "/login/device" {
        if req.method() != Method::GET {
            return not_allowed();
        }
        return approval_page(&state, query.as_deref());
    }
    // /auth/oidc/<provider>/<step>
    let mut parts = path
        .strip_prefix("/auth/oidc/")
        .unwrap_or("")
        .splitn(2, '/');
    let (Some(kind), Some(step)) = (parts.next().and_then(Kind::from_name), parts.next()) else {
        return page(
            StatusCode::NOT_FOUND,
            "Not found",
            "<p>There is nothing here.</p>",
        );
    };
    match (req.method().clone(), step) {
        (Method::POST, "start") => start_browser(&state, kind, req).await,
        // An old or forwarded link straight to the provider: show the approval page first, so
        // nobody signs in for a code they never saw next to who asked for it.
        (Method::GET, "start") => match query_param(query.as_deref(), "code") {
            Some(c) => redirect(&format!("/login/device?code={}", enc(&c))),
            None => redirect("/login/device"),
        },
        (Method::GET, "dashboard") => start_dashboard(&state, kind, &peer(&req)).await,
        (Method::GET, "callback") => {
            let ua = user_agent_of(&req);
            callback(
                &state,
                kind,
                query.as_deref(),
                &peer(&req),
                req.headers(),
                ua.as_deref(),
            )
            .await
        }
        (Method::GET, _) => page(
            StatusCode::NOT_FOUND,
            "Not found",
            "<p>There is nothing here.</p>",
        ),
        _ => not_allowed(),
    }
}

fn not_allowed() -> Response<ApiBody> {
    page(
        StatusCode::METHOD_NOT_ALLOWED,
        "Not allowed",
        "<p>Use the link from your terminal.</p>",
    )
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
            &format!(
                "<h1>That code is not valid</h1><p>It may have expired (codes last 10 minutes) or been used. Start again in your terminal:</p>{}",
                crate::pages::command("crabploy login")
            ),
        );
    };
    let on = configured(state);
    let offered: Vec<Kind> = match d.provider {
        Some(k) => on.into_iter().filter(|o| *o == k).collect(),
        None => on,
    };
    if offered.is_empty() {
        return page(
            StatusCode::NOT_FOUND,
            "Not set up",
            "<h1>Sign-in with a provider is off</h1><p>The Owner turned it off. Log in with your email and password.</p>",
        );
    }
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
        "{APPROVAL_COOKIE}={token}; Path=/auth/oidc/; Max-Age={PENDING_SECS}; HttpOnly; SameSite=Strict{secure}"
    );
    let buttons: String = offered
        .iter()
        .map(|k| {
            format!(
                "<form method=\"post\" action=\"{}\">\
                 <input type=\"hidden\" name=\"code\" value=\"{code}\">\
                 <input type=\"hidden\" name=\"t\" value=\"{token}\">\
                 <button type=\"submit\" class=\"provider\">{}Continue with {}</button></form>",
                k.start_path(),
                crate::pages::provider_mark(*k),
                k.label()
            )
        })
        .collect();
    let mut resp = page_for(
        StatusCode::OK,
        "Sign in to Crabploy",
        &format!(
            "<h1>Sign in to {host}</h1>\
             <p>Check that this code matches the one in your terminal:</p>\
             <p class=\"code\">{code}</p>{from}\
             <p class=\"muted\">If you did not just run <code>crabploy login</code> yourself, close this page: \
             someone else would get your account.</p><div class=\"actions\">{buttons}</div>"
        ),
        Some(&form_origins(state, &offered)),
    );
    resp.headers_mut().insert(
        hyper::header::SET_COOKIE,
        hyper::header::HeaderValue::from_str(&cookie).expect("ascii cookie"),
    );
    // `start_browser` wants the form's real origin, and a browser that may not send a referrer
    // sends `Origin: null` with a form, even to the same host.
    resp.headers_mut().insert(
        hyper::header::REFERRER_POLICY,
        hyper::header::HeaderValue::from_static("same-origin"),
    );
    resp
}

/// The origins the approval forms hand over to (browsers apply the page's `form-action` to the
/// redirect that follows a form): Google's issuer, GitHub's site.
fn form_origins(state: &State, kinds: &[Kind]) -> String {
    kinds
        .iter()
        .filter_map(|k| {
            let base = match k {
                Kind::Google => google(state)?.issuer,
                Kind::Github => state.cfg.github_url.clone(),
            };
            Some(url::Url::parse(&base).ok()?.origin().ascii_serialization())
        })
        .collect::<Vec<_>>()
        .join(" ")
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

/// What to do when "Continue with ..." was not sent by the approval page.
fn start_again(kind: Kind) -> String {
    format!(
        "<h1>Start from the approval page</h1><p>Open the link your terminal shows, check the code, then press Continue with {}. If that does not help, start again in your terminal:</p>{}",
        kind.label(),
        crate::pages::command("crabploy login")
    )
}

async fn start_browser(state: &State, kind: Kind, req: Request<Incoming>) -> Response<ApiBody> {
    let now = state.now();
    // the approval page's own form only: a page on another host cannot send it
    if crate::ui::foreign_origin(state.cfg.tls, req.headers()) {
        return page(StatusCode::FORBIDDEN, "Start again", &start_again(kind));
    }
    let Some(code) = approved_code(req).await else {
        return page(StatusCode::FORBIDDEN, "Start again", &start_again(kind));
    };
    let Some((hash, d)) = find_pending(state, &code, now) else {
        return page(
            StatusCode::NOT_FOUND,
            "Code not found",
            &format!(
                "<h1>That code is not valid</h1><p>Start again in your terminal:</p>{}",
                crate::pages::command("crabploy login")
            ),
        );
    };
    if d.provider.is_some_and(|k| k != kind) || !configured(state).contains(&kind) {
        return page(
            StatusCode::NOT_FOUND,
            "Not set up",
            &format!("<h1>{} sign-in is not available here</h1><p>Go back to the approval page and use the button it shows.</p>", kind.label()),
        );
    }
    let binding = random_hex(32);
    match redirect_to_provider(
        state,
        kind,
        SignInFor::Device {
            hash,
            binding: binding.clone(),
        },
        now,
    )
    .await
    {
        Ok(mut r) => {
            r.headers_mut().append(
                hyper::header::SET_COOKIE,
                device_binding_cookie(&binding, PENDING_SECS, state.cfg.tls)
                    .parse()
                    .expect("cookie header"),
            );
            r
        }
        Err(page) => page,
    }
}

/// Remember a pending sign-in and send the browser to the provider (code flow with PKCE and
/// `state`; Google also gets a nonce). `Err` is a page to show instead.
async fn redirect_to_provider(
    state: &State,
    kind: Kind,
    for_: SignInFor,
    now: i64,
) -> Result<Response<ApiBody>, Response<ApiBody>> {
    let off = || {
        failure_page(&format!(
            "{} sign-in was turned off on this server",
            kind.label()
        ))
    };
    // where to send the browser, minus the per-sign-in parameters
    let (endpoint, client_id, scope) = match kind {
        Kind::Google => {
            let Some(settings) = google(state) else {
                return Err(off());
            };
            let provider = state
                .oidc
                .provider(&settings, now)
                .await
                .map_err(|e| failure_page(&e))?;
            (
                provider.authorization_endpoint,
                settings.client_id,
                "openid email profile",
            )
        }
        Kind::Github => {
            let Some(app) = github(state) else {
                return Err(off());
            };
            (
                format!(
                    "{}/login/oauth/authorize",
                    state.cfg.github_url.trim_end_matches('/')
                ),
                app.id,
                "user:email",
            )
        }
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
                kind,
                for_,
                nonce: nonce.clone(),
                verifier: verifier.clone(),
                expires_at: now + PENDING_SECS,
            },
        );
    }
    let sep = if endpoint.contains('?') { '&' } else { '?' };
    let mut url = format!(
        "{endpoint}{sep}response_type=code&client_id={}&redirect_uri={}&scope={}&state={st}&code_challenge={}&code_challenge_method=S256&prompt=select_account",
        enc(&client_id),
        enc(&redirect_uri(state, kind)),
        enc(scope),
        pkce_challenge(&verifier),
    );
    match kind {
        Kind::Google => url.push_str(&format!("&nonce={nonce}")),
        // nobody signs up for GitHub on the way to a server they have no account on
        Kind::Github => url.push_str("&allow_signup=false"),
    }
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
/// The dashboard's own Google sign-in start (ADR 0035); GitHub's is `/auth/oidc/github/dashboard`.
pub const DASHBOARD_START_PATH: &str = "/auth/oidc/google/dashboard";

fn binding_cookie(value: &str, max_age: i64, secure: bool) -> String {
    format!(
        "{BINDING_COOKIE}={value}; Path=/auth/oidc/; HttpOnly; SameSite=Lax; Max-Age={max_age}{}",
        if secure { "; Secure" } else { "" }
    )
}

/// The same for a terminal's sign-in (`crabploy login`): set when the approval page's form is
/// sent, checked when the provider sends the browser back.
const DEVICE_BINDING_COOKIE: &str = "crabploy_oidc_device";

fn device_binding_cookie(value: &str, max_age: i64, secure: bool) -> String {
    format!(
        "{DEVICE_BINDING_COOKIE}={value}; Path=/auth/oidc/; HttpOnly; SameSite=Lax; Max-Age={max_age}{}",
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

/// The sign-in screen with a reason, `/?signin=<reason>&provider=<name>`.
fn reason_url(kind: Kind, reason: &str) -> String {
    format!("/?signin={reason}&provider={}", kind.name())
}

/// How many dashboard sign-ins one address may start per window: anyone can start one, and each
/// holds a slot of the pending list for 10 minutes.
const MAX_DASHBOARD_STARTS_IP: u32 = 30;

/// `GET /auth/oidc/<provider>/dashboard`: the dashboard's "Continue with Google/GitHub".
async fn start_dashboard(state: &State, kind: Kind, ip: &PeerIp) -> Response<ApiBody> {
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
        return back_to_dashboard(&reason_url(kind, "busy"), &[]);
    }
    state.accounts.fail(&ip_key, WINDOW_SECS, now);
    if !configured(state).contains(&kind) {
        return back_to_dashboard(&reason_url(kind, "off"), &[]);
    }
    let binding = random_hex(32);
    match redirect_to_provider(
        state,
        kind,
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

fn audit_action(kind: Kind) -> String {
    format!("login.{}", kind.name())
}

async fn callback(
    state: &State,
    kind: Kind,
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
        crate::accounts::record(state, None, ip, &audit_action(kind), "", "failed", msg);
    };
    // single use: the pending sign-in is taken out whatever happens next; it must have been
    // started for this provider
    let pending = query_param(query, "state")
        .and_then(|st| state.oidc.browser.lock().expect("lock").remove(&st));
    let Some(p) = pending.filter(|p| p.expires_at > now && p.kind == kind) else {
        fail("unknown or expired state");
        if cookie_value(headers, BINDING_COOKIE).is_some() {
            return back_to_dashboard(
                &reason_url(kind, "expired"),
                &[binding_cookie("", 0, state.cfg.tls)],
            );
        }
        return page(
            StatusCode::BAD_REQUEST,
            "Sign-in expired",
            &format!(
                "<h1>This sign-in expired</h1><p>Start again in your terminal:</p>{}",
                crate::pages::command("crabploy login")
            ),
        );
    };
    let device_hash = match &p.for_ {
        SignInFor::Device { hash, binding } => {
            // The browser that comes back must be the one that pressed Continue on the approval
            // page. The terminal keeps waiting: its code still works from that page.
            let came_back_with = cookie_value(headers, DEVICE_BINDING_COOKIE).unwrap_or_default();
            if !constant_eq(came_back_with.as_bytes(), binding.as_bytes()) {
                fail("the sign-in came back to a different browser");
                return page(
                    StatusCode::FORBIDDEN,
                    "Start again",
                    "<h1>Not signed in</h1><p>This sign-in was started in another browser. If you ran <code>crabploy login</code> yourself, open the link your terminal shows in this browser. If you did not, close this page.</p>",
                );
            }
            hash.clone()
        }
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
            format!("you cancelled the sign-in at {}", kind.label())
        } else {
            format!(
                "{} refused the sign-in ({})",
                kind.label(),
                e.chars().take(60).collect::<String>()
            )
        };
        fail(&msg);
        settle(state, &device_hash, DeviceStatus::Denied(msg.clone()));
        return page(
            StatusCode::OK,
            "Sign-in cancelled",
            &format!(
                "<h1>Not signed in</h1>{}",
                crate::pages::message(&format!("{msg}."))
            ),
        );
    }
    let Some(code_) = query_param(query, "code").filter(|c| !c.is_empty()) else {
        fail("no code in the callback");
        return failure_page("the provider sent no code");
    };
    let who = match identify(state, &p, &code_, now).await {
        Ok(w) => w,
        Err(e) => {
            fail(&e);
            settle(
                state,
                &device_hash,
                DeviceStatus::Denied(format!("{} sign-in failed: {e}", kind.label())),
            );
            return failure_page(&e);
        }
    };
    // find the account: by the provider's id for the person, else an invitation by verified email
    let (user, linked) = match find_account(state, kind, &who) {
        Ok(found) => found,
        Err(e) => {
            fail(&format!("{}: {e}", who.email));
            settle(state, &device_hash, DeviceStatus::Denied(e.clone()));
            return page(
                StatusCode::FORBIDDEN,
                "No access",
                &format!("<h1>No access</h1>{}", crate::pages::message(&e)),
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
    match crate::accounts::provider_session(
        state,
        kind,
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
    let kind = p.kind;
    let clear = binding_cookie("", 0, state.cfg.tls);
    let fail = |msg: &str| {
        state.accounts.fail(ip_key, WINDOW_SECS, now);
        crate::accounts::record(state, None, ip, &audit_action(kind), "", "failed", msg);
    };
    let back =
        |reason: &str| back_to_dashboard(&reason_url(kind, reason), std::slice::from_ref(&clear));
    // The browser that comes back must be the one that started: otherwise a callback link made
    // with someone else's account could sign this browser in as them.
    let came_back_with = cookie_value(headers, BINDING_COOKIE).unwrap_or_default();
    if !constant_eq(came_back_with.as_bytes(), binding.as_bytes()) {
        fail("the sign-in came back to a different browser");
        return back("failed");
    }
    if let Some(e) = query_param(query, "error") {
        let cancelled = e == "access_denied";
        fail(&if cancelled {
            format!("you cancelled the sign-in at {}", kind.label())
        } else {
            format!("{} refused the sign-in", kind.label())
        });
        return back(if cancelled { "cancelled" } else { "failed" });
    }
    let Some(code_) = query_param(query, "code").filter(|c| !c.is_empty()) else {
        fail("no code in the callback");
        return back("failed");
    };
    if !configured(state).contains(&kind) {
        return back("off");
    }
    let who = match identify(state, p, &code_, now).await {
        Ok(w) => w,
        Err(e) => {
            fail(&e);
            return back("failed");
        }
    };
    let (user, linked) = match find_account(state, kind, &who) {
        Ok(found) => found,
        Err(e) => {
            fail(&format!("{}: {e}", who.email));
            return back(if e.contains(TURNED_OFF) {
                "turned-off"
            } else {
                "no-access"
            });
        }
    };
    match crate::accounts::provider_session(
        state,
        kind,
        &user,
        Some("browser"),
        ip,
        user_agent,
        linked,
    ) {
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

/// Turn the callback's code into who signed in, at the provider the sign-in started with.
async fn identify(state: &State, p: &BrowserSignIn, code_: &str, now: i64) -> Result<Who, String> {
    match p.kind {
        Kind::Google => {
            let settings =
                google(state).ok_or("Google sign-in was turned off during the sign-in")?;
            let c = exchange_and_verify(state, &settings, code_, p, now).await?;
            Ok(Who {
                id: c.sub,
                email: c.email,
            })
        }
        Kind::Github => github_identify(state, code_, p).await,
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
        enc(&redirect_uri(state, Kind::Google)),
        enc(&s.client_id),
        enc(&s.client_secret),
        enc(&p.verifier),
    );
    let tok = state
        .oidc
        .fetch_json(Method::POST, &provider.token_endpoint, Some(form), None)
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

/// GitHub: the code for a user token (with the PKCE verifier), then the person's id and their
/// primary email, which GitHub must have verified. The token is used for these two reads only,
/// never stored or logged, and dropped here.
async fn github_identify(state: &State, code_: &str, p: &BrowserSignIn) -> Result<Who, String> {
    let app = github(state).ok_or("GitHub sign-in was turned off during the sign-in")?;
    let form = format!(
        "client_id={}&client_secret={}&code={}&redirect_uri={}&code_verifier={}",
        enc(&app.id),
        enc(&app.secret),
        enc(code_),
        enc(&redirect_uri(state, Kind::Github)),
        enc(&p.verifier),
    );
    let web = state.cfg.github_url.trim_end_matches('/');
    let tok = state
        .oidc
        .fetch_json(
            Method::POST,
            &format!("{web}/login/oauth/access_token"),
            Some(form),
            None,
        )
        .await?;
    // GitHub answers a bad code with 200 and an `error` field
    if let Some(e) = tok.get("error").and_then(|v| v.as_str()) {
        return Err(format!(
            "GitHub refused the code: {}",
            e.chars().take(60).collect::<String>()
        ));
    }
    let token = tok
        .get("access_token")
        .and_then(|v| v.as_str())
        .ok_or("GitHub sent no access token")?
        .to_owned();
    let api = state.cfg.github_api_url.trim_end_matches('/');
    let user = state
        .oidc
        .fetch_json(Method::GET, &format!("{api}/user"), None, Some(&token))
        .await?;
    let id = user
        .get("id")
        .and_then(|v| v.as_u64())
        .ok_or("GitHub did not say who signed in")?
        .to_string();
    let emails = state
        .oidc
        .fetch_json(
            Method::GET,
            &format!("{api}/user/emails"),
            None,
            Some(&token),
        )
        .await?;
    let email = primary_verified_email(&emails)
        .ok_or("your GitHub account has no verified primary email (GitHub > Settings > Emails)")?;
    Ok(Who { id, email })
}

/// The primary email from GitHub's `/user/emails`, if GitHub verified it. Only that one: another
/// verified address could belong to an old job, and the primary is the one the person chose.
fn primary_verified_email(emails: &Value) -> Option<String> {
    emails.as_array()?.iter().find_map(|e| {
        let primary = e.get("primary")?.as_bool()?;
        let verified = e.get("verified")?.as_bool()?;
        let email = e.get("email")?.as_str()?;
        (primary && verified && crabploy_types::valid_email(email).is_ok())
            .then(|| email.to_lowercase())
    })
}

/// How [`find_account`] says the person turned this provider off for their account.
const TURNED_OFF: &str = "turned off for";

/// The account for who signed in: linked by the provider's id for the person, or invited by
/// email (then linked now). Never made here: an Admin adds people (`crabploy user add`).
fn find_account(state: &State, kind: Kind, who: &Who) -> Result<(UserRow, bool), String> {
    let store_err = |e: crate::store::StoreError| e.to_string();
    let provider = kind.name();
    if let Some(mut u) = state
        .store
        .get_user_by_provider(provider, &who.id)
        .map_err(store_err)?
    {
        // the provider vouches for this address (ADR 0042)
        if !u.email_verified && who.email.eq_ignore_ascii_case(&u.username) {
            let _ = state.store.set_email_verified(&u.username);
            u.email_verified = true;
        }
        return Ok((u, false));
    }
    let not_invited = format!(
        "{} is not invited to this server. Ask the Owner or an Admin to run `crabploy user add {}`.",
        who.email, who.email
    );
    let Some(u) = state
        .store
        .get_user_by_email(&who.email)
        .map_err(store_err)?
    else {
        return Err(not_invited);
    };
    if u.provider_off(provider) {
        // the person turned this provider off on their account page (ADR 0040)
        return Err(format!(
            "{} sign-in is {TURNED_OFF} {}. Sign in another way, then link it again under Your account.",
            kind.label(),
            u.username
        ));
    }
    if u.provider_id(provider).is_some() {
        // the email is taken by an account linked to another identity at this provider
        return Err(format!(
            "the account for {} is linked to a different {} account",
            who.email,
            kind.label()
        ));
    }
    if !state
        .store
        .link_provider(provider, &u.username, &who.id)
        .map_err(store_err)?
    {
        return Err(not_invited);
    }
    // linked by the provider's verified address: the email is proven (ADR 0042)
    let _ = state.store.set_email_verified(&u.username);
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
            "<h1>Sign-in failed</h1>{}<p class=\"muted\">Start again in your terminal, or log in with a password:</p>{}",
            crate::pages::message(msg),
            crate::pages::command("crabploy login")
        ),
    )
}

fn page(status: StatusCode, title: &str, body: &str) -> Response<ApiBody> {
    page_for(status, title, body, None)
}

/// A page whose forms may also go to `form_origin` (the approval page's form ends at the
/// provider). The layout and its stylesheet: [`crate::pages`].
pub(crate) fn page_for(
    status: StatusCode,
    title: &str,
    body: &str,
    form_origin: Option<&str>,
) -> Response<ApiBody> {
    crate::pages::response(status, title, body, form_origin)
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
            provider: None,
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
