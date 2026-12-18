//! The web dashboard (ADR 0035, building on ADR 0024): the static files of the single-page app,
//! embedded in this binary at build time, and the browser's cookie session.
//!
//! - Files: served on the API host for every path outside `/v1/`, with a fallback to
//!   `index.html` so the app's own routes work on reload. Hashed assets are cached forever,
//!   `index.html` never, and a precompressed `.gz` is sent as is when the browser accepts gzip,
//!   so the daemon does no work per request beyond a lookup.
//! - Session: `POST /v1/session` logs in exactly like `POST /v1/login` (same checks, rate limits
//!   and audit) but puts the session token in an `HttpOnly`, `SameSite=Strict` cookie that page
//!   scripts cannot read. `DELETE /v1/session` signs it out and clears the cookie.
//! - Cross-site safety: a request authenticated by the cookie that changes anything must come
//!   from this host's own pages (`Origin` equal to the host, `Sec-Fetch-Site: same-origin` when
//!   the browser sends it). The API sends no CORS headers.

use bytes::Bytes;
use crabploy_types::{code, ErrorBody, LoginRequest, LoginResponse};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::{
    ACCEPT_ENCODING, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_TYPE, COOKIE, HOST, ORIGIN,
    LOCATION, SET_COOKIE, VARY,
};
use hyper::{HeaderMap, Method, Request, Response, StatusCode};
use serde::Serialize;
use std::sync::Arc;

use crate::accounts::{self, Identity, PeerIp};
use crate::api::{error, json, read_json, ApiBody};
use crate::state::State;

include!(concat!(env!("OUT_DIR"), "/ui_assets.rs"));

/// The browser session cookie.
pub const COOKIE_NAME: &str = "crabploy_session";

/// Where `index.html` asks for this response's style nonce (`<meta name="csp-nonce">`).
const NONCE_PLACEHOLDER: &[u8] = b"__CSP_NONCE__";

/// The dashboard's Content-Security-Policy: everything from this host only, no inline scripts,
/// no `eval`, no third-party anything, never inside a frame. Inline `<style>` elements are
/// allowed only by hash or by nonce: the bottom sheet library inserts one fixed stylesheet (its
/// hashes are recorded by the UI build in `csp-style-hashes.txt`), and the sheet's scroll lock
/// and the tab animation insert small computed ones, which carry the nonce of the page they
/// were loaded with (a fresh random one per `index.html` response).
pub fn csp(nonce: Option<&str>) -> String {
    static HASHES: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let hashes = HASHES.get_or_init(|| {
        file("csp-style-hashes.txt")
            .map(|b| String::from_utf8_lossy(b).trim().to_owned())
            .filter(|h| {
                h.split_whitespace()
                    .all(|t| t.starts_with("'sha256-") && t.ends_with('\''))
            })
            .map(|h| format!(" {h}"))
            .unwrap_or_default()
    });
    let nonce = nonce.map(|n| format!(" 'nonce-{n}'")).unwrap_or_default();
    format!(
        "default-src 'self'; script-src 'self'; style-src 'self'{hashes}{nonce}; img-src 'self' data:; \
         font-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; \
         form-action 'self'; frame-ancestors 'none'"
    )
}

/// 128 random bits as hex (hex digits are valid in a CSP nonce).
fn new_nonce() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("the system random source");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `html` with every nonce placeholder replaced.
fn with_nonce(html: &[u8], nonce: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(html.len() + 32);
    let mut rest = html;
    while let Some(i) = rest
        .windows(NONCE_PLACEHOLDER.len())
        .position(|w| w == NONCE_PLACEHOLDER)
    {
        out.extend_from_slice(&rest[..i]);
        out.extend_from_slice(nonce.as_bytes());
        rest = &rest[i + NONCE_PLACEHOLDER.len()..];
    }
    out.extend_from_slice(rest);
    out
}

fn file(path: &str) -> Option<&'static [u8]> {
    UI_FILES
        .iter()
        .find(|(p, _)| *p == path)
        .map(|(_, bytes)| *bytes)
}

