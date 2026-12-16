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
    deploying: Mutex<HashSet<String>>,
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
        Arc::new(Self {
            cfg,
            store,
            docker,
            router,
            certs,
            deploying: Mutex::new(HashSet::new()),
        })
    }

    /// `None` when another deploy of this app is already running.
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
