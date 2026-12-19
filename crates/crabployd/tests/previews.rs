//! Slice 3 (ADR 0005): previews. Against real Docker and a real (local) registry.
//!
//! Time is injected: `previews::cleanup` takes `now`, so these tests never sleep to wait for an
//! expiry, except the one test that lets the real scheduler fire with the shortest lifetime.
//!
//! Without Docker these tests pass trivially and say so; CI sets CRABPLOY_REQUIRE_DOCKER=1.

use std::time::Duration;

use crate::common::*;
use crabploy_types::{
    code, preview_domain, preview_name, AppSpec, CleanupResponse, StatusResponse, StreamLine,
};
use crabployd::previews;
use crabployd::util::now_secs;
use hyper::Method;

macro_rules! need_docker {
    () => {
        if let Some(why) = skip_reason() {
            eprintln!("SKIPPED: {why}");
            return;
        }
        ensure_test_images();
    };
}

/// The preview copy of `app` (`domain`) under `label`, the way the client builds it.
fn preview_spec(app: &str, domain: &str, label: &str, ttl: u64) -> AppSpec {
    let mut s = spec(&preview_name(app, label), &preview_domain(domain, label));
    s.preview = label.into();
    s.preview_ttl_secs = ttl;
    s
}

fn succeeded(lines: &[StreamLine]) -> bool {
    let ok = matches!(result_of(lines), StreamLine::Ok(_));
    if !ok {
        eprintln!("deploy was rejected: {lines:#?}");
    }
    ok
}

