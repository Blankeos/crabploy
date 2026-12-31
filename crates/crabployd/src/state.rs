//! Shared daemon state.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use crabploy_proxy::router::Router;
use crabploy_proxy::tls::CertStore;

use crate::config::Config;
use crate::docker::Docker;
use crate::store::Store;

pub struct State {
    pub cfg: Config,
    pub store: Store,
    pub docker: Docker,
    pub router: Arc<Router>,
    pub certs: Arc<CertStore>,
    pub accounts: crate::accounts::Accounts,
    /// Google sign-in in progress and the provider's keys (ADR 0032).
    pub oidc: crate::oidc::Oidc,
    /// The sign-in providers from `server.env` (ADR 0039), read again when the file changes.
    pub signin: crate::server_env::Live,
    /// The GitHub App, webhook work and setups in progress (ADR 0037).
    pub github: crate::github::Github,
    deploying: Mutex<HashSet<String>>,
    /// Woken when a preview is created or its expiry moves, so the scheduler re-arms.
    pub preview_wake: tokio::sync::Notify,
    /// Woken when the backup settings change, so the backup timer re-arms.
    pub backup_wake: tokio::sync::Notify,
    /// One backup, verify or restore at a time.
    pub backup_lock: Arc<tokio::sync::Mutex<()>>,
    /// Seconds added to the system clock. Always 0 in production; tests move it to check expiry
    /// and grace periods without waiting.
    clock_offset: std::sync::atomic::AtomicI64,
    /// One image build at a time on the whole server (ADR 0028): a build must not starve the
    /// apps that are serving. Deploys that need a build wait here, in the order they came.
    pub build_slot: tokio::sync::Semaphore,
    /// Which apps are building or waiting for the build slot (`building`, `queued`).
    pub build_state: Mutex<std::collections::BTreeMap<String, &'static str>>,
    /// The clean-up (ADR 0047) holds this alone while it removes things; every deploy holds a
    /// share from its pull to its last step. So an image is never removed under a deploy, and a
    /// deploy that starts meanwhile waits.
    pub clean_gate: Arc<tokio::sync::RwLock<()>>,
    /// Where the running clean-up is, and since when.
    pub clean_progress: Mutex<Option<(crabploy_types::CleanProgress, std::time::Instant)>>,
    /// Woken when the daily clean-up is turned on or off.
    pub clean_wake: tokio::sync::Notify,
    /// The latest long-running job (a backup run, a verify or a restore).
    pub job: Mutex<Option<JobState>>,
    /// What the server last heard about the newest release (ADR 0036).
    pub release: Mutex<crate::upgrade::ReleaseCheck>,
    /// The last 24 hours of CPU and memory, a point a minute (ADR 0035, v3).
    pub metrics: crate::metrics::Metrics,
    /// A secret the proxy adds to every request it forwards to the API (new each start, never
    /// stored). The API takes the client address from `X-Forwarded-For` only on requests that
    /// carry it, so nothing else on the server can claim an address.
    pub proxy_token: String,
    /// The certificate status board of the renewal loop, once TLS is on: the alerts read it for
    /// failing renewals (ADR 0042).
    pub cert_board: std::sync::OnceLock<Arc<crabploy_proxy::acme::CertStatusBoard>>,
    /// Alert emails sent this hour (`(hour, count)`): a storm of problems cannot flood inboxes.
    pub alert_budget: Mutex<(i64, u32)>,
}

/// A long operation the client polls (`GET /v1/jobs/{id}`). The identity of a restore never
/// appears here: only progress lines and the result.
pub struct JobState {
    pub id: String,
    pub kind: String,
    pub running: bool,
    pub progress: Vec<String>,
    pub error: Option<String>,
    pub backup: Option<crabploy_types::BackupRunResponse>,
    pub verify: Option<crabploy_types::BackupVerifyResponse>,
    pub restore: Option<crabploy_types::RestoreResponse>,
}

