//! A small Docker Engine client over the unix socket (task S1.2).
//!
//! We talk plain HTTP to `/var/run/docker.sock` with `hyper`, which the proxy already pulls in,
//! instead of adding a large Docker crate (see docs/spec/verified.md). Only what we need:
//! network, pull, create/start/stop/remove, inspect, list by label, logs.

use std::collections::BTreeMap;
use std::path::PathBuf;

use bytes::Bytes;
use crabploy_types::RegistryAuth;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use tokio::net::UnixStream;
use tokio::sync::mpsc;

pub const NETWORK: &str = "crabploy";
pub const LABEL_APP: &str = "crabploy.app";
pub const LABEL_DEPLOY: &str = "crabploy.deploy";
pub const LABEL_KIND: &str = "crabploy.kind";

#[derive(Debug)]
pub enum DockerError {
    /// Docker could not be reached (not installed, not running, no permission).
    Unavailable(String),
    /// Docker answered with an error.
    Api {
        status: u16,
        message: String,
    },
    Other(String),
}

impl std::fmt::Display for DockerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DockerError::Unavailable(m) => write!(f, "cannot reach Docker: {m}"),
            DockerError::Api { status, message } => write!(f, "docker ({status}): {message}"),
            DockerError::Other(m) => write!(f, "docker: {m}"),
        }
    }
}
impl std::error::Error for DockerError {}

type Result<T> = std::result::Result<T, DockerError>;