async fn status(d: &Daemon) -> StatusResponse {
    let r = call(d.api, Method::GET, "/v1/status", Some(KEY), None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str(&r.body).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preview_is_a_separate_labeled_copy_and_production_is_untouched() {
    need_docker!();
    let d = start_daemon().await;
    let (app, domain) = (unique("pv"), format!("{}.test", unique("pv")));
    assert!(succeeded(
        &deploy(&d, &spec(&app, &domain), "v1", &[]).await
    ));
    let p = preview_spec(&app, &domain, "pr-1", 0);
    assert!(succeeded(&deploy(&d, &p, "v2", &[]).await));

    // two apps, two containers, two hosts, two versions
    assert_eq!(containers_of(&d, &app).await.len(), 1);
    assert_eq!(containers_of(&d, &p.name).await.len(), 1);
    assert_eq!(
        get(d.proxy, &domain, "/").await.unwrap(),
        (200, "v1".into())
    );
    assert_eq!(
        get(d.proxy, &p.domain, "/").await.unwrap(),
        (200, "v2".into())
    );

    // status labels the preview with an expiry about 7 days out; production has neither
    let st = status(&d).await;
    let prod = st.apps.iter().find(|a| a.name == app).unwrap();
    let prev = st.apps.iter().find(|a| a.name == p.name).unwrap();
    assert!(prod.preview.is_empty() && prod.expires_at.is_empty());
    assert_eq!(prev.preview, "pr-1");
    let row = d.state.store.get_app(&p.name).unwrap().unwrap();
    let left = row.expires_at.unwrap() - now_secs();
    assert!(
        (7 * 86400 - 60..=7 * 86400).contains(&left),
        "default lifetime is 7 days, got {left}s"
    );
    assert!(!row.spec.protected);

    let _ = cleanup(&d, &p.name).await;
    cleanup(&d, &app).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_push_moves_the_expiry_and_cleanup_removes_only_expired_previews() {
    need_docker!();
    let d = start_daemon().await;
    let (app, domain) = (unique("pe"), format!("{}.test", unique("pe")));
    assert!(succeeded(
        &deploy(&d, &spec(&app, &domain), "v1", &[]).await
    ));
    let one = preview_spec(&app, &domain, "pr-1", 3600);
    let two = preview_spec(&app, &domain, "pr-2", 86400);
    assert!(succeeded(&deploy(&d, &one, "v1", &[]).await));
    assert!(succeeded(&deploy(&d, &two, "v1", &[]).await));
    let expiry = |n: &str| {
        d.state
            .store
            .get_app(n)
            .unwrap()
            .unwrap()
            .expires_at
            .unwrap()
    };
    let first = expiry(&one.name);

    // a push to the same preview moves its expiry forward (1 h -> 2 h)
    let again = preview_spec(&app, &domain, "pr-1", 7200);
    assert!(succeeded(&deploy(&d, &again, "v2", &[]).await));
    assert!(expiry(&one.name) > first + 3000, "expiry did not move");
    assert_eq!(
        get(d.proxy, &one.domain, "/").await.unwrap(),
        (200, "v2".into())
    );

    // nothing is due yet
    let now = now_secs();
    let none = previews::cleanup(&d.state, now, true).await.unwrap();
    assert!(none.previews.is_empty(), "{none:?}");

    // 3 hours later only pr-1 (2 h lifetime now) is due, not pr-2 (24 h) and never production
    let later = now + 3 * 3600;
    let dry = previews::cleanup(&d.state, later, true).await.unwrap();
    assert!(dry.dry_run);
    assert_eq!(
        dry.previews
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        vec![one.name.as_str()]
    );
    // a dry run changes nothing
    assert_eq!(containers_of(&d, &one.name).await.len(), 1);
    assert_eq!(get(d.proxy, &one.domain, "/").await.unwrap().0, 200);

    // the real run removes exactly what the dry run listed
    let real = previews::cleanup(&d.state, later, false).await.unwrap();
    assert!(!real.dry_run);
    assert_eq!(real.previews, dry.previews);
    // Docker may take a moment to finish removing a container when the machine is busy
    let mut left = containers_of(&d, &one.name).await;
    for _ in 0..20 {
        if left.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        left = containers_of(&d, &one.name).await;
    }
    assert!(left.is_empty(), "containers left after cleanup: {left:?}");
    assert!(d.state.store.get_app(&one.name).unwrap().is_none());
    assert_eq!(get(d.proxy, &one.domain, "/").await.unwrap().0, 404);

    // the other preview and production are untouched
    assert_eq!(containers_of(&d, &two.name).await.len(), 1);
    assert_eq!(
        get(d.proxy, &domain, "/").await.unwrap(),
        (200, "v1".into())
    );
    // a very distant future still never touches production
    let far = previews::cleanup(&d.state, now + 400 * 86400, false)
        .await
        .unwrap();
    assert_eq!(far.previews.len(), 1);
    assert_eq!(far.previews[0].name, two.name);
    assert_eq!(containers_of(&d, &app).await.len(), 1);
    assert_eq!(
        get(d.proxy, &domain, "/").await.unwrap(),
        (200, "v1".into())
    );
    cleanup(&d, &app).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_cleanup_route_and_the_scheduler_use_the_same_code() {
    need_docker!();
    let d = start_daemon().await;
    let (app, domain) = (unique("ps"), format!("{}.test", unique("ps")));
    assert!(succeeded(
        &deploy(&d, &spec(&app, &domain), "v1", &[]).await
    ));
    // the shortest lifetime, so the real scheduler fires within seconds
    let p = preview_spec(&app, &domain, "pr-9", 5);
    assert!(succeeded(&deploy(&d, &p, "v1", &[]).await));

    // before the expiry the route's dry run is empty
    let r = call(
        d.api,
        Method::POST,
        "/v1/cleanup?dry_run=1",
        Some(KEY),
        Some("{}"),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let body: CleanupResponse = serde_json::from_str(&r.body).unwrap();
    assert!(body.dry_run && body.previews.is_empty());

    // the scheduler deletes it on its own once it is due
    tokio::spawn(previews::scheduler(d.state.clone()));
    d.state.preview_wake.notify_one();
    let mut gone = false;
    for _ in 0..200 {
        if d.state.store.get_app(&p.name).unwrap().is_none() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(gone, "the scheduler did not remove the expired preview");
    assert!(containers_of(&d, &p.name).await.is_empty());
    assert_eq!(containers_of(&d, &app).await.len(), 1);
    assert_eq!(
        get(d.proxy, &domain, "/").await.unwrap(),
        (200, "v1".into())
    );
    cleanup(&d, &app).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_is_either_a_preview_or_an_ordinary_app_never_both() {
    need_docker!();
    let d = start_daemon().await;
    let (app, domain) = (unique("pc"), format!("{}.test", unique("pc")));
    assert!(succeeded(
        &deploy(&d, &spec(&app, &domain), "v1", &[]).await
    ));

    // a preview label cannot be put on a production app: it would start to expire
    let mut hijack = spec(&app, &domain);
    hijack.preview = "pr-1".into();
    let r = call(
        d.api,
        Method::POST,
        &format!("/v1/apps/{app}/deploys"),
        Some(KEY),
        Some(
            &serde_json::to_string(&crabploy_types::DeployRequest {
                app: hijack,
                tag: "x".into(),
                env: Default::default(),
                registry: None,
                build: None,
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(r.body.contains(code::CONFLICT), "{}", r.body);
    assert!(d
        .state
        .store
        .get_app(&app)
        .unwrap()
        .unwrap()
        .spec
        .preview
        .is_empty());

    // and a preview cannot be protected
    let mut s = preview_spec(&app, &domain, "pr-2", 0);
    s.protected = true;
    let r = call(
        d.api,
        Method::POST,
        &format!("/v1/apps/{}/deploys", s.name),
        Some(KEY),
        Some(
            &serde_json::to_string(&crabploy_types::DeployRequest {
                app: s,
                tag: "x".into(),
                env: Default::default(),
                registry: None,
                build: None,
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.body);
    cleanup(&d, &app).await;
}

// ---- preview addresses without DNS setup, ADR 0041 ----------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn a_preview_without_dns_gets_a_working_generated_address_and_the_hint() {
    need_docker!();
    let mut cfg = test_config(18080);
    cfg.public_ip = Some("203.0.113.10".parse().unwrap());
    let d = start_daemon_with(cfg, crabployd::store::Store::open_memory().unwrap()).await;
    // `.test` never resolves, like a domain whose wildcard record was never added
    let (app, domain) = (unique("pd"), format!("{}.test", unique("pd")));
    assert!(succeeded(
        &deploy(&d, &spec(&app, &domain), "v1", &[]).await
    ));
    let p = preview_spec(&app, &domain, "pr-3", 0);
    let lines = deploy(&d, &p, "v2", &[]).await;
    let StreamLine::Ok(o) = result_of(&lines) else {
        panic!("the preview was rejected: {lines:#?}")
    };
    let generated =
        crabployd::wildcard_dns::preview_fallback_host(&p.domain, "203.0.113.10".parse().unwrap());
    assert!(generated.ends_with(".203-0-113-10.sslip.io"), "{generated}");
    assert!(
        o.url.as_deref().is_some_and(|u| u.contains(&generated)),
        "the link is the working address: {:?}",
        o.url
    );
    let hint = o
        .dns_hint
        .as_ref()
        .expect("the deploy says which record to add");
    assert_eq!(hint.host, p.domain);
    assert_eq!(hint.record, format!("*.{domain}"));
    assert_eq!(hint.value, "203.0.113.10");

    // served on the generated address; production keeps its own and gets no hint
    assert_eq!(
        get(d.proxy, &generated, "/").await.unwrap(),
        (200, "v2".into())
    );
    assert_eq!(
        get(d.proxy, &domain, "/").await.unwrap(),
        (200, "v1".into())
    );
    let st = status(&d).await;
    let prev = st.apps.iter().find(|a| a.name == p.name).unwrap();
    assert_eq!(prev.domain, generated);
    assert_eq!(prev.dns_hint.as_ref(), Some(hint));
    let prod = st.apps.iter().find(|a| a.name == app).unwrap();
    assert!(prod.dns_hint.is_none());

    // the Previews tab asks live, and gets the same record to add next to the app's own
    let r = call(
        d.api,
        Method::GET,
        &format!("/v1/apps/{app}/preview-dns"),
        Some(KEY),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let live: crabploy_types::PreviewDnsResponse = serde_json::from_str(&r.body).unwrap();
    assert_eq!(live.state, "generated");
    assert_eq!(live.own, format!("pr-<n>.{domain}"));
    // who can open a preview, as server.toml says (the test servers turn protection off)
    assert_eq!(live.access, "public");
    assert!(
        live.generated.ends_with(".203-0-113-10.sslip.io"),
        "{}",
        live.generated
    );
    let h = live.hint.unwrap();
    assert_eq!(h.record, format!("*.{domain}"));
    assert!(
        h.line().contains(&format!("Keep your {domain} record")),
        "{}",
        h.line()
    );

    // a push redeploys on the same address (nothing to re-issue, no new host)
    assert!(succeeded(&deploy(&d, &p, "v3", &[]).await));
    assert_eq!(get(d.proxy, &generated, "/").await.unwrap().1, "v3");

    let _ = cleanup(&d, &p.name).await;
    cleanup(&d, &app).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_public_ip_a_preview_keeps_its_own_host() {
    need_docker!();
    let d = start_daemon().await; // test_config has no public_ip
    let (app, domain) = (unique("pn"), format!("{}.test", unique("pn")));
    let p = preview_spec(&app, &domain, "pr-1", 0);
    let lines = deploy(&d, &p, "v1", &[]).await;
    let StreamLine::Ok(o) = result_of(&lines) else {
        panic!("the preview was rejected: {lines:#?}")
    };
    assert!(o.dns_hint.is_none());
    assert_eq!(
        get(d.proxy, &p.domain, "/").await.unwrap(),
        (200, "v1".into())
    );
    let _ = cleanup(&d, &p.name).await;
}
