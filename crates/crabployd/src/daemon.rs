//! Wiring: open the store, start the API, the proxy listeners and (with TLS) certificate
//! management, then wait for a signal.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use crabploy_proxy::router::Router;
use crabploy_proxy::server::{serve_http, HttpOpts};
use tokio::net::TcpListener;

use crate::config::Config;
use crate::docker::Docker;
use crate::state::State;
use crate::store::Store;

pub async fn run(cfg: Config) -> Result<(), String> {
    std::fs::create_dir_all(&cfg.data_dir)
        .map_err(|e| format!("cannot create {}: {e}", cfg.data_dir.display()))?;
    let store = Store::open(&cfg.db_path()).map_err(|e| e.to_string())?;
    let docker = Docker::new(cfg.docker_socket.clone());
    let router = Arc::new(Router::new());
    let state = State::new(cfg.clone(), store, docker, router.clone());

    if let Err(e) = state.docker.ping().await {
        eprintln!("crabployd: warning: {e}. Deploys will fail until Docker is reachable.");
    }

    // Put the apps that were live before a restart back behind the proxy, and clean up after a crash.
    for note in crate::engine::restore_on_start(&state).await {
        eprintln!("crabployd: {note}");
    }

    // The API listens on loopback; the proxy forwards the API hostname to it.
    let api = TcpListener::bind(cfg.api_listen)
        .await
        .map_err(|e| format!("bind {}: {e}", cfg.api_listen))?;
    let api_addr = api.local_addr().map_err(|e| e.to_string())?;
    tokio::spawn(crate::api::serve(api, state.clone()));
    router.restore(&cfg.host, api_addr);

    let challenges = Arc::new(RwLock::new(HashMap::new()));
    let certs = crabploy_proxy::tls::CertStore::new();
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
        challenges,
        opts,
    ));

    eprintln!(
        "crabployd {}: API host {} (api {}), http {}",
        env!("CARGO_PKG_VERSION"),
        cfg.host,
        api_addr,
        cfg.http_listen
    );
    shutdown_signal().await;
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
