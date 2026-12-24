//! A small HTTP client for the daemon API: https (rustls with built-in roots) or plain http.

use std::time::Duration;

use bytes::{Bytes, BytesMut};
use crabploy_types::{code, ErrorBody, ErrorResponse};
use http_body_util::{BodyExt, Full};
use hyper::{Method, Request, Response};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::TokioExecutor;

use crate::wait;

#[derive(Debug)]
pub enum ApiError {
    /// Could not connect, or the connection broke: exit code 5.
    Unreachable(String),
    /// The daemon answered with an error body.
    Server { status: u16, error: ErrorBody },
    /// Something else, e.g. an answer we cannot read.
    Other(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Unreachable(m) => write!(f, "cannot reach the server: {m}"),
            ApiError::Server { error, .. } => write!(f, "{}", error.message),
            ApiError::Other(m) => write!(f, "{m}"),
        }
    }
}

pub(crate) type HttpClient = Client<HttpsConnector<HttpConnector>, Full<Bytes>>;

/// https with built-in roots, or plain http.
pub(crate) fn client() -> HttpClient {
    let mut http = HttpConnector::new();
    http.enforce_http(false);
    http.set_connect_timeout(Some(Duration::from_secs(10)));
    http.set_nodelay(true);
    // A stream (deploy, logs) may be quiet for as long as it likes, but a peer that is gone is
    // noticed after about a minute and a half instead of never.
    http.set_keepalive(Some(Duration::from_secs(30)));
    http.set_keepalive_interval(Some(Duration::from_secs(10)));
    http.set_keepalive_retries(Some(6));
    // ring's default provider is flagged "no post-quantum"; we accept that to stay small.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let https = HttpsConnectorBuilder::new()
        .with_provider_and_webpki_roots(provider)
        .expect("built-in root certificates are valid")
        .https_or_http()
        .enable_http1()
        .wrap_connector(http);
    Client::builder(TokioExecutor::new()).build(https)
}

/// How long the server may take to start answering a request for a stream. The proxy in front of
/// the daemon gives a request about a minute, so past this nothing is coming.
const STREAM_START: Duration = Duration::from_secs(120);

/// What to tell the person watching when a stream has had nothing new for a while.
pub struct Quiet {
    pub after: Duration,
    pub text: &'static str,
}

#[derive(Clone)]
pub struct Api {
    base: String,
    token: String,
    client: HttpClient,
}

impl Api {
    pub fn new(base: &str, token: &str) -> Self {
        Self {
            base: base.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
            client: client(),
        }
    }

