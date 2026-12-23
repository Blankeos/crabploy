//! Sign-in for previews, the daemon's half (ADR 0043). The proxy checks every request to a
//! preview host ([`crabploy_proxy::gate`]); this keeps its table of preview hosts and bypass
//! secrets, and serves `/preview-access` on the dashboard host: the stop where a browser shows
//! it is signed in and gets sent back to the preview with a one-time token.

use std::collections::HashMap;
use std::sync::Arc;

use bytes::Bytes;
use crabploy_proxy::gate::{pct_encode, query_param, Gate};
use crabploy_types::AppSpec;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::{CACHE_CONTROL, CONTENT_TYPE, LOCATION};
use hyper::{Request, Response, StatusCode};

use crate::api::ApiBody;
use crate::state::State;

/// The dashboard-host path of the sign-in stop.
pub const WEB_PATH: &str = "/preview-access";
/// `meta` key of an app's sealed bypass secret.
const BYPASS_KEY: &str = "preview_bypass:";

pub fn is_web_path(path: &str) -> bool {
    path == WEB_PATH
}

/// The gate's key: derived from the master key, so tokens and cookies survive a restart and need
/// no storage, and a restored server keeps them too.
pub fn key_material(master_key_text: &str) -> Vec<u8> {
    let k = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, master_key_text.trim().as_bytes());
    ring::hmac::sign(&k, b"crabploy preview access key v1")
        .as_ref()
        .to_vec()
}

/// The app a preview service belongs to (`shop` for `shop--pr-3`, or its group `shop--pr-3`).
pub fn parent_app(spec: &AppSpec) -> String {
    let base = if spec.group.is_empty() {
        &spec.name
    } else {
        &spec.group
    };
    base.strip_suffix(&format!("--{}", spec.preview))
        .unwrap_or(base)
        .to_owned()
}

/// "sign-in" or "public": how a preview opens in a browser right now (empty for anything that
/// is not a preview).
pub fn access_label(state: &State, spec: &AppSpec) -> &'static str {
    if spec.preview.is_empty() {
        ""
    } else if state.router.gate().is_some_and(|g| g.enabled()) {
        "sign-in"
    } else {
        "public"
    }
}

/// Start the gate: protected or not as server.toml says, with every preview host and bypass
/// secret the store knows. Called once, before the routes come back.
pub fn start(state: &State) {
    let gate = Gate::new(
        &key_material(&state.store.master_key_text()),
        &state.url_for(&state.cfg.host),
        state.cfg.previews.protect,
    );
    state.router.set_gate(Arc::new(gate));
    sync(state);
}

/// Load the preview hosts and bypass secrets again from the store.
pub fn sync(state: &State) {
    let Some(gate) = state.router.gate() else {
        return;
    };
    let Ok(apps) = state.store.list_apps() else {
        return;
    };
    let mut hosts = HashMap::new();
    for row in &apps {
        if row.spec.preview.is_empty() {
            // the app by the name people use: a multi-service app's group
            let app = parent_app(&row.spec);
            if let Some(secret) = bypass_secret(state, &app) {
                gate.set_bypass(&app, Some(&secret));
            }
            continue;
        }
        let parent = parent_app(&row.spec);
        // and the hosts of the version that is serving, which a deploy in progress (or one that
        // failed) may no longer name
        let live = row
            .live_deploy
            .as_ref()
            .and_then(|id| state.store.get_deploy(id).ok().flatten())
            .map(|d| d.spec.claims())
            .unwrap_or_default();
        for c in row.spec.claims().into_iter().chain(live) {
            hosts.insert(c.host, parent.clone());
        }
    }
    gate.set_hosts(hosts);
}

/// Before a preview's route goes live: its hosts are protected from the first request.
pub fn protect(state: &State, spec: &AppSpec) {
    if spec.preview.is_empty() {
        return;
    }
    if let Some(g) = state.router.gate() {
        let hosts: Vec<String> = spec.claims().into_iter().map(|c| c.host).collect();
        g.add_hosts(&parent_app(spec), &hosts);
    }
}

fn bypass_secret(state: &State, app: &str) -> Option<String> {
    let key = format!("{BYPASS_KEY}{app}");
    let sealed = state.store.meta_get(&key).ok().flatten()?;
    state.store.open_secret(&key, &sealed).ok()
}

/// An app's bypass secret: the one it has, or a new one when it has none or `roll` asks for one.
pub fn bypass(state: &State, app: &str, roll: bool) -> Result<(String, bool), String> {
    if !roll {
        if let Some(s) = bypass_secret(state, app) {
            return Ok((s, false));
        }
    }
    let secret = format!("cpb_{}", crate::auth::new_key());
    let key = format!("{BYPASS_KEY}{app}");
    state
        .store
        .meta_set(&key, &state.store.seal_secret(&key, &secret))
        .map_err(|e| e.to_string())?;
    if let Some(g) = state.router.gate() {
        g.set_bypass(app, Some(&secret));
    }
    Ok((secret, true))
}

fn now() -> i64 {
    crate::util::now_secs()
}

