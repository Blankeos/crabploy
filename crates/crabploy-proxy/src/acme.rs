//! ACME (HTTP-01) issuing and renewal without restart (ADR 0012 proof 1).
//!
//! Rules we keep, from ADR 0021:
//! - issue only for hosts the router serves (never for a random name),
//! - one cert per host, swapped atomically into the `CertStore`,
//! - renew when about a third of the lifetime is left.

use std::collections::BTreeMap;
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use instant_acme::{
    Account, AccountCredentials, ChallengeType, Identifier, NewAccount, NewOrder, OrderStatus,
    RetryPolicy,
};

use serde::Serialize;

use crate::router::Router;
use crate::server::Challenges;
use crate::tls::{CertEntry, CertStore};

pub struct AcmeConfig {
    pub directory_url: String,
    /// Extra trusted root for the ACME server itself (Pebble's test CA). None = public roots.
    pub root_pem: Option<PathBuf>,
    /// Optional contact for Let's Encrypt (expiry notices).
    pub contact_email: Option<String>,
    /// Where the account key lives, so restarts reuse the account.
    pub state_dir: PathBuf,
    /// Renew when less than this fraction of the lifetime is left.
    pub renew_fraction: f64,
    /// Wait this long before retrying a failed issuance (rate limits are real).
    pub retry_after: Duration,
}

pub struct Acme {
    cfg: AcmeConfig,
    challenges: Challenges,
    account: tokio::sync::OnceCell<Account>,
    board: Arc<CertStatusBoard>,
}

impl Acme {
    pub fn new(cfg: AcmeConfig, challenges: Challenges) -> Arc<Self> {
        Arc::new(Self {
            cfg,
            challenges,
            account: tokio::sync::OnceCell::new(),
            board: Arc::new(CertStatusBoard::default()),
        })
    }

    /// Per-host certificate state, for `status`. Shared with the renewal loop.
    pub fn board(&self) -> Arc<CertStatusBoard> {
        self.board.clone()
    }

