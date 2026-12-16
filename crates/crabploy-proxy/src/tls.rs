//! In-memory certificate store used as the rustls SNI resolver.
//! Certs are swapped atomically, so renewal needs no restart (ADR 0012 proof 1).
//! We never answer for a name that has no cert in the store, and the store only
//! ever gets certs for hosts the router knows (see `acme::renew_loop`).

use std::collections::HashMap;
use std::sync::Arc;

use arc_swap::ArcSwap;
use rustls::crypto::ring as ring_provider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;

pub struct CertEntry {
    pub key: Arc<CertifiedKey>,
    pub not_before: i64,
    pub not_after: i64,
    pub serial_hex: String,
}

impl CertEntry {
    pub fn from_pem(chain_pem: &str, key_pem: &str) -> Result<Self, String> {
        let chain: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut chain_pem.as_bytes())
            .collect::<Result<_, _>>()
            .map_err(|e| format!("bad certificate PEM: {e}"))?;
        let leaf = chain.first().ok_or("empty certificate chain")?;
        let (_, parsed) = x509_parser::parse_x509_certificate(leaf)
            .map_err(|e| format!("bad certificate: {e}"))?;
        let not_before = parsed.validity().not_before.timestamp();
        let not_after = parsed.validity().not_after.timestamp();
        let serial_hex = parsed.raw_serial_as_string();

        let key_der: PrivateKeyDer<'static> = rustls_pemfile::private_key(&mut key_pem.as_bytes())
            .map_err(|e| format!("bad key PEM: {e}"))?
            .ok_or("no private key in PEM")?;
        let signing = ring_provider::sign::any_supported_type(&key_der)
            .map_err(|e| format!("unsupported key: {e}"))?;
        Ok(Self {
            key: Arc::new(CertifiedKey::new(chain, signing)),
            not_before,
            not_after,
            serial_hex,
        })
    }

    /// Time to renew once less than `fraction` of the lifetime is left
    /// (Let's Encrypt suggests renewing with about a third left).
    pub fn due_for_renewal(&self, now: i64, fraction: f64) -> bool {
        let lifetime = (self.not_after - self.not_before).max(1) as f64;
        ((self.not_after - now) as f64) < lifetime * fraction
    }

    /// Seconds from `now` until this cert becomes due.
    pub fn secs_until_due(&self, now: i64, fraction: f64) -> i64 {
        let lifetime = (self.not_after - self.not_before).max(1) as f64;
        let due_at = self.not_after as f64 - lifetime * fraction;
        (due_at - now as f64).ceil().max(0.0) as i64
    }
}

#[derive(Default)]
pub struct CertStore {
    entries: ArcSwap<HashMap<String, Arc<CertEntry>>>,
}

impl std::fmt::Debug for CertStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CertStore({} hosts)", self.entries.load().len())
    }
}

impl CertStore {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn put(&self, host: &str, entry: CertEntry) {
        let host = host.to_ascii_lowercase();
        let entry = Arc::new(entry);
        self.entries.rcu(|cur| {
            let mut next = HashMap::clone(cur);
            next.insert(host.clone(), entry.clone());
            next
        });
    }

    pub fn get(&self, host: &str) -> Option<Arc<CertEntry>> {
        self.entries.load().get(&host.to_ascii_lowercase()).cloned()
    }

    pub fn has(&self, host: &str) -> bool {
        self.get(host).is_some()
    }

    #[allow(deprecated)] // ring default_provider is flagged "no post-quantum"; we accept that to stay small (no aws-lc-rs, ADR 0020). Revisit later.
    pub fn server_config(self: &Arc<Self>) -> Arc<rustls::ServerConfig> {
        let provider = Arc::new(ring_provider::default_provider());
        let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("tls versions")
            .with_no_client_auth()
            .with_cert_resolver(self.clone());
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        Arc::new(cfg)
    }
}

impl ResolvesServerCert for CertStore {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        // No SNI, or a name we hold no cert for: refuse the handshake rather than
        // hand out someone else's certificate (ADR 0021: malicious / unknown SNI).
        let name = hello.server_name()?;
        self.get(name).map(|e| e.key.clone())
    }
}
