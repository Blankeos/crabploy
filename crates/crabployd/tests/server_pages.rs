//! The pages Crabploy renders on the server side, outside the dashboard: GitHub setup, the CLI's
//! sign-in approval page and the pages around it, and the proxy's own answers to a browser
//! (nothing deployed on a host, an app restarting or not answering, a certificate on its way). Each one is rendered here through the real HTTP API
//! (in process, fake providers) and kept in `tests/server-pages/<name>.html`, with the parts that
//! change per run (tokens, codes, ports) replaced by fixed ones.
//!
//! - This test fails when a page no longer matches its copy: look at the change, then run it
//!   again with `UPDATE_SERVER_PAGES=1` to write the new copies.
//! - `ui/scripts/check-server-pages.mjs` (CI: the ui workflow) opens every copy at phone width
//!   in WebKit and checks the layout: the gap between blocks, 16px fields, nothing wider than
//!   the screen. `just server-pages-check` runs both.

use crate::common::github::FakeGithub;
use crate::common::*;
use crate::oidc_support::*;
use hyper::Method;
use serde_json::json;
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/server-pages")
}

/// `s` with every run of `len` or more hex digits, every sign-in code (`ABCDE-FGHIJ`) and every
/// local port replaced by fixed text, and the GitHub manifest (a long JSON value) left out.
fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        // the manifest's hidden field: its value is long and has the run's details
        if s[i..].starts_with("name=\"manifest\" value=\"") {
            let start = i + "name=\"manifest\" value=\"".len();
            let end = start + s[start..].find('"').unwrap_or(0);
            out.push_str("name=\"manifest\" value=\"(manifest)\"");
            i = end + 1;
            continue;
        }
        if s[i..].starts_with("127.0.0.1:") {
            out.push_str("127.0.0.1:1");
            i += "127.0.0.1:".len();
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            continue;
        }
        // a sign-in code: five letters or digits, a dash, five more
        let code = |j: usize| j < b.len() && (b[j].is_ascii_uppercase() || b[j].is_ascii_digit());
        if (0..5).all(|k| code(i + k))
            && b.get(i + 5) == Some(&b'-')
            && (6..11).all(|k| code(i + k))
            && !code(i + 11)
            && (i == 0 || !code(i - 1))
            && !s[i..i + 11].bytes().all(|c| c == b'X' || c == b'-')
        {
            out.push_str("ABCDE-FGHJK");
            i += 11;
            continue;
        }
        let run = b[i..].iter().take_while(|c| c.is_ascii_hexdigit()).count();
        if run >= 16 {
            out.push_str(&"0".repeat(run));
            i += run;
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Compare `html` with its copy, or write the copy with `UPDATE_SERVER_PAGES=1`.
fn keep(name: &str, html: &str, changed: &mut Vec<String>) {
    assert!(
        html.contains("<main class=\"page\">"),
        "{name}: every server page uses the shared layout (crabployd::pages): {html}"
    );
    let html = normalize(html);
    let path = dir().join(format!("{name}.html"));
    if std::env::var_os("UPDATE_SERVER_PAGES").is_some() {
        std::fs::create_dir_all(dir()).unwrap();
        std::fs::write(&path, &html).unwrap();
        return;
    }
    if std::fs::read_to_string(&path).ok().as_deref() != Some(html.as_str()) {
        changed.push(name.to_owned());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn every_server_page_matches_its_copy_for_the_layout_check() {
    let mut changed = Vec::new();

    // GitHub setup (ADR 0037): the page with the manifest, an expired link, and the page GitHub
    // sends people back to after installing the app
    let fake = FakeGithub::start().await;
    let mut cfg = test_config(0);
    cfg.github_api_url = fake.url();
    let api = start_api(test_state(cfg)).await;
    let r = call(
        api,
        Method::POST,
        "/v1/github/setup",
        Some(KEY),
        Some(r#"{"force":true}"#),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let url: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    let url = url["url"].as_str().unwrap();
    let path = &url[url.find("/github/setup").unwrap()..];
    for (name, path) in [
        ("github-setup", path),
        ("github-setup-expired", "/github/setup?t=nope"),
        ("github-installed", "/github/installed"),
    ] {
        keep(
            name,
            &call(api, Method::GET, path, None, None).await.body,
            &mut changed,
        );
    }

    // The CLI's sign-in with Google and GitHub (ADR 0032): type the code, check it and pick a
    // provider, a wrong code, then the page at the end, signed in or turned away
    let idp = FakeProvider::start().await;
    let mut cfg = test_config(0);
    cfg.google_issuer = idp.issuer.clone();
    cfg.env_path = Some(server_env(&[
        ("GOOGLE_CLIENT_ID", CLIENT_ID),
        ("GOOGLE_CLIENT_SECRET", CLIENT_SECRET),
        ("GITHUB_CLIENT_ID", GH_CLIENT_ID),
        ("GITHUB_CLIENT_SECRET", GH_CLIENT_SECRET),
    ]));
    let api = start_api(test_state(cfg)).await;
    let r = call(
        api,
        Method::POST,
        "/v1/users",
        Some(KEY),
        Some(&json!({"email": "dev@example.com", "role": "developer"}).to_string()),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let start = || async {
        let r = call(
            api,
            Method::POST,
            "/v1/login/device",
            None,
            Some(r#"{"label":"carlo-mbp"}"#),
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.body);
        let d: crabploy_types::DeviceStarted = serde_json::from_str(&r.body).unwrap();
        d.user_code
    };
    let code = start().await;
    keep(
        "device-enter-code",
        &call(api, Method::GET, "/login/device", None, None)
            .await
            .body,
        &mut changed,
    );
    let (approval, status, location) = continue_with_google(api, &code).await;
    assert_eq!(status, 302, "{approval}");
    keep("device-approve", &approval, &mut changed);
    keep(
        "device-code-not-valid",
        &call(
            api,
            Method::GET,
            "/login/device?code=AAAAA-BBBBB",
            None,
            None,
        )
        .await
        .body,
        &mut changed,
    );
    let person = |email: &str| Person {
        sub: format!("g-{email}"),
        email: email.into(),
        email_verified: true,
    };
    let back = idp.authorize(location.as_deref().unwrap(), person("dev@example.com"));
    keep(
        "signed-in",
        &call(api, Method::GET, &back, None, None).await.body,
        &mut changed,
    );
    let code = start().await;
    let (_, _, location) = continue_with_google(api, &code).await;
    let back = idp.authorize(location.as_deref().unwrap(), person("eve@example.com"));
    keep(
        "no-access",
        &call(api, Method::GET, &back, None, None).await.body,
        &mut changed,
    );
    keep(
        "not-found",
        &call(api, Method::GET, "/auth/oidc/google/nope", None, None)
            .await
            .body,
        &mut changed,
    );

    // The stop between a preview and its sign-in (ADR 0043): checking the sign-in, and an
    // address that is not a preview here
    let mut cfg = test_config(0);
    cfg.previews.protect = true;
    let state = test_state(cfg);
    let mut pv = spec("shop--pr-7", "pr-7.shop.example.com");
    pv.preview = "pr-7".into();
    state.store.upsert_app(&pv).unwrap();
    crabployd::preview_gate::start(&state);
    let api = start_api(state).await;
    for (name, path) in [
        (
            "preview-access-checking",
            "/preview-access?to=https%3A%2F%2Fpr-7.shop.example.com%2F",
        ),
        (
            "preview-access-not-a-preview",
            "/preview-access?to=https%3A%2F%2Fother.example.com%2F",
        ),
    ] {
        let body = call(api, Method::GET, path, None, None).await.body;
        // the checking page reloads itself at once; its copy is for the layout check, which
        // must not be navigated away from mid-check
        let body = match body.find("<meta http-equiv=\"refresh\"") {
            Some(i) => {
                let end = i + body[i..].find('>').unwrap() + 1;
                format!("{}{}", &body[..i], &body[end..])
            }
            None => body,
        };
        keep(name, &body, &mut changed);
    }

    // The proxy's own answers to a browser, for a host with no app, an app restarting or not
    // answering, a certificate on its way (crabploy_proxy::page)
    for p in crabploy_proxy::page::Problem::ALL {
        keep(
            &format!("proxy-{}", p.name()),
            &p.page("pr-7.shop.example.com"),
            &mut changed,
        );
    }

    assert!(
        changed.is_empty(),
        "these server pages changed: {changed:?}. Check them, then run this test again with \
         UPDATE_SERVER_PAGES=1 to keep the new copies (tests/server-pages/), and run \
         `just server-pages-check` for the layout"
    );
}