    async fn account(&self) -> Result<&Account, String> {
        self.account
            .get_or_try_init(|| async {
                let builder = match &self.cfg.root_pem {
                    Some(p) => Account::builder_with_root(p),
                    None => Account::builder(),
                }
                .map_err(|e| e.to_string())?;
                let creds_path = self.cfg.state_dir.join("acme-account.json");
                if let Ok(raw) = std::fs::read(&creds_path) {
                    let creds: AccountCredentials =
                        serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
                    return builder
                        .from_credentials(creds)
                        .await
                        .map_err(|e| e.to_string());
                }
                let contact = self
                    .cfg
                    .contact_email
                    .as_ref()
                    .map(|e| format!("mailto:{e}"));
                let contacts: Vec<&str> = contact.iter().map(String::as_str).collect();
                let new_account = |contacts: &[&str]| {
                    let contacts: Vec<String> = contacts.iter().map(|c| c.to_string()).collect();
                    let dir = self.cfg.directory_url.clone();
                    let root = self.cfg.root_pem.clone();
                    async move {
                        let builder = match &root {
                            Some(p) => Account::builder_with_root(p),
                            None => Account::builder(),
                        }
                        .map_err(|e| e.to_string())?;
                        let refs: Vec<&str> = contacts.iter().map(String::as_str).collect();
                        builder
                            .create(
                                &NewAccount {
                                    contact: &refs,
                                    terms_of_service_agreed: true,
                                    only_return_existing: false,
                                },
                                dir,
                                None,
                            )
                            .await
                            .map_err(|e| e.to_string())
                    }
                };
                let (account, creds) = match new_account(&contacts).await {
                    Ok(v) => v,
                    // A refused contact address must not block HTTPS: register without one.
                    Err(e)
                        if !contacts.is_empty()
                            && classify_failure(&e) == FailureKind::InvalidContact =>
                    {
                        self.board.set_account_note(Some(format!(
                            "the ACME server refused the contact address, so the account was created without one (no expiry notices): {e}"
                        )));
                        eprintln!("acme: contact address refused, registering without one: {e}");
                        new_account(&[]).await?
                    }
                    Err(e) => return Err(e),
                };
                std::fs::create_dir_all(&self.cfg.state_dir).map_err(|e| e.to_string())?;
                // The account key can order certificates for us: private (0600) from the moment
                // the file exists, not chmodded after it was written.
                {
                    use std::io::Write;
                    let mut o = std::fs::OpenOptions::new();
                    o.write(true).create(true).truncate(true);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        o.mode(0o600);
                    }
                    let mut f = o.open(&creds_path).map_err(|e| e.to_string())?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        f.set_permissions(std::fs::Permissions::from_mode(0o600))
                            .map_err(|e| e.to_string())?;
                    }
                    f.write_all(&serde_json::to_vec(&creds).map_err(|e| e.to_string())?)
                        .map_err(|e| e.to_string())?;
                }
                Ok(account)
            })
            .await
    }

    /// Get a fresh certificate for `host` via HTTP-01. Returns (chain PEM, key PEM).
    pub async fn issue(&self, host: &str) -> Result<(String, String), String> {
        let account = self.account().await?;
        let ids = [Identifier::Dns(host.to_owned())];
        let mut order = account
            .new_order(&NewOrder::new(&ids))
            .await
            .map_err(|e| e.to_string())?;

        let mut tokens = Vec::new();
        let mut authzs = order.authorizations();
        while let Some(authz) = authzs.next().await {
            let mut authz = authz.map_err(|e| e.to_string())?;
            match authz.status {
                instant_acme::AuthorizationStatus::Pending => {}
                instant_acme::AuthorizationStatus::Valid => continue,
                other => return Err(format!("authorization is {other:?}")),
            }
            let mut ch = authz
                .challenge(ChallengeType::Http01)
                .ok_or("the ACME server offers no HTTP-01 challenge")?;
            let key_auth = ch.key_authorization().as_str().to_owned();
            self.challenges
                .write()
                .expect("lock")
                .insert(ch.token.clone(), key_auth);
            tokens.push(ch.token.clone());
            ch.set_ready().await.map_err(|e| e.to_string())?;
        }

        let result = async {
            let status = order
                .poll_ready(&RetryPolicy::default())
                .await
                .map_err(|e| e.to_string())?;
            if status != OrderStatus::Ready {
                return Err(format!("order is {status:?}, not ready"));
            }
            let key_pem = order.finalize().await.map_err(|e| e.to_string())?;
            let chain = order
                .poll_certificate(&RetryPolicy::default())
                .await
                .map_err(|e| e.to_string())?;
            Ok((chain, key_pem))
        }
        .await;

        let mut map = self.challenges.write().expect("lock");
        for t in tokens {
            map.remove(&t);
        }
        result
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// Failure classification and retry timing
// ---------------------------------------------------------------------------------------------

/// Why an issuance failed, as far as the error text tells us. Drives the retry delay and the
/// hint shown to the operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    /// The CA is limiting us (too many certificates or failed validations).
    RateLimited,
    /// The CA refused the account contact address.
    InvalidContact,
    /// The CA could not reach us or resolve the name (DNS record or port 80 not ready).
    Unreachable,
    Other,
}

pub fn classify_failure(err: &str) -> FailureKind {
    let e = err.to_ascii_lowercase();
    if e.contains("ratelimited") || e.contains("rate limit") || e.contains("too many") {
        FailureKind::RateLimited
    } else if e.contains("invalidcontact")
        || e.contains("contact email")
        || e.contains("contact") && e.contains("invalid")
    {
        FailureKind::InvalidContact
    } else if e.contains("acme:error:connection")
        || e.contains("acme:error:dns")
        || e.contains("no valid ip addresses")
        || e.contains("timeout during connect")
        || e.contains("connection refused")
        || e.contains("nxdomain")
        || e.contains("authorization is invalid")
    {
        FailureKind::Unreachable
    } else {
        FailureKind::Other
    }
}

/// One line telling the operator what to check.
pub fn failure_hint(kind: FailureKind) -> &'static str {
    match kind {
        FailureKind::RateLimited => {
            "the certificate authority is rate limiting this domain; retrying slowly. A shared generated domain can hit this when many people use it."
        }
        FailureKind::InvalidContact => {
            "the certificate authority refused the contact address; use a real address with --email"
        }
        FailureKind::Unreachable => {
            "the certificate authority could not validate the name: check that its DNS record points to this server and that port 80 is reachable from the internet"
        }
        FailureKind::Other => "see the daemon log for the full error",
    }
}

const RETRY_CAP: Duration = Duration::from_secs(6 * 3600);
const RATE_LIMIT_FLOOR: Duration = Duration::from_secs(3600);