/// Held while an app is being deployed, so a second deploy of the same app is rejected (409).
pub struct DeployGuard {
    state: Arc<State>,
    app: String,
}

impl Drop for DeployGuard {
    fn drop(&mut self) {
        self.state.deploying.lock().expect("lock").remove(&self.app);
    }
}

impl State {
    pub fn new(
        cfg: Config,
        store: Store,
        docker: Docker,
        router: Arc<Router>,
        certs: Arc<CertStore>,
    ) -> Arc<Self> {
        let github = crate::github::Github::new(&cfg.github_api_url);
        let signin = crate::server_env::Live::new(cfg.env_path.clone());
        Arc::new(Self {
            github,
            cfg,
            store,
            docker,
            router,
            certs,
            accounts: crate::accounts::Accounts::new(),
            oidc: crate::oidc::Oidc::new(),
            signin,
            deploying: Mutex::new(HashSet::new()),
            preview_wake: tokio::sync::Notify::new(),
            backup_wake: tokio::sync::Notify::new(),
            backup_lock: Default::default(),
            job: Mutex::new(None),
            build_slot: tokio::sync::Semaphore::new(1),
            build_state: Mutex::new(std::collections::BTreeMap::new()),
            clean_gate: Default::default(),
            clean_progress: Default::default(),
            clean_wake: tokio::sync::Notify::new(),
            clock_offset: std::sync::atomic::AtomicI64::new(0),
            release: Mutex::new(Default::default()),
            metrics: Default::default(),
            proxy_token: crate::util::random_hex(32),
            cert_board: std::sync::OnceLock::new(),
            alert_budget: Mutex::new((0, 0)),
        })
    }

    /// The daemon's idea of "now" (unix seconds): the system clock plus the test offset.
    pub fn now(&self) -> i64 {
        crate::util::now_secs() + self.clock_offset.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Move the daemon's clock forward (tests only).
    pub fn advance_clock(&self, secs: i64) {
        self.clock_offset
            .fetch_add(secs, std::sync::atomic::Ordering::Relaxed);
    }

    /// How many deploys and builds are running or waiting right now.
    pub fn busy(&self) -> usize {
        self.deploying.lock().expect("lock").len() + self.build_state.lock().expect("lock").len()
    }

    /// `None` when another deploy of this app is already running.
    /// Is a deploy, restart or rollback of this app running now?
    pub fn is_deploying(&self, app: &str) -> bool {
        self.deploying.lock().expect("lock").contains(app)
    }

    pub fn try_lock_app(self: &Arc<Self>, app: &str) -> Option<DeployGuard> {
        let mut set = self.deploying.lock().expect("lock");
        if !set.insert(app.to_owned()) {
            return None;
        }
        Some(DeployGuard {
            state: self.clone(),
            app: app.to_owned(),
        })
    }

    /// The hostname for `domain = "auto"`, or why there is none.
    pub fn generated_domain(&self, app: &str) -> Result<String, String> {
        let ip = self.cfg.public_ip.ok_or_else(|| {
            "this server has no public_ip, so it cannot generate a domain. Set public_ip in /etc/crabploy/server.toml (or re-run the server installer with --public-ip) and restart, or give the app a domain".to_string()
        })?;
        let v4 = crate::wildcard_dns::check_public_ip(ip)?;
        Ok(crate::wildcard_dns::generated_host(app, v4))
    }

    /// Public URL of an app: https when TLS is on, else http (with the port if it is not 80).
    pub fn url_for(&self, domain: &str) -> String {
        if self.cfg.tls {
            let port = self.cfg.https_listen.port();
            if port == 443 {
                format!("https://{domain}")
            } else {
                format!("https://{domain}:{port}")
            }
        } else {
            let port = self.cfg.http_listen.port();
            if port == 80 {
                format!("http://{domain}")
            } else {
                format!("http://{domain}:{port}")
            }
        }
    }
}
