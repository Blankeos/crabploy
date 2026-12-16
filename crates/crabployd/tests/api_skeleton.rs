//! Task S1.3: the daemon skeleton. Health needs no token; everything else does; errors have
//! the agreed JSON shape.

mod common;

use common::*;
use crabploy_types::{ErrorResponse, HealthResponse};
use hyper::Method;

#[tokio::test]
async fn health_needs_no_token() {
    let addr = start_api(test_state(test_config(18080))).await;
    let r = call(addr, Method::GET, "/v1/health", None, None).await;
    assert_eq!(r.status, 200);
    let h: HealthResponse = serde_json::from_str(&r.body).unwrap();
    assert!(h.ok);
}

#[tokio::test]
async fn good_token_passes_bad_or_missing_gets_401_in_the_agreed_shape() {
    let addr = start_api(test_state(test_config(18080))).await;

    // good token: reaches the handler (not implemented yet = 404, but not 401)
    let ok = call(addr, Method::GET, "/v1/status", Some(KEY), None).await;
    assert_ne!(ok.status, 401, "{}", ok.body);

    for token in [None, Some("cb_wrong"), Some("")] {
        let r = call(addr, Method::GET, "/v1/status", token, None).await;
        assert_eq!(r.status, 401, "token {token:?}");
        let e: ErrorResponse = serde_json::from_str(&r.body).unwrap();
        assert!(!e.ok);
        assert_eq!(e.error.code, "unauthorized");
        assert!(e.error.hint.is_some());
    }
}

#[tokio::test]
async fn unknown_routes_are_404_json() {
    let addr = start_api(test_state(test_config(18080))).await;
    let r = call(addr, Method::GET, "/v1/nope", Some(KEY), None).await;
    assert_eq!(r.status, 404);
    let e: ErrorResponse = serde_json::from_str(&r.body).unwrap();
    assert_eq!(e.error.code, "not_found");
}

#[tokio::test]
async fn wrong_method_with_a_token_is_405_without_a_token_is_401() {
    let addr = start_api(test_state(test_config(18080))).await;
    assert_eq!(
        call(addr, Method::POST, "/v1/status", Some(KEY), None)
            .await
            .status,
        405
    );
    assert_eq!(
        call(addr, Method::POST, "/v1/status", None, None)
            .await
            .status,
        401
    );
}
