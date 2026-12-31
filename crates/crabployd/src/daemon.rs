//! Wiring: open the store, start the API, the proxy listeners and (with TLS) certificate
//! management, then wait for a signal.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use crabploy_proxy::acme::{renew_loop, Acme, AcmeConfig};
use crabploy_proxy::router::Router;
use crabploy_proxy::server::{serve_http, serve_https, HttpOpts};
use crabploy_proxy::tls::CertStore;
use tokio::net::TcpListener;

use crate::config::Config;
use crate::docker::Docker;
use crate::state::State;
use crate::store::Store;

/// After a failed issuance, wait this long before asking again: Let's Encrypt allows 5 failed
/// validations per host per hour (docs/spec/verified.md).
const ACME_RETRY: Duration = Duration::from_secs(15 * 60);
/// How often the renewal loop looks for new hosts without a certificate.
const ACME_POLL: Duration = Duration::from_secs(5);
/// Renew when a third of the lifetime is left (Let's Encrypt's suggestion).
const RENEW_FRACTION: f64 = 1.0 / 3.0;

/// `server.env` at start (ADR 0039): Google settings kept in the database by an older build move
/// into it, and a file the daemon cannot use is said plainly. It never stops the start: apps and
/// password sign-in keep working; the providers in a bad file stay off until it is fixed.
fn check_server_env(store: &Store, path: &std::path::Path) {
    let toml = path.with_file_name("server.toml");
    match crate::server_env::move_from_store(store, path, Some(&toml)) {
        Ok(true) => eprintln!(
            "crabployd: moved the Google sign-in settings from the database into {}",
            path.display()
        ),
        Ok(false) => {}
        Err(e) => eprintln!(
            "crabployd: could not move the Google sign-in settings into {}: {e}. They keep working from the database; `sudo crabployd auth ls` moves them.",
            path.display()
        ),
    }
    if let Err(e) = crate::server_env::read(path) {
        eprintln!("crabployd: {e}. Sign-in providers and email stay off until it is fixed (`sudo crabployd env ls` shows the file's state).");
    }
}

/// `verified_emails_only` needs a way to verify: email, or Google or GitHub sign-in (ADR 0042).
/// Without one it would lock out everyone but the Owner, so it stays off, and the log says why.
fn check_verified_only(state: &State) {
    if state.cfg.verified_emails_only && !crate::notify::can_verify(state) {
        eprintln!(
            "crabployd: verified_emails_only is on in server.toml, but nobody could verify an email here: set up email (SMTP_HOST and SMTP_FROM in server.env) or Google or GitHub sign-in. It stays off until then."
        );
    }
}