fn mime(path: &str) -> &'static str {
    match path.rsplit_once('.').map(|(_, ext)| ext) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("json") | Some("webmanifest") => "application/manifest+json",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Whether the dashboard is built into this binary (a build from a checkout without `ui-dist/`
/// has none, and then serves none).
pub fn available() -> bool {
    file("index.html").is_some()
}

/// Answer a request for a dashboard file, or `None` when this path is not the dashboard's (the
/// API's `/v1/`, or the dashboard turned off, or not built in).
pub fn serve(
    state: &State,
    method: &Method,
    path: &str,
    headers: &HeaderMap,
) -> Option<Response<ApiBody>> {
    if !state.cfg.ui || path.starts_with("/v1/") || path == "/v1" || !available() {
        return None;
    }
    if method != Method::GET && method != Method::HEAD {
        return None;
    }
    // The dashboard lives at `/`. Older links and docs said `/dashboard/`: send them there,
    // keeping the screen they named (`/dashboard/people` -> `/people`).
    if path == "/dashboard" || path.starts_with("/dashboard/") {
        let rest = path.trim_start_matches("/dashboard").trim_end_matches('/');
        let to = if rest.is_empty() { "/" } else { rest };
        return Some(
            Response::builder()
                .status(StatusCode::MOVED_PERMANENTLY)
                .header(LOCATION, to)
                .header(CACHE_CONTROL, "no-cache")
                .body(Full::new(Bytes::new()).boxed())
                .expect("response"),
        );
    }
    let rel = path.trim_start_matches('/');
    // A file with a precompressed copy is embedded only as `<name>.gz` (build.rs).
    let gz_of = |name: &str| file(&format!("{name}.gz"));
    // A path that names a file (has an extension) must exist; anything else is an app route
    // and gets the app shell, so reloading `/apps/shop` works.
    let found = (!rel.is_empty())
        .then(|| file(rel).or_else(|| gz_of(rel).map(|_| &[][..])))
        .flatten();
    let (name, bytes) = match found {
        Some(b) => (rel, b),
        None if rel
            .rsplit('/')
            .next()
            .is_some_and(|last| last.contains('.')) =>
        {
            return Some(error(
                StatusCode::NOT_FOUND,
                ErrorBody::new(code::NOT_FOUND, "no such file"),
            ))
        }
        None => ("index.html", file("index.html")?),
    };
    // The app shell gets a fresh style nonce, so it is never sent precompressed (it is 1 KB).
    let nonce = (name == "index.html").then(new_nonce);
    let gzip_ok = nonce.is_none()
        && headers
            .get(ACCEPT_ENCODING)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.split(',').any(|e| e.trim().starts_with("gzip")));
    let gz = gzip_ok.then(|| gz_of(name)).flatten();
    let immutable = name.starts_with("assets/");
    let mut b = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, mime(name))
        .header(
            CACHE_CONTROL,
            if immutable {
                "public, max-age=31536000, immutable"
            } else {
                "no-cache"
            },
        )
        .header(VARY, "Accept-Encoding")
        .header("content-security-policy", csp(nonce.as_deref()))
        .header("x-content-type-options", "nosniff")
        .header("x-frame-options", "DENY")
        .header("referrer-policy", "no-referrer")
        .header("cross-origin-opener-policy", "same-origin");
    if gz.is_some() {
        b = b.header(CONTENT_ENCODING, "gzip");
    }
    let body = if method == Method::HEAD {
        Bytes::new()
    } else if let Some(n) = &nonce {
        Bytes::from(with_nonce(bytes, n))
    } else if let Some(gz) = gz {
        Bytes::from_static(gz)
    } else if let Some(packed) = gz_of(name).filter(|_| bytes.is_empty()) {
        // a client without gzip: the plain file, unpacked from the embedded `.gz`
        let mut plain = Vec::new();
        if std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(packed), &mut plain)
            .is_err()
        {
            return Some(error(
                StatusCode::INTERNAL_SERVER_ERROR,
                ErrorBody::new(code::INTERNAL, "a dashboard file is damaged"),
            ));
        }
        Bytes::from(plain)
    } else {
        Bytes::from_static(bytes)
    };
    Some(b.body(Full::new(body).boxed()).expect("response"))
}

/// The session token from the `crabploy_session` cookie, if the request carries one.
pub fn cookie_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| {
            let (k, v) = kv.trim().split_once('=')?;
            (k == COOKIE_NAME && !v.is_empty()).then(|| v.to_owned())
        })
}