/// Delay before the next attempt for a host: exponential from `base`, capped at six hours, never
/// shorter than an hour for a rate limit, plus up to 10% spread (derived from the host name and
/// attempt number, so a fleet of hosts does not retry in lockstep).
pub fn retry_delay(base: Duration, failures: u32, kind: FailureKind, host: &str) -> Duration {
    let shift = failures.saturating_sub(1).min(16);
    let mut d = base.saturating_mul(1u32 << shift).min(RETRY_CAP);
    if kind == FailureKind::RateLimited {
        d = d.max(RATE_LIMIT_FLOOR);
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (host, failures).hash(&mut h);
    let spread = (h.finish() % 1000) as f64 / 1000.0 * 0.10;
    d + d.mul_f64(spread)
}

// ---------------------------------------------------------------------------------------------
// Certificate status board (what `crabploy status` shows)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CertState {
    /// Known host, no certificate yet, first attempt not made or in progress.
    Pending,
    Issued {
        not_after: i64,
        serial: String,
    },
    /// Issuance failed. `next_retry_at` is a unix timestamp.
    Failing {
        failures: u32,
        kind: FailureKind,
        error: String,
        hint: String,
        next_retry_at: i64,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HostCert {
    pub host: String,
    #[serde(flatten)]
    pub state: CertState,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CertSnapshot {
    /// Set when the account had to be created without the contact address.
    pub account_note: Option<String>,
    pub hosts: Vec<HostCert>,
}

#[derive(Default)]
pub struct CertStatusBoard {
    hosts: Mutex<BTreeMap<String, CertState>>,
    account_note: Mutex<Option<String>>,
}

impl CertStatusBoard {
    pub fn set(&self, host: &str, state: CertState) {
        self.hosts
            .lock()
            .expect("lock")
            .insert(host.to_owned(), state);
    }

    fn mark_pending_if_new(&self, host: &str) {
        self.hosts
            .lock()
            .expect("lock")
            .entry(host.to_owned())
            .or_insert(CertState::Pending);
    }

    fn retain_only(&self, hosts: &[String]) {
        self.hosts
            .lock()
            .expect("lock")
            .retain(|h, _| hosts.contains(h));
    }

    pub fn set_account_note(&self, note: Option<String>) {
        *self.account_note.lock().expect("lock") = note;
    }

    pub fn get(&self, host: &str) -> Option<CertState> {
        self.hosts.lock().expect("lock").get(host).cloned()
    }

    pub fn snapshot(&self) -> CertSnapshot {
        CertSnapshot {
            account_note: self.account_note.lock().expect("lock").clone(),
            hosts: self
                .hosts
                .lock()
                .expect("lock")
                .iter()
                .map(|(host, state)| HostCert {
                    host: host.clone(),
                    state: state.clone(),
                })
                .collect(),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Renewal loop
// ---------------------------------------------------------------------------------------------

/// Something that can produce (chain PEM, key PEM) for a host. `Acme` is the real one; tests
/// use a fake.
pub trait Issuer: Send + Sync + 'static {
    fn issue(&self, host: &str) -> impl Future<Output = Result<(String, String), String>> + Send;
}

impl Issuer for Acme {
    fn issue(&self, host: &str) -> impl Future<Output = Result<(String, String), String>> + Send {
        Acme::issue(self, host)
    }
}

pub struct RenewPolicy {
    /// Renew when less than this fraction of the lifetime is left.
    pub renew_fraction: f64,
    /// First retry delay after a failure; doubles per consecutive failure (see `retry_delay`).
    pub retry_base: Duration,
}

/// Keep every routed host supplied with a valid cert, forever, without restarts.
/// Sleeps until the next cert is due (or a new host appears, checked every `poll`).
pub async fn renew_loop(
    acme: Arc<Acme>,
    router: Arc<Router>,
    store: Arc<CertStore>,
    poll: Duration,
) {
    let policy = RenewPolicy {
        renew_fraction: acme.cfg.renew_fraction,
        retry_base: acme.cfg.retry_after,
    };
    let board = acme.board();
    renew_loop_with(acme, policy, router, store, board, poll).await
}

pub async fn renew_loop_with<I: Issuer>(
    issuer: Arc<I>,
    policy: RenewPolicy,
    router: Arc<Router>,
    store: Arc<CertStore>,
    board: Arc<CertStatusBoard>,
    poll: Duration,
) {
    struct Failing {
        count: u32,
        retry_at: tokio::time::Instant,
    }
    let mut failing: std::collections::HashMap<String, Failing> = Default::default();
    loop {
        let mut sleep_for = poll.as_secs() as i64;
        let hosts = router.hosts();
        board.retain_only(&hosts);
        failing.retain(|h, _| hosts.contains(h));
        for host in hosts {
            let due = match store.get(&host) {
                None => {
                    board.mark_pending_if_new(&host);
                    true
                }
                Some(e) => {
                    if !matches!(board.get(&host), Some(CertState::Failing { .. })) {
                        board.set(
                            &host,
                            CertState::Issued {
                                not_after: e.not_after,
                                serial: e.serial_hex.clone(),
                            },
                        );
                    }
                    let left = e.secs_until_due(now(), policy.renew_fraction);
                    sleep_for = sleep_for.min(left.max(1));
                    left == 0
                }
            };
            if !due {
                continue;
            }
            if let Some(f) = failing.get(&host) {
                let wait = f
                    .retry_at
                    .saturating_duration_since(tokio::time::Instant::now());
                if !wait.is_zero() {
                    sleep_for = sleep_for.min(wait.as_secs().max(1) as i64);
                    continue;
                }
            }
            match issuer
                .issue(&host)
                .await
                .and_then(|(chain, key)| CertEntry::from_pem(&chain, &key))
            {
                Ok(entry) => {
                    eprintln!(
                        "acme: {host}: certificate serial {} installed (not_after={})",
                        entry.serial_hex, entry.not_after
                    );
                    sleep_for =
                        sleep_for.min(entry.secs_until_due(now(), policy.renew_fraction).max(1));
                    board.set(
                        &host,
                        CertState::Issued {
                            not_after: entry.not_after,
                            serial: entry.serial_hex.clone(),
                        },
                    );
                    store.put(&host, entry);
                    failing.remove(&host);
                }
                Err(e) => {
                    let kind = classify_failure(&e);
                    let count = failing.get(&host).map_or(0, |f| f.count) + 1;
                    let delay = retry_delay(policy.retry_base, count, kind, &host);
                    eprintln!(
                        "acme: {host}: issuing failed (attempt {count}, {kind:?}), retrying in {}s: {e}",
                        delay.as_secs()
                    );
                    sleep_for = sleep_for.min(delay.as_secs().max(1) as i64);
                    board.set(
                        &host,
                        CertState::Failing {
                            failures: count,
                            kind,
                            error: e,
                            hint: failure_hint(kind).to_owned(),
                            next_retry_at: now() + delay.as_secs() as i64,
                        },
                    );
                    failing.insert(
                        host.clone(),
                        Failing {
                            count,
                            retry_at: tokio::time::Instant::now() + delay,
                        },
                    );
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(
            sleep_for.clamp(1, poll.as_secs().max(1) as i64) as u64,
        ))
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_classified_from_the_error_text() {
        use FailureKind::*;
        let cases = [
            (
                "urn:ietf:params:acme:error:rateLimited: too many certificates",
                RateLimited,
            ),
            ("HTTP 429 Too Many Requests", RateLimited),
            (
                "urn:ietf:params:acme:error:invalidContact: invalid contact",
                InvalidContact,
            ),
            (
                "Error creating new account :: contact email has forbidden domain",
                InvalidContact,
            ),
            (
                "urn:ietf:params:acme:error:connection: Timeout during connect",
                Unreachable,
            ),
            (
                "urn:ietf:params:acme:error:dns: NXDOMAIN looking up A for x.test",
                Unreachable,
            ),
            ("authorization is Invalid", Unreachable),
            ("something unexpected", Other),
        ];
        for (text, want) in cases {
            assert_eq!(classify_failure(text), want, "{text}");
        }
    }

    #[test]
    fn retry_delay_backs_off_is_capped_and_respects_rate_limits() {
        let base = Duration::from_secs(300);
        let d = |n, k| retry_delay(base, n, k, "a.test");
        // Doubles (within the 10% spread), then caps at six hours (+ spread).
        assert!(d(1, FailureKind::Other) >= Duration::from_secs(300));
        assert!(d(1, FailureKind::Other) <= Duration::from_secs(330));
        assert!(d(2, FailureKind::Other) >= Duration::from_secs(600));
        assert!(d(3, FailureKind::Other) >= Duration::from_secs(1200));
        assert!(d(40, FailureKind::Other) <= RETRY_CAP + RETRY_CAP / 10);
        assert!(d(40, FailureKind::Other) >= RETRY_CAP);
        // A rate limit never retries sooner than an hour, even on the first failure.
        assert!(d(1, FailureKind::RateLimited) >= RATE_LIMIT_FLOOR);
        // Hosts spread out: not every host gets the same delay.
        let a = retry_delay(base, 2, FailureKind::Other, "a.test");
        let b = retry_delay(base, 2, FailureKind::Other, "b.test");
        let c = retry_delay(base, 2, FailureKind::Other, "c.test");
        assert!(a != b || b != c);
    }
}
