//! ACME (HTTP-01) issuing and renewal without restart (ADR 0012 proof 1).
//!
//! Rules we keep, from ADR 0021:
//! - issue only for hosts the router serves (never for a random name),
//! - one cert per host, swapped atomically into the `CertStore`,
//! - renew when about a third of the lifetime is left.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use instant_acme::{
    Account, AccountCredentials, ChallengeType, Identifier, NewAccount, NewOrder, OrderStatus,
    RetryPolicy,
};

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
}

impl Acme {
    pub fn new(cfg: AcmeConfig, challenges: Challenges) -> Arc<Self> {
        Arc::new(Self {
            cfg,
            challenges,
            account: tokio::sync::OnceCell::new(),
        })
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
                let (account, creds) = builder
                    .create(
                        &NewAccount {
                            contact: &contacts,
                            terms_of_service_agreed: true,
                            only_return_existing: false,
                        },
                        self.cfg.directory_url.clone(),
                        None,
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                std::fs::create_dir_all(&self.cfg.state_dir).map_err(|e| e.to_string())?;
                std::fs::write(
                    &creds_path,
                    serde_json::to_vec(&creds).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string())?;
                // The account key can order certificates for us: keep it private.
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(
                        &creds_path,
                        std::fs::Permissions::from_mode(0o600),
                    );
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

/// Keep every routed host supplied with a valid cert, forever, without restarts.
/// Sleeps until the next cert is due (or a new host appears, checked every `poll`).
pub async fn renew_loop(
    acme: Arc<Acme>,
    router: Arc<Router>,
    store: Arc<CertStore>,
    poll: Duration,
) {
    let mut next_try: std::collections::HashMap<String, tokio::time::Instant> = Default::default();
    loop {
        let mut sleep_for = poll.as_secs() as i64;
        for host in router.hosts() {
            let due = match store.get(&host) {
                None => true,
                Some(e) => {
                    let left = e.secs_until_due(now(), acme.cfg.renew_fraction);
                    sleep_for = sleep_for.min(left.max(1));
                    left == 0
                }
            };
            if !due {
                continue;
            }
            if next_try
                .get(&host)
                .is_some_and(|t| *t > tokio::time::Instant::now())
            {
                continue;
            }
            match acme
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
                        sleep_for.min(entry.secs_until_due(now(), acme.cfg.renew_fraction).max(1));
                    store.put(&host, entry);
                    next_try.remove(&host);
                }
                Err(e) => {
                    eprintln!("acme: {host}: issuing failed: {e}");
                    next_try.insert(
                        host.clone(),
                        tokio::time::Instant::now() + acme.cfg.retry_after,
                    );
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(
            sleep_for.clamp(1, poll.as_secs() as i64) as u64,
        ))
        .await;
    }
}