/// `url` with everything a header cannot hold percent-encoded.
fn header_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for b in url.bytes() {
        if b.is_ascii_graphic() {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn redirect(location: &str) -> Response<ApiBody> {
    let location = header_url(location);
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(LOCATION, location)
        .header(CACHE_CONTROL, "no-store")
        .header("referrer-policy", "no-referrer")
        .body(Full::new(Bytes::new()).boxed())
        .expect("redirect")
}

/// "Checking your sign-in": the page loads itself again once. The dashboard's cookie is
/// `SameSite=Strict`, so a browser that arrives here from another site (a link on GitHub, a
/// preview on another domain) does not send it; a navigation this page starts is same-site and
/// does.
fn recheck(url: &str) -> Response<ApiBody> {
    let esc = crate::oidc::html_escape(url);
    let head = format!(
        "<style>{}</style><meta http-equiv=\"refresh\" content=\"0;url={esc}\">",
        crabploy_proxy::page::FONTS_CSS
    );
    let body = "<h1>Opening the preview</h1><p class=\"muted\">Checking your sign-in…</p>";
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "text/html; charset=utf-8")
        .header(CACHE_CONTROL, "no-store")
        .header("x-frame-options", "DENY")
        .header("referrer-policy", "no-referrer")
        .header(
            "content-security-policy",
            "default-src 'none'; style-src 'unsafe-inline'; font-src 'self'; img-src 'self' data:; form-action 'none'; frame-ancestors 'none'; base-uri 'none'",
        )
        .body(
            Full::new(Bytes::from(crabploy_proxy::page::document(
                "Opening the preview",
                &head,
                body,
            )))
            .boxed(),
        )
        .expect("page")
}

fn not_a_preview() -> Response<ApiBody> {
    crate::pages::response(
        StatusCode::NOT_FOUND,
        "Not a preview",
        "<h1>Not a preview</h1><p class=\"muted\">That address is not a preview on this server, or it was removed.</p>",
        None,
    )
}

/// The scheme, host (lowercase, no port) and the full authority of an absolute `http(s)` URL,
/// and its path with query.
fn split_url(url: &str) -> Option<(&str, String, &str, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, pq) = rest.split_at(cut);
    let plain = authority
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']'));
    if authority.is_empty() || !plain {
        return None;
    }
    let pq = pq.split('#').next().unwrap_or("");
    let pq = if pq.is_empty() { "/" } else { pq };
    Some((
        scheme,
        crabploy_proxy::router::normalize_host(authority),
        authority,
        pq,
    ))
}

/// `GET /preview-access?to=<preview url>` on the dashboard host.
pub async fn web(state: Arc<State>, req: Request<Incoming>) -> Response<ApiBody> {
    let q = req.uri().query().unwrap_or("").to_owned();
    let Some(to) = query_param(&q, "to") else {
        return not_a_preview();
    };
    let Some(gate) = state.router.gate().cloned() else {
        return not_a_preview();
    };
    // only a preview this server serves: never a way to send a browser (or a token) elsewhere
    let Some((scheme, host, authority, pq)) = split_url(&to) else {
        return not_a_preview();
    };
    if !gate.is_preview_host(&host) {
        return not_a_preview();
    }
    if !gate.enabled() {
        return redirect(&to);
    }
    let signed_in = crate::ui::cookie_token(req.headers()).is_some_and(|t| {
        crate::accounts::authenticate(&state, Some(&format!("Bearer {t}"))).is_ok()
    });
    if signed_in {
        let token = gate.mint_token(&host, now());
        return redirect(&format!(
            "{scheme}://{authority}{}?token={token}&to={}",
            crabploy_proxy::gate::AUTH_PATH,
            pct_encode(pq)
        ));
    }
    let here = format!("{WEB_PATH}?to={}", pct_encode(&to));
    if query_param(&q, "again").is_none() {
        return recheck(&format!("{here}&again=1"));
    }
    // not signed in: the dashboard's sign-in, which comes back here afterwards
    redirect(&format!("/?next={}", pct_encode(&here)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_split_only_when_absolute_http() {
        let (s, h, a, pq) = split_url("https://PR-3.Shop.example.com:8443/a?b=1#c").unwrap();
        assert_eq!(
            (s, h.as_str(), a, pq),
            (
                "https",
                "pr-3.shop.example.com",
                "PR-3.Shop.example.com:8443",
                "/a?b=1"
            )
        );
        let (_, _, _, pq) = split_url("http://x.example").unwrap();
        assert_eq!(pq, "/");
        for bad in [
            "/relative",
            "javascript:alert(1)",
            "ftp://x/",
            "https://user@x/",
            "https:///x",
            "https://x.example\n/",
            "https://\u{a0}x.example/",
            "https://x.example\\y/",
        ] {
            assert!(split_url(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn the_parent_of_a_preview() {
        let mut s: AppSpec = serde_json::from_value(serde_json::json!({
            "name": "shop--pr-3", "image": "x", "port": 3000, "health": "/", "preview": "pr-3"
        }))
        .unwrap();
        assert_eq!(parent_app(&s), "shop");
        s.group = "shop--pr-3".into();
        s.name = "shop--pr-3-web".into();
        assert_eq!(parent_app(&s), "shop");
    }
}
