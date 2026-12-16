//! Helpers shared by the daemon integration tests.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::Arc;

use bytes::Bytes;
use crabployd::config::Config;
use crabployd::docker::Docker;
use crabployd::state::State;
use crabployd::store::Store;
use http_body_util::{BodyExt, Full};
use hyper::{Method, Request};
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::TokioExecutor;
use tokio::net::TcpListener;

pub const KEY: &str = "cb_test_key_for_integration_tests";

pub fn test_config(tls_off_http_port: u16) -> Config {
    let hash = crabployd::auth::hash_key(KEY);
    let dir = std::env::temp_dir().join(format!("crabploy-it-{}", crabployd::util::random_hex(4)));
    std::fs::create_dir_all(&dir).unwrap();
    toml_config(&format!(
        "host = \"deploy.test\"\nbootstrap_key_hash = \"{hash}\"\ntls = false\n\
         http_listen = \"127.0.0.1:{tls_off_http_port}\"\napi_listen = \"127.0.0.1:0\"\n\
         data_dir = \"{}\"\ndrain_secs = 3\nhealth_deadline_secs = 20\n",
        dir.display()
    ))
}

fn toml_config(text: &str) -> Config {
    let cfg: Config = toml::from_str(text).unwrap();
    cfg.validate().unwrap();
    cfg
}

/// A state with an in-memory store, and a Docker client pointed at the real socket
/// (or a bogus one when `CRABPLOY_DOCKER_SOCKET` is unset and there is no Docker).
pub fn test_state(cfg: Config) -> Arc<State> {
    let socket =
        std::env::var("CRABPLOY_DOCKER_SOCKET").unwrap_or_else(|_| "/var/run/docker.sock".into());
    State::new(
        cfg,
        Store::open_memory().unwrap(),
        Docker::new(socket),
        Arc::new(crabploy_proxy::router::Router::new()),
    )
}

pub async fn start_api(state: Arc<State>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(crabployd::api::serve(listener, state));
    addr
}

pub struct Reply {
    pub status: u16,
    pub body: String,
}

pub async fn call(
    addr: SocketAddr,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> Reply {
    let client: Client<HttpConnector, Full<Bytes>> =
        Client::builder(TokioExecutor::new()).build_http();
    let mut req = Request::builder()
        .method(method)
        .uri(format!("http://{addr}{path}"));
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let req = req
        .body(Full::new(Bytes::from(body.unwrap_or("").to_owned())))
        .unwrap();
    let resp = client.request(req).await.unwrap();
    let status = resp.status().as_u16();
    let body =
        String::from_utf8_lossy(&resp.into_body().collect().await.unwrap().to_bytes()).into_owned();
    Reply { status, body }
}