pub async fn run(cfg: Config) -> Result<(), String> {
    std::fs::create_dir_all(&cfg.data_dir)
        .map_err(|e| format!("cannot create {}: {e}", cfg.data_dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&cfg.data_dir, std::fs::Permissions::from_mode(0o700));
    }
    let store = Store::open(&cfg.db_path()).map_err(|e| e.to_string())?;
    if let Some(path) = &cfg.env_path {
        check_server_env(&store, path);
    }
    let docker = Docker::new(cfg.docker_socket.clone());
    // With TLS on, the API host (logins, tokens) is never served in clear text: plain HTTP gets a
    // redirect once its certificate exists, a 503 until then; HTTPS answers carry HSTS.
    let router = Arc::new(Router::with_opts(crabploy_proxy::router::RouterOpts {
        secure_hosts: if cfg.tls {
            vec![cfg.host.to_ascii_lowercase()]
        } else {
            Vec::new()
        },
        ..Default::default()
    }));
    let certs = if cfg.tls {
        let dir = cfg.certs_dir();
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let (certs, notes) = CertStore::with_dir(&dir);
        for n in notes {
            eprintln!("crabployd: {n}");
        }
        certs
    } else {
        CertStore::new()
    };
    let state = State::new(cfg.clone(), store, docker, router.clone(), certs.clone());

    if let Err(e) = state.docker.ping().await {
        eprintln!("crabployd: warning: {e}. Deploys will fail until Docker is reachable.");
    }

    // Put the apps that were live before a restart back behind the proxy, and clean up after a crash.
    // previews are behind a sign-in before any route comes back (ADR 0043)
    crate::preview_gate::start(&state);
    crate::build::clean_on_start(&state);
    crate::backup::clean_on_start(&cfg.data_dir);
    for note in crate::engine::restore_on_start(&state).await {
        eprintln!("crabployd: {note}");
    }

    // The API listens on loopback; the proxy forwards the API hostname to it.
    let api = TcpListener::bind(cfg.api_listen)
        .await
        .map_err(|e| format!("bind {}: {e}", cfg.api_listen))?;
    let api_addr = api.local_addr().map_err(|e| e.to_string())?;
    // Docker can give a restarted container a new IP; keep routes and status following it.
    tokio::spawn(crate::engine::follow_container_addresses(state.clone()));
    tokio::spawn(crate::previews::scheduler(state.clone()));
    tokio::spawn(crate::backup::scheduler(state.clone()));
    tokio::spawn(crate::upgrade::checker(state.clone()));
    tokio::spawn(crate::clean::scheduler(state.clone()));
    if cfg.ui && cfg.metrics {
        tokio::spawn(crate::metrics::sampler(
            state.clone(),
            std::time::Duration::from_secs(cfg.metrics_interval_secs.max(1)),
        ));
    }
    crate::upgrade::audit_outcome(&state);
    check_verified_only(&state);
    tokio::spawn(crate::alerts::watch(state.clone()));
    tokio::spawn(crate::api::serve(api, state.clone()));
    router.restore(&cfg.host, api_addr);
    router.set_internal(&cfg.host, &state.proxy_token);

    let challenges = Arc::new(RwLock::new(HashMap::new()));
    let http = TcpListener::bind(cfg.http_listen)
        .await
        .map_err(|e| format!("bind {}: {e}", cfg.http_listen))?;
    let opts = Arc::new(HttpOpts {
        redirect_to_https: cfg.tls,
        https_port: cfg.https_listen.port(),
    });
    tokio::spawn(serve_http(
        http,
        router.clone(),
        certs.clone(),
        challenges.clone(),
        opts,
    ));

    if cfg.tls {
        let https = TcpListener::bind(cfg.https_listen)
            .await
            .map_err(|e| format!("bind {}: {e}", cfg.https_listen))?;
        tokio::spawn(serve_https(https, router.clone(), certs.clone()));
        let acme = Acme::new(
            AcmeConfig {
                directory_url: cfg.acme_directory.clone(),
                root_pem: cfg.acme_root.clone(),
                contact_email: cfg.acme_email.clone(),
                state_dir: cfg.data_dir.join("acme"),
                renew_fraction: RENEW_FRACTION,
                retry_after: ACME_RETRY,
            },
            challenges,
        );
        // Issues for every routed host that has no certificate, renews before expiry, and never
        // asks for a host the router does not serve.
        let _ = state.cert_board.set(acme.board());
        tokio::spawn(renew_loop(acme, router.clone(), certs.clone(), ACME_POLL));
    }

    eprintln!(
        "crabployd {}: API host {} (api {}), http {}{}",
        env!("CARGO_PKG_VERSION"),
        cfg.host,
        api_addr,
        cfg.http_listen,
        if cfg.tls {
            format!(", https {}", cfg.https_listen)
        } else {
            ", TLS off".into()
        }
    );
    shutdown_signal().await;
    // Deploys and builds in progress finish first (an upgrade refuses new ones meanwhile), up to
    // a limit below systemd's default stop timeout of 90 s.
    let started = std::time::Instant::now();
    if state.busy() > 0 {
        eprintln!(
            "crabployd: shutting down after {} deploy(s) in progress",
            state.busy()
        );
    }
    while state.busy() > 0 && started.elapsed() < Duration::from_secs(80) {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    eprintln!("crabployd: shutting down");
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