/// A cookie-authenticated request that changes something must come from this host's own pages.
/// `None` when it may go on; otherwise why not.
pub fn cross_site(cfg_tls: bool, method: &Method, headers: &HeaderMap) -> Option<&'static str> {
    if method == Method::GET || method == Method::HEAD || method == Method::OPTIONS {
        return None;
    }
    if headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v != "same-origin")
    {
        return Some("this request came from another site");
    }
    let Some(host) = headers.get(HOST).and_then(|v| v.to_str().ok()) else {
        return Some("a browser request must name the host");
    };
    let Some(origin) = headers.get(ORIGIN).and_then(|v| v.to_str().ok()) else {
        return Some("a browser request that changes something must say where it came from");
    };
    let scheme = if cfg_tls { "https" } else { "http" };
    let default_port = if cfg_tls { 443 } else { 80 };
    // The page's origin is the scheme, host and port the browser used. Through the proxy, the
    // Host header arrives without the port and the proxy says it in X-Forwarded-Port (a page on
    // another site cannot set that header: it would need a CORS preflight, which the API never
    // grants).
    let (host_name, host_port) = split_port(host);
    let port = host_port
        .or_else(|| {
            headers
                .get("x-forwarded-port")
                .and_then(|v| v.to_str().ok())
                .and_then(|p| p.trim().parse().ok())
        })
        .unwrap_or(default_port);
    let same = origin
        .strip_prefix(scheme)
        .and_then(|rest| rest.strip_prefix("://"))
        .map(split_port)
        .is_some_and(|(o_name, o_port)| {
            o_name.eq_ignore_ascii_case(host_name) && o_port.unwrap_or(default_port) == port
        });
    if same {
        None
    } else {
        Some("this request came from another site")
    }
}

/// `example.com:8080` -> (`example.com`, Some(8080)); `[::1]:80` -> (`[::1]`, Some(80)).
fn split_port(authority: &str) -> (&str, Option<u16>) {
    match authority.rsplit_once(':') {
        Some((name, port)) if !name.is_empty() && !port.contains(']') => match port.parse() {
            Ok(p) => (name, Some(p)),
            Err(_) => (authority, None),
        },
        _ => (authority, None),
    }
}

/// The `Set-Cookie` value that signs this browser in with `token` (also used by the Google
/// sign-in callback, ADR 0035).
pub(crate) fn session_cookie(token: &str, secure: bool) -> String {
    set_cookie(token, accounts::SESSION_SECS, secure)
}

fn set_cookie(token: &str, max_age: i64, secure: bool) -> String {
    format!(
        "{COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{}",
        if secure { "; Secure" } else { "" }
    )
}

#[derive(Serialize)]
struct SessionOk {
    ok: bool,
    /// The account: its email (ADR 0038).
    user: String,
    role: crabploy_types::Role,
    expires_at: String,
}

/// `POST /v1/session`: log in from the dashboard. The answer carries no token: it is in the
/// cookie, where page scripts cannot read it.
pub async fn login(state: Arc<State>, req: Request<Incoming>) -> Response<ApiBody> {
    if let Some(why) = cross_site(state.cfg.tls, req.method(), req.headers()) {
        return forbidden(why);
    }
    let ip = req
        .extensions()
        .get::<PeerIp>()
        .cloned()
        .unwrap_or_default();
    let ua = accounts::user_agent_of(&req);
    let mut body: LoginRequest = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    // The setup code makes the first account; the dashboard never does that.
    body.code = None;
    body.label = Some("browser".into());
    let resp = accounts::login_with(state.clone(), body, ip, ua).await;
    if resp.status() != StatusCode::OK {
        return resp;
    }
    let bytes = match resp.into_body().collect().await {
        Ok(c) => c.to_bytes(),
        Err(never) => match never {},
    };
    let Ok(login) = serde_json::from_slice::<LoginResponse>(&bytes) else {
        return error(
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorBody::new(code::INTERNAL, "unexpected login answer"),
        );
    };
    let mut r = json(
        StatusCode::OK,
        &SessionOk {
            ok: true,
            user: login.user,
            role: login.role,
            expires_at: login.expires_at,
        },
    );
    r.headers_mut().insert(
        SET_COOKIE,
        set_cookie(&login.token, accounts::SESSION_SECS, state.cfg.tls)
            .parse()
            .expect("cookie header"),
    );
    r
}

