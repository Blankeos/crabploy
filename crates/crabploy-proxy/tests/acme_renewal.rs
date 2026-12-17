//! Renewal loop behavior without a CA: a scripted issuer stands in for Let's Encrypt, and
//! tokio's paused clock stands in for waiting. The real ACME exchange is covered against
//! Pebble (see `scripts/prove-acme.sh` and the daemon's `tls_pebble` test).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crabploy_proxy::acme::{
    renew_loop_with, CertState, CertStatusBoard, FailureKind, Issuer, RenewPolicy,
};
use crabploy_proxy::router::Router;
use crabploy_proxy::tls::CertStore;

/// Returns the scripted results in order, then succeeds with a fresh self-signed cert.
struct Scripted {
    script: Mutex<VecDeque<Result<(), String>>>,
    calls: AtomicUsize,
    hosts: Mutex<Vec<String>>,
}

impl Scripted {
    fn new(script: Vec<Result<(), String>>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
            calls: AtomicUsize::new(0),
            hosts: Mutex::new(vec![]),
        })
    }
}

impl Issuer for Scripted {
    fn issue(
        &self,
        host: &str,
    ) -> impl std::future::Future<Output = Result<(String, String), String>> + Send {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.hosts.lock().unwrap().push(host.to_owned());
        let next = self.script.lock().unwrap().pop_front().unwrap_or(Ok(()));
        let host = host.to_owned();
        async move {
            next?;
            let ck = rcgen::generate_simple_self_signed(vec![host]).unwrap();
            Ok((ck.cert.pem(), ck.signing_key.serialize_pem()))
        }
    }
}

fn setup() -> (Arc<Router>, Arc<CertStore>, Arc<CertStatusBoard>) {
    let router = Arc::new(Router::new());
    router.restore("a.test", "127.0.0.1:9".parse().unwrap());
    (
        router,
        CertStore::new(),
        Arc::new(CertStatusBoard::default()),
    )
}

fn spawn_loop(
    issuer: Arc<Scripted>,
    router: Arc<Router>,
    store: Arc<CertStore>,
    board: Arc<CertStatusBoard>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(renew_loop_with(
        issuer,
        RenewPolicy {
            renew_fraction: 1.0 / 3.0,
            retry_base: Duration::from_secs(300),
        },
        router,
        store,
        board,
        Duration::from_secs(30),
    ))
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

#[tokio::test(start_paused = true)]
async fn failures_are_reported_with_a_reason_a_hint_and_a_retry_time_then_recover() {
    let (router, store, board) = setup();
    let issuer = Scripted::new(vec![
        Err("urn:ietf:params:acme:error:connection: Timeout during connect".into()),
        Err("urn:ietf:params:acme:error:rateLimited: too many certificates".into()),
    ]);
    let h = spawn_loop(issuer.clone(), router, store.clone(), board.clone());

    // First attempt fails: unreachable.
    tokio::time::sleep(Duration::from_secs(5)).await;
    match board.get("a.test").unwrap() {
        CertState::Failing {
            failures,
            kind,
            hint,
            next_retry_at,
            ..
        } => {
            assert_eq!(failures, 1);
            assert_eq!(kind, FailureKind::Unreachable);
            assert!(hint.contains("DNS") && hint.contains("port 80"), "{hint}");
            // The wall clock is real while the loop's clock is paused: allow for tiny drift.
            assert!(
                next_retry_at >= unix_now() + 290,
                "retries are not immediate"
            );
        }
        other => panic!("expected Failing, got {other:?}"),
    }
    assert!(store.get("a.test").is_none(), "no certificate yet");

    // Second attempt (after the backoff) is a rate limit: slower retry, at least an hour.
    tokio::time::sleep(Duration::from_secs(400)).await;
    match board.get("a.test").unwrap() {
        CertState::Failing {
            failures,
            kind,
            next_retry_at,
            ..
        } => {
            assert_eq!(failures, 2);
            assert_eq!(kind, FailureKind::RateLimited);
            assert!(
                next_retry_at >= unix_now() + 3500,
                "rate limits wait about an hour or more"
            );
        }
        other => panic!("expected Failing, got {other:?}"),
    }
    assert_eq!(
        issuer.calls.load(Ordering::SeqCst),
        2,
        "no hammering in between"
    );

    // After the wait the third attempt succeeds and the status becomes Issued.
    tokio::time::sleep(Duration::from_secs(4 * 3600)).await;
    assert!(
        matches!(board.get("a.test"), Some(CertState::Issued { .. })),
        "{:?}",
        board.get("a.test")
    );
    assert!(store.get("a.test").is_some());
    h.abort();
}

#[tokio::test(start_paused = true)]
async fn retries_never_hammer_the_ca() {
    let (router, store, board) = setup();
    let script = (0..50)
        .map(|_| Err("something broke".to_string()))
        .collect();
    let issuer = Scripted::new(script);
    let h = spawn_loop(issuer.clone(), router, store, board);
    // Ten simulated minutes of constant failure with a 5 minute base delay.
    tokio::time::sleep(Duration::from_secs(600)).await;
    let calls = issuer.calls.load(Ordering::SeqCst);
    assert!(
        calls <= 2,
        "expected at most 2 attempts in 10 minutes, saw {calls}"
    );
    h.abort();
}

#[tokio::test(start_paused = true)]
async fn only_hosts_the_router_serves_are_ever_requested_and_removed_hosts_leave_the_board() {
    let (router, store, board) = setup();
    router.restore("b.test", "127.0.0.1:9".parse().unwrap());
    let issuer = Scripted::new(vec![]);
    let h = spawn_loop(issuer.clone(), router.clone(), store, board.clone());
    tokio::time::sleep(Duration::from_secs(5)).await;
    let mut asked = issuer.hosts.lock().unwrap().clone();
    asked.sort();
    assert_eq!(asked, vec!["a.test".to_string(), "b.test".to_string()]);
    assert_eq!(board.snapshot().hosts.len(), 2);

    router.remove("b.test");
    tokio::time::sleep(Duration::from_secs(40)).await;
    let hosts: Vec<String> = board.snapshot().hosts.into_iter().map(|h| h.host).collect();
    assert_eq!(hosts, vec!["a.test".to_string()]);
    h.abort();
}

#[test]
fn the_status_snapshot_has_a_stable_json_shape() {
    let board = CertStatusBoard::default();
    board.set(
        "a.test",
        CertState::Issued {
            not_after: 1_900_000_000,
            serial: "ab12".into(),
        },
    );
    board.set(
        "b.test",
        CertState::Failing {
            failures: 3,
            kind: FailureKind::RateLimited,
            error: "too many".into(),
            hint: "slow down".into(),
            next_retry_at: 42,
        },
    );
    board.set("c.test", CertState::Pending);
    board.set_account_note(Some("registered without a contact".into()));
    let got = serde_json::to_value(board.snapshot()).unwrap();
    let want = serde_json::json!({
        "account_note": "registered without a contact",
        "hosts": [
            {"host": "a.test", "state": "issued", "not_after": 1_900_000_000, "serial": "ab12"},
            {"host": "b.test", "state": "failing", "failures": 3, "kind": "rate_limited",
             "error": "too many", "hint": "slow down", "next_retry_at": 42},
            {"host": "c.test", "state": "pending"}
        ]
    });
    assert_eq!(got, want);
}