    /// What to say while this server has not answered yet.
    fn waiting(&self) -> String {
        let host = self.base.split("://").last().unwrap_or(&self.base);
        format!("Waiting for {host} to answer. Ctrl+C stops.")
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<Response<hyper::body::Incoming>, ApiError> {
        let mut req = Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.base))
            .header("authorization", format!("Bearer {}", self.token))
            .header(
                "user-agent",
                concat!("crabploy/", env!("CARGO_PKG_VERSION")),
            );
        if body.is_some() {
            req = req.header("content-type", "application/json");
        }
        let req = req
            .body(Full::new(Bytes::from(body.unwrap_or_default())))
            .map_err(|e| ApiError::Other(format!("bad request: {e}")))?;
        self.client
            .request(req)
            .await
            .map_err(|e| ApiError::Unreachable(error_chain(&e)))
    }

    async fn error_from(resp: Response<hyper::body::Incoming>) -> ApiError {
        let status = resp.status().as_u16();
        let body = resp
            .into_body()
            .collect()
            .await
            .map(|b| b.to_bytes())
            .unwrap_or_default();
        match serde_json::from_slice::<ErrorResponse>(&body) {
            Ok(e) => ApiError::Server {
                status,
                error: e.error,
            },
            Err(_) => ApiError::Server {
                status,
                error: ErrorBody::new(
                    if status == 401 {
                        code::UNAUTHORIZED
                    } else {
                        code::INTERNAL
                    },
                    format!(
                        "the server answered {status}: {}",
                        String::from_utf8_lossy(&body).trim()
                    ),
                ),
            },
        }
    }

    /// A JSON request with a JSON answer, with a 30 s overall limit.
    pub async fn json<T: serde::de::DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&impl serde::Serialize>,
    ) -> Result<T, ApiError> {
        self.json_within(Duration::from_secs(30), method, path, body)
            .await
    }

    /// [`Api::json`] with another overall limit (a call the server answers only after it has
    /// fetched a repository, for example).
    pub async fn json_within<T: serde::de::DeserializeOwned>(
        &self,
        limit: Duration,
        method: Method,
        path: &str,
        body: Option<&impl serde::Serialize>,
    ) -> Result<T, ApiError> {
        let body = body.map(|b| serde_json::to_vec(b).expect("serializable"));
        let fut = async {
            let resp = self.send(method, path, body).await?;
            if !resp.status().is_success() {
                return Err(Self::error_from(resp).await);
            }
            let bytes = resp
                .into_body()
                .collect()
                .await
                .map_err(|e| ApiError::Unreachable(e.to_string()))?
                .to_bytes();
            serde_json::from_slice(&bytes)
                .map_err(|e| ApiError::Other(format!("unreadable answer from the server: {e}")))
        };
        wait::during(&self.waiting(), tokio::time::timeout(limit, fut))
            .await
            .map_err(|_| too_slow(limit))?
    }

    /// Send raw bytes (one piece of a build context) and wait for the server to accept them.
    /// Each piece gets its own generous limit: it is one request, and the proxy gives a request
    /// about a minute.
    pub async fn put_bytes(&self, path: &str, body: Vec<u8>) -> Result<(), ApiError> {
        let fut = async {
            let req = Request::builder()
                .method(Method::PUT)
                .uri(format!("{}{path}", self.base))
                .header("authorization", format!("Bearer {}", self.token))
                .header("content-type", "application/gzip")
                .header(
                    "user-agent",
                    concat!("crabploy/", env!("CARGO_PKG_VERSION")),
                )
                .body(Full::new(Bytes::from(body)))
                .map_err(|e| ApiError::Other(format!("bad request: {e}")))?;
            let resp = self
                .client
                .request(req)
                .await
                .map_err(|e| ApiError::Unreachable(error_chain(&e)))?;
            if !resp.status().is_success() {
                return Err(Self::error_from(resp).await);
            }
            Ok(())
        };
        let host = self.base.split("://").last().unwrap_or(&self.base);
        let text = format!("Uploading to {host}. Ctrl+C stops.");
        wait::during(&text, tokio::time::timeout(Duration::from_secs(120), fut))
            .await
            .map_err(|_| {
                ApiError::Unreachable("the upload stalled: no answer within 2 minutes".into())
            })?
    }

    /// A request whose answer is a stream of lines (deploy progress, logs). `on_line` gets each
    /// complete line, without the newline. Ends when the server closes the stream.
    pub async fn stream_lines(
        &self,
        method: Method,
        path: &str,
        body: Option<&impl serde::Serialize>,
        quiet: &Quiet,
        on_line: impl FnMut(&str),
    ) -> Result<(), ApiError> {
        self.stream_lines_within(STREAM_START, method, path, body, quiet, on_line)
            .await
    }

    /// [`Api::stream_lines`] with another limit for the server to start answering. The stream
    /// itself has none: a build takes as long as it takes, and `logs --follow` has no end.
    pub async fn stream_lines_within(
        &self,
        start: Duration,
        method: Method,
        path: &str,
        body: Option<&impl serde::Serialize>,
        quiet: &Quiet,
        mut on_line: impl FnMut(&str),
    ) -> Result<(), ApiError> {
        let body = body.map(|b| serde_json::to_vec(b).expect("serializable"));
        let started = async {
            let resp = self.send(method, path, body).await?;
            if !resp.status().is_success() {
                return Err(Self::error_from(resp).await);
            }
            Ok(resp)
        };
        let resp = wait::during(&self.waiting(), tokio::time::timeout(start, started))
            .await
            .map_err(|_| too_slow(start))??;
        let mut stream = resp.into_body();
        let mut buf = BytesMut::new();
        while let Some(frame) =
            wait::during_after(quiet.after, || wait::say(quiet.text), stream.frame()).await
        {
            let frame = frame.map_err(|e| ApiError::Unreachable(error_chain(&e)))?;
            if let Some(data) = frame.data_ref() {
                buf.extend_from_slice(data);
                while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                    let line = buf.split_to(pos + 1);
                    on_line(String::from_utf8_lossy(&line[..pos]).trim_end_matches('\r'));
                }
            }
        }
        if !buf.is_empty() {
            on_line(&String::from_utf8_lossy(&buf));
        }
        Ok(())
    }
}

fn too_slow(limit: Duration) -> ApiError {
    ApiError::Unreachable(format!(
        "the server did not answer within {} seconds",
        limit.as_secs()
    ))
}

pub(crate) fn error_chain(e: &(dyn std::error::Error + 'static)) -> String {
    let mut s = e.to_string();
    let mut src = e.source();
    while let Some(inner) = src {
        let t = inner.to_string();
        if !s.contains(&t) {
            s.push_str(": ");
            s.push_str(&t);
        }
        src = inner.source();
    }
    s
}