/// `DELETE /v1/session`: sign this browser out (the session is revoked) and clear the cookie.
pub fn logout(state: &State, who: &Identity) -> Response<ApiBody> {
    let mut r = accounts::logout(state, who);
    r.headers_mut().insert(
        SET_COOKIE,
        set_cookie("", 0, state.cfg.tls)
            .parse()
            .expect("cookie header"),
    );
    r
}

pub fn forbidden(why: &str) -> Response<ApiBody> {
    error(
        StatusCode::FORBIDDEN,
        ErrorBody::new(code::FORBIDDEN, why)
            .hint("Use the dashboard on this server's own address."),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(*k, v.parse().unwrap());
        }
        h
    }

    #[test]
    fn the_session_cookie_is_found_among_others() {
        let h = headers(&[("cookie", "a=1; crabploy_session=cbs_abc; b=2")]);
        assert_eq!(cookie_token(&h).as_deref(), Some("cbs_abc"));
        assert_eq!(
            cookie_token(&headers(&[("cookie", "crabploy_session=")])),
            None
        );
        assert_eq!(cookie_token(&HeaderMap::new()), None);
    }

    #[test]
    fn changes_must_come_from_the_hosts_own_pages() {
        let post = Method::POST;
        let same = headers(&[
            ("host", "deploy.example.com"),
            ("origin", "https://deploy.example.com"),
        ]);
        assert_eq!(cross_site(true, &post, &same), None);
        // reads are always fine
        assert_eq!(cross_site(true, &Method::GET, &HeaderMap::new()), None);
        let other = headers(&[
            ("host", "deploy.example.com"),
            ("origin", "https://evil.example"),
        ]);
        assert!(cross_site(true, &post, &other).is_some());
        // plain http origin against an https host is another origin
        let downgraded = headers(&[
            ("host", "deploy.example.com"),
            ("origin", "http://deploy.example.com"),
        ]);
        assert!(cross_site(true, &post, &downgraded).is_some());
        let no_origin = headers(&[("host", "deploy.example.com")]);
        assert!(cross_site(true, &post, &no_origin).is_some());
        let fetch_meta = headers(&[
            ("host", "deploy.example.com"),
            ("origin", "https://deploy.example.com"),
            ("sec-fetch-site", "cross-site"),
        ]);
        assert!(cross_site(true, &post, &fetch_meta).is_some());

        // Through the proxy the port comes in X-Forwarded-Port, not in Host: a page served on a
        // port other than 80 or 443 is still this host's own page, and another port is not.
        let proxied = |origin: &'static str| {
            headers(&[
                ("host", "deploy.test"),
                ("x-forwarded-port", "8080"),
                ("origin", origin),
            ])
        };
        assert_eq!(
            cross_site(false, &post, &proxied("http://deploy.test:8080")),
            None
        );
        assert!(cross_site(false, &post, &proxied("http://deploy.test:9999")).is_some());
        assert!(cross_site(false, &post, &proxied("http://deploy.test")).is_some());
        // straight to the API port, the port is in Host
        let direct = headers(&[
            ("host", "127.0.0.1:18991"),
            ("origin", "http://127.0.0.1:18991"),
        ]);
        assert_eq!(cross_site(false, &post, &direct), None);
        // a default port may be written or left out on either side
        let explicit = headers(&[
            ("host", "deploy.example.com"),
            ("origin", "https://deploy.example.com:443"),
        ]);
        assert_eq!(cross_site(true, &post, &explicit), None);
        // a look-alike host is not this host
        let lookalike = headers(&[
            ("host", "deploy.example.com"),
            ("origin", "https://deploy.example.com.evil.example"),
        ]);
        assert!(cross_site(true, &post, &lookalike).is_some());
    }

    #[test]
    fn the_cookie_is_httponly_strict_and_secure_over_https() {
        let c = set_cookie("cbs_x", 60, true);
        assert!(c.contains("HttpOnly") && c.contains("SameSite=Strict") && c.ends_with("; Secure"));
        assert!(!set_cookie("cbs_x", 60, false).contains("Secure"));
    }
}