#[derive(Debug, Clone)]
pub struct ContainerSpec {
    pub name: String,
    /// Full image reference with tag.
    pub image: String,
    pub env: BTreeMap<String, String>,
    pub labels: BTreeMap<String, String>,
    /// Port inside the container (not published on the host).
    pub port: u16,
    /// Override the image command (argv).
    pub cmd: Option<Vec<String>>,
    /// Override the image entrypoint (argv).
    pub entrypoint: Option<Vec<String>>,
    /// Docker bind strings for named volumes, e.g. `crabploy_db_data:/var/lib/data:ro`.
    pub binds: Vec<String>,
    /// Extra names other containers on the network can use to reach this one.
    pub aliases: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Inspect {
    pub id: String,
    pub running: bool,
    pub restarting: bool,
    pub exit_code: i64,
    /// How many times Docker restarted it (our restart policy brings crashed apps back).
    pub restart_count: i64,
    pub status: String,
    /// IP on the `crabploy` network, when the container is attached and running.
    pub ip: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ContainerInfo {
    pub id: String,
    pub name: String,
    pub state: String,
    pub labels: BTreeMap<String, String>,
}

#[derive(Clone)]
pub struct Docker {
    socket: PathBuf,
}

impl Docker {
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
        }
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
        extra_headers: &[(&str, String)],
    ) -> Result<Response<Incoming>> {
        let stream = UnixStream::connect(&self.socket)
            .await
            .map_err(|e| DockerError::Unavailable(format!("{}: {e}", self.socket.display())))?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|e| DockerError::Unavailable(e.to_string()))?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "docker")
            .header(
                "user-agent",
                concat!("crabployd/", env!("CARGO_PKG_VERSION")),
            );
        for (k, v) in extra_headers {
            req = req.header(*k, v);
        }
        let has_body = body.is_some();
        if has_body {
            req = req.header("content-type", "application/json");
        }
        let req = req
            .body(Full::new(Bytes::from(body.unwrap_or_default())))
            .map_err(|e| DockerError::Other(e.to_string()))?;
        sender
            .send_request(req)
            .await
            .map_err(|e| DockerError::Unavailable(e.to_string()))
    }

    async fn read_all(resp: Response<Incoming>) -> Result<(StatusCode, Bytes)> {
        let status = resp.status();
        let body = resp
            .into_body()
            .collect()
            .await
            .map_err(|e| DockerError::Other(e.to_string()))?
            .to_bytes();
        Ok((status, body))
    }

    fn api_error(status: StatusCode, body: &[u8]) -> DockerError {
        let message = serde_json::from_slice::<Value>(body)
            .ok()
            .and_then(|v| v.get("message").and_then(|m| m.as_str().map(str::to_owned)))
            .unwrap_or_else(|| String::from_utf8_lossy(body).trim().to_owned());
        DockerError::Api {
            status: status.as_u16(),
            message,
        }
    }

    /// Run a request and require a 2xx; returns the body.
    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Bytes> {
        let resp = self
            .send(method, path, body.map(|v| v.to_string().into_bytes()), &[])
            .await?;
        let (status, body) = Self::read_all(resp).await?;
        if status.is_success() {
            Ok(body)
        } else {
            Err(Self::api_error(status, &body))
        }
    }

    pub async fn ping(&self) -> Result<()> {
        self.call(Method::GET, "/_ping", None).await.map(|_| ())
    }

    /// Create the `crabploy` bridge network if it does not exist yet.
    pub async fn ensure_network(&self) -> Result<()> {
        match self
            .call(Method::GET, &format!("/networks/{NETWORK}"), None)
            .await
        {
            Ok(_) => Ok(()),
            Err(DockerError::Api { status: 404, .. }) => self
                .call(
                    Method::POST,
                    "/networks/create",
                    Some(
                        json!({"Name": NETWORK, "Driver": "bridge", "CheckDuplicate": true,
                                 "Labels": {LABEL_KIND: "network"}}),
                    ),
                )
                .await
                .map(|_| ()),
            Err(e) => Err(e),
        }
    }

    /// Pull `image` (a reference with or without a tag). Fails on any `error` line of the stream.
    pub async fn pull(&self, image_ref: &str, auth: Option<&RegistryAuth>) -> Result<()> {
        let (name, tag) = split_image_ref(image_ref);
        let path = format!(
            "/images/create?fromImage={}&tag={}",
            urlencode(&name),
            urlencode(&tag)
        );
        let mut headers = Vec::new();
        if let Some(a) = auth {
            let j = json!({"username": a.username, "password": a.password}).to_string();
            headers.push(("x-registry-auth", base64url(j.as_bytes())));
        }
        let resp = self.send(Method::POST, &path, None, &headers).await?;
        let (status, body) = Self::read_all(resp).await?;
        if !status.is_success() {
            return Err(Self::api_error(status, &body));
        }
        // The pull is a stream of JSON lines; a failure shows up as {"error": "..."} in it.
        for line in body.split(|b| *b == b'\n') {
            if line.is_empty() {
                continue;
            }
            if let Ok(v) = serde_json::from_slice::<Value>(line) {
                if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
                    return Err(DockerError::Api {
                        status: 500,
                        message: e.to_owned(),
                    });
                }
            }
        }
        Ok(())
    }

    /// Is this image reference already on the machine?
    pub async fn image_exists(&self, image_ref: &str) -> Result<bool> {
        match self
            .call(Method::GET, &format!("/images/{image_ref}/json"), None)
            .await
        {
            Ok(_) => Ok(true),
            Err(DockerError::Api { status: 404, .. }) => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub async fn create(&self, spec: &ContainerSpec) -> Result<String> {
        let env: Vec<String> = spec.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let port_key = format!("{}/tcp", spec.port);
        let mut body = json!({
            "Image": spec.image,
            "Env": env,
            "Labels": spec.labels,
            "ExposedPorts": { port_key: {} },
            "HostConfig": {
                "NetworkMode": NETWORK,
                "RestartPolicy": {"Name": "unless-stopped"},
                "Binds": spec.binds,
            },
            "NetworkingConfig": {
                "EndpointsConfig": { NETWORK: { "Aliases": spec.aliases } }
            },
        });
        if let Some(cmd) = &spec.cmd {
            body["Cmd"] = json!(cmd);
        }
        if let Some(ep) = &spec.entrypoint {
            body["Entrypoint"] = json!(ep);
        }
        let out = self
            .call(
                Method::POST,
                &format!("/containers/create?name={}", urlencode(&spec.name)),
                Some(body),
            )
            .await?;
        let v: Value =
            serde_json::from_slice(&out).map_err(|e| DockerError::Other(e.to_string()))?;
        v["Id"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| DockerError::Other("create returned no Id".into()))
    }

    pub async fn start(&self, id: &str) -> Result<()> {
        match self
            .call(Method::POST, &format!("/containers/{id}/start"), None)
            .await
        {
            Ok(_) | Err(DockerError::Api { status: 304, .. }) => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub async fn stop(&self, id: &str, grace_secs: u32) -> Result<()> {
        match self
            .call(
                Method::POST,
                &format!("/containers/{id}/stop?t={grace_secs}"),
                None,
            )
            .await
        {
            Ok(_)
            | Err(DockerError::Api {
                status: 304 | 404, ..
            }) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Remove (force) a container. A missing container counts as removed.
    pub async fn remove(&self, id: &str) -> Result<()> {
        match self
            .call(
                Method::DELETE,
                &format!("/containers/{id}?force=true&v=true"),
                None,
            )
            .await
        {
            Ok(_) | Err(DockerError::Api { status: 404, .. }) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Remove a named volume. A missing volume counts as removed.
    pub async fn remove_volume(&self, name: &str) -> Result<()> {
        match self
            .call(
                Method::DELETE,
                &format!("/volumes/{}?force=true", urlencode(name)),
                None,
            )
            .await
        {
            Ok(_) | Err(DockerError::Api { status: 404, .. }) => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub async fn inspect(&self, id: &str) -> Result<Option<Inspect>> {
        let out = match self
            .call(Method::GET, &format!("/containers/{id}/json"), None)
            .await
        {
            Ok(b) => b,
            Err(DockerError::Api { status: 404, .. }) => return Ok(None),
            Err(e) => return Err(e),
        };
        let v: Value =
            serde_json::from_slice(&out).map_err(|e| DockerError::Other(e.to_string()))?;
        let ip = v["NetworkSettings"]["Networks"][NETWORK]["IPAddress"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        Ok(Some(Inspect {
            id: v["Id"].as_str().unwrap_or(id).to_owned(),
            running: v["State"]["Running"].as_bool().unwrap_or(false),
            restarting: v["State"]["Restarting"].as_bool().unwrap_or(false),
            exit_code: v["State"]["ExitCode"].as_i64().unwrap_or(0),
            restart_count: v["RestartCount"].as_i64().unwrap_or(0),
            status: v["State"]["Status"].as_str().unwrap_or("").to_owned(),
            ip,
        }))
    }

    /// All containers (running or not) that carry label `key=value`.
    pub async fn list_by_label(
        &self,
        key: &str,
        value: Option<&str>,
    ) -> Result<Vec<ContainerInfo>> {
        let label = match value {
            Some(v) => format!("{key}={v}"),
            None => key.to_owned(),
        };
        let filters = json!({"label": [label]}).to_string();
        let out = self
            .call(
                Method::GET,
                &format!("/containers/json?all=true&filters={}", urlencode(&filters)),
                None,
            )
            .await?;
        let v: Value =
            serde_json::from_slice(&out).map_err(|e| DockerError::Other(e.to_string()))?;
        Ok(v.as_array()
            .map(|a| {
                a.iter()
                    .map(|c| ContainerInfo {
                        id: c["Id"].as_str().unwrap_or("").to_owned(),
                        name: c["Names"][0]
                            .as_str()
                            .unwrap_or("")
                            .trim_start_matches('/')
                            .to_owned(),
                        state: c["State"].as_str().unwrap_or("").to_owned(),
                        labels: c["Labels"]
                            .as_object()
                            .map(|m| {
                                m.iter()
                                    .filter_map(|(k, v)| {
                                        v.as_str().map(|s| (k.clone(), s.to_owned()))
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// The last `tail` log lines (stdout and stderr merged), without following.
    pub async fn logs_tail(&self, id: &str, tail: usize) -> Result<Vec<String>> {
        let path = format!("/containers/{id}/logs?stdout=true&stderr=true&tail={tail}");
        let resp = self.send(Method::GET, &path, None, &[]).await?;
        let (status, body) = Self::read_all(resp).await?;
        if !status.is_success() {
            return Err(Self::api_error(status, &body));
        }
        let mut demux = LogDemux::default();
        let mut lines = demux.push(&body);
        lines.extend(demux.finish());
        Ok(lines)
    }

    /// Stream log lines as they come (`follow`), after the last `tail` ones.
    /// The channel closes when the container stops or the receiver is dropped.
    pub async fn logs_stream(
        &self,
        id: &str,
        tail: usize,
        follow: bool,
    ) -> Result<mpsc::Receiver<String>> {
        let path =
            format!("/containers/{id}/logs?stdout=true&stderr=true&tail={tail}&follow={follow}");
        let resp = self.send(Method::GET, &path, None, &[]).await?;
        if !resp.status().is_success() {
            let (status, body) = Self::read_all(resp).await?;
            return Err(Self::api_error(status, &body));
        }
        let (tx, rx) = mpsc::channel(256);
        tokio::spawn(async move {
            let mut body = resp.into_body();
            let mut demux = LogDemux::default();
            while let Some(Ok(frame)) = body.frame().await {
                if let Some(data) = frame.data_ref() {
                    for line in demux.push(data) {
                        if tx.send(line).await.is_err() {
                            return;
                        }
                    }
                }
            }
            for line in demux.finish() {
                let _ = tx.send(line).await;
            }
        });
        Ok(rx)
    }
}

/// Docker multiplexes stdout and stderr in 8-byte-header frames (for containers without a TTY).
/// This turns the byte stream back into text lines, even when frames or lines are split
/// across reads.
#[derive(Default)]
pub struct LogDemux {
    raw: Vec<u8>,
    pending: Vec<u8>,
}

impl LogDemux {
    pub fn push(&mut self, data: &[u8]) -> Vec<String> {
        self.raw.extend_from_slice(data);
        let mut lines = Vec::new();
        loop {
            if self.raw.len() < 8 {
                break;
            }
            let len =
                u32::from_be_bytes([self.raw[4], self.raw[5], self.raw[6], self.raw[7]]) as usize;
            if self.raw.len() < 8 + len {
                break;
            }
            let payload: Vec<u8> = self.raw[8..8 + len].to_vec();
            self.raw.drain(..8 + len);
            self.pending.extend_from_slice(&payload);
            while let Some(pos) = self.pending.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.pending.drain(..=pos).collect();
                lines.push(
                    String::from_utf8_lossy(&line[..line.len() - 1])
                        .trim_end_matches('\r')
                        .to_owned(),
                );
            }
        }
        lines
    }

    /// Flush a last line that had no trailing newline.
    pub fn finish(&mut self) -> Vec<String> {
        if self.pending.is_empty() {
            return Vec::new();
        }
        let line = String::from_utf8_lossy(&std::mem::take(&mut self.pending)).into_owned();
        vec![line]
    }
}

/// `ghcr.io/x/y:1.2` -> (`ghcr.io/x/y`, `1.2`). A colon in a registry host:port is not a tag.
pub fn split_image_ref(image_ref: &str) -> (String, String) {
    if let Some((name, digest)) = image_ref.split_once('@') {
        return (name.to_owned(), digest.to_owned());
    }
    match image_ref.rsplit_once(':') {
        Some((name, tag)) if !tag.contains('/') => (name.to_owned(), tag.to_owned()),
        _ => (image_ref.to_owned(), "latest".to_owned()),
    }
}

pub fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// URL-safe base64 with padding, as Docker expects for `X-Registry-Auth`.
pub fn base64url(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_refs_split_into_name_and_tag() {
        assert_eq!(
            split_image_ref("busybox"),
            ("busybox".into(), "latest".into())
        );
        assert_eq!(
            split_image_ref("ghcr.io/x/y:1.2"),
            ("ghcr.io/x/y".into(), "1.2".into())
        );
        assert_eq!(
            split_image_ref("localhost:5000/y"),
            ("localhost:5000/y".into(), "latest".into())
        );
        assert_eq!(
            split_image_ref("localhost:5000/y:v2"),
            ("localhost:5000/y".into(), "v2".into())
        );
        assert_eq!(
            split_image_ref("x/y@sha256:abc"),
            ("x/y".into(), "sha256:abc".into())
        );
    }

    #[test]
    fn encoders() {
        assert_eq!(urlencode("a b/c:d"), "a%20b%2Fc%3Ad");
        assert_eq!(base64url(b"{\"a\":1}"), "eyJhIjoxfQ==");
        assert_eq!(base64url(b"ab"), "YWI=");
        assert_eq!(base64url(&[0xfb, 0xff]), "-_8=");
    }

    fn frame(stream: u8, payload: &[u8]) -> Vec<u8> {
        let mut f = vec![stream, 0, 0, 0];
        f.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        f.extend_from_slice(payload);
        f
    }

    #[test]
    fn log_demux_handles_split_frames_and_lines() {
        let mut data = frame(1, b"hello\nwor");
        data.extend(frame(2, b"ld\nlast"));
        let mut d = LogDemux::default();
        // feed in awkward chunks
        let mut lines = Vec::new();
        for chunk in data.chunks(5) {
            lines.extend(d.push(chunk));
        }
        assert_eq!(lines, ["hello", "world"]);
        assert_eq!(d.finish(), ["last"]);
    }
}
