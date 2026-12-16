//! spike-proxy: demo binary for ADR 0012. See spike/proxy/README.md.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use crabploy_proxy::acme::{renew_loop, Acme, AcmeConfig};
mod admin;
use admin::serve_admin;
use crabploy_proxy::router::Router;
use crabploy_proxy::server::{serve_http, serve_https, HttpOpts};
use crabploy_proxy::tls::CertStore;
use tokio::net::TcpListener;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let http: SocketAddr = arg(&args, "--http")
        .unwrap_or("127.0.0.1:8080".into())
        .parse()
        .expect("--http");
    let admin: SocketAddr = arg(&args, "--admin")
        .unwrap_or("127.0.0.1:9900".into())
        .parse()
        .expect("--admin");
    let https: Option<SocketAddr> = arg(&args, "--https").map(|s| s.parse().expect("--https"));

    let router = Arc::new(Router::new());
    let store = CertStore::new();
    let challenges = Arc::new(RwLock::new(HashMap::new()));

    let https_port = https.map(|a| a.port()).unwrap_or(443);
    let opts = Arc::new(HttpOpts {
        redirect_to_https: https.is_some(),
        https_port,
    });
    tokio::spawn(serve_http(
        TcpListener::bind(http).await.expect("bind --http"),
        router.clone(),
        store.clone(),
        challenges.clone(),
        opts,
    ));
    tokio::spawn(serve_admin(
        TcpListener::bind(admin).await.expect("bind --admin"),
        router.clone(),
    ));

    if let Some(https) = https {
        tokio::spawn(serve_https(
            TcpListener::bind(https).await.expect("bind --https"),
            router.clone(),
            store.clone(),
        ));
        if let Some(directory_url) = arg(&args, "--acme-directory") {
            let cfg = AcmeConfig {
                directory_url,
                root_pem: arg(&args, "--acme-root").map(PathBuf::from),
                contact_email: Some(
                    arg(&args, "--acme-email").unwrap_or("admin@example.com".into()),
                ),
                state_dir: PathBuf::from(arg(&args, "--state").unwrap_or("./state".into())),
                renew_fraction: arg(&args, "--renew-fraction")
                    .map(|s| s.parse().expect("--renew-fraction"))
                    .unwrap_or(1.0 / 3.0),
                retry_after: Duration::from_secs(30),
            };
            let acme = Acme::new(cfg, challenges);
            tokio::spawn(renew_loop(
                acme,
                router.clone(),
                store.clone(),
                Duration::from_secs(5),
            ));
        }
    }

    eprintln!("spike-proxy: http={http} https={https:?} admin={admin}");
    let _ = tokio::signal::ctrl_c().await;
}
