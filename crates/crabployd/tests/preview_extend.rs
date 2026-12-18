//! Keeping a preview longer (`POST /v1/apps/{preview}/extend`), in process: only the record and
//! the clock matter, so no Docker. Time is injected through `previews::cleanup(now)`.

mod common;

use common::*;
use crabploy_types::{
    code, preview_domain, preview_name, AuditResponse, ErrorResponse, ExtendResponse,
};
use crabployd::previews;
use hyper::Method;

/// Keeping a preview longer goes through the API (no Docker: only the record and the clock
/// matter). It moves the expiry so the cleanup no longer finds it due, never shortens one,
/// refuses anything that is not a preview, and lands in the activity feed under the app.
#[tokio::test]
async fn extending_a_preview_moves_its_expiry_and_never_shortens_it() {
    let state = test_state(test_config(18081));
    let api = start_api(state.clone()).await;
    let prod = spec("shop", "shop.test");
    let mut pv = spec(
        &preview_name("shop", "pr-4"),
        &preview_domain("shop.test", "pr-4"),
    );
    pv.preview = "pr-4".into();
    state.store.upsert_app(&prod).unwrap();
    state.store.upsert_app(&pv).unwrap();
    let now = state.now();
    state
        .store
        .set_preview_expiry(&pv.name, now + 3600)
        .unwrap();
    let extend = |name: &str, secs: u64| {
        let path = format!("/v1/apps/{name}/extend");
        let body = format!("{{\"secs\":{secs}}}");
        async move { call(api, Method::POST, &path, Some(KEY), Some(&body)).await }
    };
    let due_in = |hours: i64| {
        let state = state.clone();
        async move {
            previews::cleanup(&state, now + hours * 3600, true)
                .await
                .unwrap()
                .previews
        }
    };
    assert_eq!(due_in(2).await.len(), 1, "due after its hour");

    // a week from now: no longer due in 2 hours, due after the week
    let r = extend(&pv.name, 7 * 86400).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let week: ExtendResponse = serde_json::from_str(&r.body).unwrap();
    assert!(week.extended);
    assert_eq!(week.preview, "pr-4");
    assert!(due_in(2).await.is_empty(), "extended, so not due yet");
    assert_eq!(due_in(7 * 24 + 1).await.len(), 1);

    // asking for less than it has changes nothing and says so
    let r = extend(&pv.name, 86400).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let day: ExtendResponse = serde_json::from_str(&r.body).unwrap();
    assert!(!day.extended);
    assert_eq!(day.expires_at, week.expires_at);
    assert!(due_in(2 * 24).await.is_empty());

    // a later push with a shorter lifetime keeps the extension too
    state
        .store
        .set_preview_expiry(&pv.name, now + 3600)
        .unwrap();
    assert!(
        due_in(2 * 24).await.is_empty(),
        "a push cut the extension short"
    );

    // production has no expiry, out-of-range lengths and unknown names are refused
    let refused = |r: &Reply| {
        serde_json::from_str::<ErrorResponse>(&r.body)
            .unwrap()
            .error
            .code
    };
    let r = extend("shop", 86400).await;
    assert_eq!((r.status, refused(&r).as_str()), (400, code::BAD_REQUEST));
    for secs in [0, 31 * 86400] {
        let r = extend(&pv.name, secs).await;
        assert_eq!(
            (r.status, refused(&r).as_str()),
            (400, code::BAD_REQUEST),
            "{secs}"
        );
    }
    assert_eq!(extend("shop--pr-404", 86400).await.status, 404);

    // the activity feed has the one real extension, under the app and among its changes
    let r = call(
        api,
        Method::GET,
        "/v1/audit?app=shop&kind=apps",
        Some(KEY),
        None,
    )
    .await;
    let feed: AuditResponse = serde_json::from_str(&r.body).unwrap();
    let ext: Vec<_> = feed
        .entries
        .iter()
        .filter(|e| e.action == "extend")
        .collect();
    assert_eq!(ext.len(), 1, "{:#?}", feed.entries);
    assert_eq!(ext[0].target, pv.name);
    assert_eq!(ext[0].detail, format!("until {}", week.expires_at));
}
