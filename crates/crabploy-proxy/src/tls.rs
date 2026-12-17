//! In-memory certificate store used as the rustls SNI resolver.
//! Certs are swapped atomically, so renewal needs no restart (ADR 0012 proof 1).
//! We never answer for a name that has no cert in the store, and the store only
//! ever gets certs for hosts the router knows (see `acme::renew_loop`).

use std::collections::HashMap;
use std::sync::Arc;

use arc_swap::ArcSwap;
use rustls::crypto::ring as ring_provider;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;

pub struct CertEntry {
    pub key: Arc<CertifiedKey>,
    pub not_before: i64,
    pub not_after: i64,
    pub serial_hex: String,
    /// The PEM text this entry was built from, kept so it can be saved to disk.
    pub pem: Option<(String, String)>,
}

impl CertEntry {
    pub fn from_pem(chain_pem: &str, key_pem: &str) -> Result<Self, String> {
        let chain: Vec<CertificateDer<'static>> =
            CertificateDer::pem_slice_iter(chain_pem.as_bytes())
                .collect::<Result<_, _>>()
                .map_err(|e| format!("bad certificate PEM: {e}"))?;
        let leaf = chain.first().ok_or("empty certificate chain")?;
        let (_, parsed) = x509_parser::parse_x509_certificate(leaf)
            .map_err(|e| format!("bad certificate: {e}"))?;
        let not_before = parsed.validity().not_before.timestamp();
        let not_after = parsed.validity().not_after.timestamp();
        let serial_hex = parsed.raw_serial_as_string();

        let key_der: PrivateKeyDer<'static> = PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
            .map_err(|e| format!("bad key PEM: {e}"))?;
        let signing = ring_provider::sign::any_supported_type(&key_der)
            .map_err(|e| format!("unsupported key: {e}"))?;
        Ok(Self {
            key: Arc::new(CertifiedKey::new(chain, signing)),
            not_before,
            not_after,
            serial_hex,
            pem: Some((chain_pem.to_owned(), key_pem.to_owned())),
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
    /// When set, every certificate is also written here (`<host>.crt` and `<host>.key`, mode
    /// 0600), so a restart reuses it instead of asking Let's Encrypt again (rate limits).
    dir: Option<std::path::PathBuf>,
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

    /// A store that persists to `dir` and starts with whatever certificates are already there.
    /// Unreadable or broken files are skipped (and reported), never fatal.
    pub fn with_dir(dir: &std::path::Path) -> (Arc<Self>, Vec<String>) {
        let store = Arc::new(Self {
            entries: ArcSwap::default(),
            dir: Some(dir.to_owned()),
        });
        let mut notes = Vec::new();
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let path = e.path();
                let Some(host) = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .and_then(|n| n.strip_suffix(".crt"))
                else {
                    continue;
                };
                let key_path = dir.join(format!("{host}.key"));
                match (
                    std::fs::read_to_string(&path),
                    std::fs::read_to_string(&key_path),
                ) {
                    (Ok(chain), Ok(key)) => match CertEntry::from_pem(&chain, &key) {
                        Ok(entry) => store.put_in_memory(host, entry),
                        Err(err) => notes.push(format!("skipped certificate for {host}: {err}")),
                    },
                    _ => notes.push(format!(
                        "skipped certificate for {host}: cannot read its files"
                    )),
                }
            }
        }
        (store, notes)
    }

    fn put_in_memory(&self, host: &str, entry: CertEntry) {
        let host = host.to_ascii_lowercase();
        let entry = Arc::new(entry);
        self.entries.rcu(|cur| {
            let mut next = HashMap::clone(cur);
            next.insert(host.clone(), entry.clone());
            next
        });
    }

    /// Install a certificate and, if this store persists, save it. Persisting happens first,
    /// so a crash right after never loses a certificate we just paid a rate-limit slot for.
    pub fn put(&self, host: &str, entry: CertEntry) {
        if let (Some(dir), Some((chain, key))) = (&self.dir, entry.pem.as_ref()) {
            let host_l = host.to_ascii_lowercase();
            let _ = std::fs::create_dir_all(dir);
            for (ext, text) in [("crt", chain), ("key", key)] {
                let path = dir.join(format!("{host_l}.{ext}"));
                let tmp = dir.join(format!("{host_l}.{ext}.tmp"));
                if write_private(&tmp, text.as_bytes()).is_ok() {
                    let _ = std::fs::rename(&tmp, &path);
                }
            }
        }
        self.put_in_memory(host, entry);
    }

    /// Forget a host (certificate and files), e.g. when its app is destroyed.
    pub fn remove(&self, host: &str) {
        let host = host.to_ascii_lowercase();
        self.entries.rcu(|cur| {
            let mut next = HashMap::clone(cur);
            next.remove(&host);
            next
        });
        if let Some(dir) = &self.dir {
            let _ = std::fs::remove_file(dir.join(format!("{host}.crt")));
            let _ = std::fs::remove_file(dir.join(format!("{host}.key")));
        }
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
        // HTTP/2 first, HTTP/1.1 for everything else (ADR 0012, task P2).
        cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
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

/// Write a new file that only its owner can read, from the moment it exists (a leftover from an
/// earlier crash is removed first, so its permissions are never reused).
fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let _ = std::fs::remove_file(path);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(path)?;
    f.write_all(data)?;
    f.sync_all()
}
