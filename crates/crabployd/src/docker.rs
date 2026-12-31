//! A small Docker Engine client over the unix socket (task S1.2).
//!
//! We talk plain HTTP to `/var/run/docker.sock` with `hyper`, which the proxy already pulls in,
//! instead of adding a large Docker crate (see docs/spec/verified.md). Only what we need:
//! network, pull, create/start/stop/remove, inspect, list by label, logs.

use std::collections::BTreeMap;
use std::path::PathBuf;

use bytes::Bytes;
use crabploy_types::{PortSpec, Proto, RegistryAuth};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use tokio::net::UnixStream;
use tokio::sync::mpsc;

/// The network single-service apps share. A multi-service app gets its own (`network_name`).
pub const NETWORK: &str = "crabploy";

/// What happened to a container, from Docker's event stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerEvent {
    Started,
    /// It died, was killed or stopped, or ran out of memory: its address is no longer its own.
    Stopped,
}
pub const LABEL_APP: &str = "crabploy.app";
/// Stable id of the app row (ADR 0045): what finds an app's containers after a rename.
pub const LABEL_APP_ID: &str = "crabploy.app_id";
pub const LABEL_DEPLOY: &str = "crabploy.deploy";
pub const LABEL_KIND: &str = "crabploy.kind";
/// The id of the daemon that made a container (`server_id` in server.toml): a daemon only
/// sweeps up containers it made itself.
pub const LABEL_SERVER: &str = "crabploy.server";
pub const LABEL_GROUP: &str = "crabploy.group";
/// Marks short-lived helper containers (backups and restores); they are never apps.
pub const LABEL_HELPER: &str = "crabploy.helper";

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
    /// Run as this user (`uid`, `uid:gid` or a name), like `docker run --user`.
    pub user: Option<String>,
    /// Docker bind strings for named volumes, e.g. `crabploy_db_data:/var/lib/data:ro`.
    pub binds: Vec<String>,
    /// Extra names other containers on the network can use to reach this one.
    pub aliases: Vec<String>,
    /// The network to join (`crabploy` or `crabploy_<group>`), or [`HOST_NETWORK`]: then the
    /// port, `ports` and `aliases` mean nothing to Docker.
    pub network: String,
    /// Raw TCP/UDP ports to open on the host (ADR 0027).
    pub ports: Vec<PortSpec>,
}

/// Docker's name for the server's own network (ADR 0048).
pub const HOST_NETWORK: &str = "host";

/// A short-lived helper container (ADR 0026): run once, then removed.
#[derive(Debug, Clone)]
pub struct HelperSpec {
    pub name: String,
    pub image: String,
    pub env: BTreeMap<String, String>,
    pub entrypoint: Option<Vec<String>>,
    pub cmd: Option<Vec<String>>,
    pub binds: Vec<String>,
    pub network: String,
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
    /// IP on the app's network, when the container is attached and running.
    pub ip: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ContainerInfo {
    pub id: String,
    pub name: String,
    pub state: String,
    pub labels: BTreeMap<String, String>,
}

/// One image on the machine, for the clean-up (ADR 0047).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImageInfo {
    pub id: String,
    pub tags: Vec<String>,
    /// `name@sha256:...`, for images that were pulled (or pushed).
    pub digests: Vec<String>,
    pub created: i64,
    /// Bytes of its own: layers other images share are left out where Docker says how many.
    pub own_bytes: u64,
}

/// One container, whoever made it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnyContainer {
    pub id: String,
    pub name: String,
    /// What it was started from, as it was written (`postgres:16`, or an id).
    pub image: String,
    pub image_id: String,
    pub state: String,
    /// `Exited (0) 3 weeks ago`
    pub status: String,
    pub labels: BTreeMap<String, String>,
    /// What it wrote outside its volumes; 0 unless asked for.
    pub bytes: u64,
}

/// One record of Docker's build cache.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CacheRecord {
    pub bytes: u64,
    pub in_use: bool,
    /// Its bytes are also an image's: removing it frees nothing.
    pub shared: bool,
    /// RFC 3339; empty when it was never used after it was made.
    pub last_used: String,
    pub created: String,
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

    async fn send_raw(
        &self,
        method: Method,
        path: &str,
        body: Vec<u8>,
        content_type: &str,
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
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header("host", "docker")
            .header("content-type", content_type)
            .body(Full::new(Bytes::from(body)))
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

    /// The OS and CPU of the Docker host, as `linux/amd64`: what an image must be built for.
    pub async fn platform(&self) -> Result<String> {
        let raw = self.call(Method::GET, "/version", None).await?;
        let v: Value = serde_json::from_slice(&raw)
            .map_err(|e| DockerError::Other(format!("unreadable version: {e}")))?;
        let os = v.get("Os").and_then(Value::as_str).unwrap_or("linux");
        let arch = v.get("Arch").and_then(Value::as_str).unwrap_or_default();
        Ok(format!("{os}/{arch}"))
    }

    /// The OS and CPU an image was built for, as `linux/arm64`.
    pub async fn image_platform(&self, image_ref: &str) -> Result<String> {
        let raw = self
            .call(Method::GET, &format!("/images/{image_ref}/json"), None)
            .await?;
        let v: Value = serde_json::from_slice(&raw)
            .map_err(|e| DockerError::Other(format!("unreadable image: {e}")))?;
        let os = v.get("Os").and_then(Value::as_str).unwrap_or("linux");
        let arch = v
            .get("Architecture")
            .and_then(Value::as_str)
            .unwrap_or_default();
        Ok(format!("{os}/{arch}"))
    }

    /// Where Docker keeps its images on the host.
    pub async fn root_dir(&self) -> Result<String> {
        let raw = self.call(Method::GET, "/info", None).await?;
        let v: Value = serde_json::from_slice(&raw)
            .map_err(|e| DockerError::Other(format!("unreadable info: {e}")))?;
        Ok(v.get("DockerRootDir")
            .and_then(Value::as_str)
            .unwrap_or("/var/lib/docker")
            .to_owned())
    }

    /// Create the bridge network `name` if it does not exist yet.
    pub async fn ensure_network(&self, name: &str) -> Result<()> {
        match self
            .call(Method::GET, &format!("/networks/{}", urlencode(name)), None)
            .await
        {
            Ok(_) => Ok(()),
            Err(DockerError::Api { status: 404, .. }) => {
                match self
                    .call(
                        Method::POST,
                        "/networks/create",
                        Some(
                            json!({"Name": name, "Driver": "bridge", "CheckDuplicate": true,
                                 "Labels": {LABEL_KIND: "network"}}),
                        ),
                    )
                    .await
                {
                    Ok(_) => Ok(()),
                    // two deploys creating the same network at once: the second one is fine
                    Err(DockerError::Api { status: 409, .. }) => Ok(()),
                    Err(e) => Err(e),
                }
            }
            Err(e) => Err(e),
        }
    }

    /// Remove a network. Missing counts as removed; one that is still in use is left alone.
    pub async fn remove_network(&self, name: &str) -> Result<()> {
        match self
            .call(
                Method::DELETE,
                &format!("/networks/{}", urlencode(name)),
                None,
            )
            .await
        {
            Ok(_) | Err(DockerError::Api { status: 404, .. }) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Put files into a container (created, not necessarily started) as one tar archive
    /// extracted at `/`. Missing parent directories are created; existing ones are untouched.
    pub async fn put_files(&self, id: &str, files: &[crabploy_types::FileMount]) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let mut entries = Vec::new();
        for f in files {
            let content = crabploy_types::b64::decode(&f.content).map_err(DockerError::Other)?;
            entries.push((f.target.trim_start_matches('/').to_owned(), f.mode, content));
        }
        let tar = tar_archive(&entries).map_err(DockerError::Other)?;
        let resp = self
            .send_raw(
                Method::PUT,
                &format!("/containers/{id}/archive?path=%2F"),
                tar,
                "application/x-tar",
            )
            .await?;
        let (status, body) = Self::read_all(resp).await?;
        if status.is_success() {
            Ok(())
        } else {
            Err(Self::api_error(status, &body))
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

    /// The images the server built for `app` (ADR 0028), newest first: `(reference, created)`.
    pub async fn list_build_images(&self, app: &str) -> Result<Vec<(String, i64)>> {
        let filters = json!({"reference": [format!("{}/{app}", crabploy_types::BUILD_IMAGE_REPO)]});
        let path = format!("/images/json?filters={}", urlencode(&filters.to_string()));
        let raw = self.call(Method::GET, &path, None).await?;
        let list: Vec<Value> = serde_json::from_slice(&raw)
            .map_err(|e| DockerError::Other(format!("unreadable image list: {e}")))?;
        let prefix = format!("{}/{app}:", crabploy_types::BUILD_IMAGE_REPO);
        let mut out: Vec<(String, i64)> = Vec::new();
        for img in list {
            let created = img.get("Created").and_then(Value::as_i64).unwrap_or(0);
            for tag in img
                .get("RepoTags")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if tag.starts_with(&prefix) {
                    out.push((tag.to_owned(), created));
                }
            }
        }
        out.sort_by(|a, b| b.1.cmp(&a.1).then(b.0.cmp(&a.0)));
        Ok(out)
    }

    /// Remove an image by reference. An image a container still uses stays (Docker refuses),
    /// which is what we want: the call returns `false` instead of an error.
    /// Give the image `source` a second name, `target` (`repo:tag`).
    pub async fn tag_image(&self, source: &str, target: &str) -> Result<()> {
        let (repo, tag) = target
            .rsplit_once(':')
            .ok_or_else(|| DockerError::Other(format!("{target} has no tag")))?;
        self.call(
            Method::POST,
            &format!(
                "/images/{}/tag?repo={}&tag={}",
                urlencode(source),
                urlencode(repo),
                urlencode(tag)
            ),
            None,
        )
        .await
        .map(|_| ())
    }

    pub async fn remove_image(&self, image_ref: &str) -> Result<bool> {
        match self
            .call(
                Method::DELETE,
                &format!("/images/{}?noprune=false", urlencode(image_ref)),
                None,
            )
            .await
        {
            Ok(_) => Ok(true),
            Err(DockerError::Api {
                status: 404 | 409, ..
            }) => Ok(false),
            Err(e) => Err(e),
        }
    }

    async fn get_json(&self, path: &str) -> Result<Value> {
        let raw = self.call(Method::GET, path, None).await?;
        serde_json::from_slice(&raw).map_err(|e| DockerError::Other(format!("{path}: {e}")))
    }

    /// Every image on the machine (without the hidden layers of old-style builds).
    pub async fn list_images(&self) -> Result<Vec<ImageInfo>> {
        let v = self.get_json("/images/json?shared-size=true").await?;
        // Docker writes `<none>:<none>` for a missing name in some versions
        let names = |v: &Value| -> Vec<String> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|s| !s.starts_with("<none>"))
                .map(str::to_owned)
                .collect()
        };
        let list = v
            .as_array()
            .ok_or_else(|| DockerError::Other("unreadable image list".into()))?;
        Ok(list
            .iter()
            .map(|i| ImageInfo {
                id: i["Id"].as_str().unwrap_or("").to_owned(),
                tags: names(&i["RepoTags"]),
                digests: names(&i["RepoDigests"]),
                created: i["Created"].as_i64().unwrap_or(0),
                own_bytes: (i["Size"].as_i64().unwrap_or(0)
                    - i["SharedSize"].as_i64().unwrap_or(0).max(0))
                .max(0) as u64,
            })
            .collect())
    }

    /// The id a reference means right now; `None` when there is no such image.
    pub async fn image_id(&self, image_ref: &str) -> Result<Option<String>> {
        match self.get_json(&format!("/images/{image_ref}/json")).await {
            Ok(v) => Ok(v["Id"].as_str().map(str::to_owned)),
            Err(DockerError::Api { status: 404, .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Every container, running or not. `sizes` makes Docker measure each one's own files,
    /// which reads the disk.
    pub async fn list_all(&self, sizes: bool) -> Result<Vec<AnyContainer>> {
        let v = self
            .get_json(&format!("/containers/json?all=true&size={sizes}"))
            .await?;
        let list = v
            .as_array()
            .ok_or_else(|| DockerError::Other("unreadable container list".into()))?;
        let text = |v: &Value| v.as_str().unwrap_or("").to_owned();
        Ok(list
            .iter()
            .map(|c| AnyContainer {
                id: text(&c["Id"]),
                name: text(&c["Names"][0]).trim_start_matches('/').to_owned(),
                image: text(&c["Image"]),
                image_id: text(&c["ImageID"]),
                state: text(&c["State"]),
                status: text(&c["Status"]),
                labels: c["Labels"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(k, v)| (k.clone(), text(v)))
                    .collect(),
                bytes: c["SizeRw"].as_u64().unwrap_or(0),
            })
            .collect())
    }

    /// The build cache, record by record. `verbose` is how newer versions are asked for the
    /// records; they also nest them in `BuildCacheUsage`.
    pub async fn build_cache(&self) -> Result<Vec<CacheRecord>> {
        let v = self
            .get_json("/system/df?type=build-cache&verbose=true")
            .await?;
        let list = v["BuildCache"]
            .as_array()
            .or_else(|| v["BuildCacheUsage"]["Items"].as_array());
        Ok(list
            .into_iter()
            .flatten()
            .map(|r| CacheRecord {
                bytes: r["Size"].as_u64().unwrap_or(0),
                in_use: r["InUse"].as_bool().unwrap_or(true),
                shared: r["Shared"].as_bool().unwrap_or(false),
                last_used: r["LastUsedAt"].as_str().unwrap_or("").to_owned(),
                created: r["CreatedAt"].as_str().unwrap_or("").to_owned(),
            })
            .collect())
    }

    /// Bytes all images take together, each shared layer once.
    pub async fn images_bytes(&self) -> Result<u64> {
        let v = self.get_json("/system/df?type=image").await?;
        v["LayersSize"]
            .as_u64()
            .or_else(|| v["ImageUsage"]["TotalSize"].as_u64())
            .ok_or_else(|| DockerError::Other("no size of the images".into()))
    }

    /// Remove build cache nothing uses, all of it or only what was not used for `unused_hours`.
    /// Docker never removes a record a build is using. Returns the bytes
    /// Docker says it freed, which counts layers that images still hold.
    pub async fn prune_build_cache(&self, unused_hours: Option<u64>) -> Result<u64> {
        let mut path = "/build/prune?all=true".to_owned();
        if let Some(h) = unused_hours {
            let filters = json!({"until": [format!("{h}h")]}).to_string();
            path.push_str(&format!("&filters={}", urlencode(&filters)));
        }
        let raw = self.call(Method::POST, &path, None).await?;
        let v: Value =
            serde_json::from_slice(&raw).map_err(|e| DockerError::Other(e.to_string()))?;
        Ok(v["SpaceReclaimed"].as_u64().unwrap_or(0))
    }

    /// Remove a container that is not running, and nothing else: no `force`, so Docker refuses a
    /// running one, and its volumes stay, unnamed ones too. `false` when Docker kept it.
    pub async fn remove_stopped(&self, id: &str) -> Result<bool> {
        match self
            .call(
                Method::DELETE,
                &format!("/containers/{id}?force=false&v=false"),
                None,
            )
            .await
        {
            Ok(_) => Ok(true),
            Err(DockerError::Api {
                status: 404 | 409, ..
            }) => Ok(false),
            Err(e) => Err(e),
        }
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
        let mut exposed = serde_json::Map::new();
        exposed.insert(port_key, json!({}));
        let mut bindings = serde_json::Map::new();
        for p in &spec.ports {
            let host_ip = p.ip.map(|i| i.to_string()).unwrap_or_default();
            for (host, container) in p.pairs() {
                let key = format!("{container}/{}", p.proto.as_str());
                exposed.insert(key.clone(), json!({}));
                let entry = json!({"HostIp": host_ip, "HostPort": host.to_string()});
                match bindings.get_mut(&key) {
                    Some(Value::Array(a)) => a.push(entry),
                    _ => {
                        bindings.insert(key, json!([entry]));
                    }
                }
            }
        }
        let mut body = json!({
            "Image": spec.image,
            "Env": env,
            "Labels": spec.labels,
            "ExposedPorts": exposed,
            "HostConfig": {
                "NetworkMode": spec.network,
                "RestartPolicy": {"Name": "unless-stopped"},
                "Binds": spec.binds,
                "PortBindings": bindings,
            },
            "NetworkingConfig": {
                "EndpointsConfig": { spec.network.clone(): { "Aliases": spec.aliases } }
            },
        });
        if spec.network == HOST_NETWORK {
            body.as_object_mut().map(|b| b.remove("NetworkingConfig"));
            body["ExposedPorts"] = json!({});
            body["HostConfig"]["PortBindings"] = json!({});
        }
        if let Some(cmd) = &spec.cmd {
            body["Cmd"] = json!(cmd);
        }
        if let Some(ep) = &spec.entrypoint {
            body["Entrypoint"] = json!(ep);
        }
        if let Some(user) = &spec.user {
            body["User"] = json!(user);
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

    /// Create (do not start) a short-lived helper container: no restart policy, no published
    /// port. Used for backups and restores (ADR 0026). Remove it with [`Docker::remove`].
    pub async fn create_helper(&self, h: &HelperSpec) -> Result<String> {
        let env: Vec<String> = h.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let mut body = json!({
            "Image": h.image,
            "Env": env,
            "Labels": { LABEL_HELPER: "backup" },
            "HostConfig": {
                "NetworkMode": h.network,
                "RestartPolicy": {"Name": "no"},
                "Binds": h.binds,
            },
        });
        if let Some(ep) = &h.entrypoint {
            body["Entrypoint"] = json!(ep);
        }
        if let Some(cmd) = &h.cmd {
            body["Cmd"] = json!(cmd);
        }
        let out = self
            .call(
                Method::POST,
                &format!("/containers/create?name={}", urlencode(&h.name)),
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

    /// Block until the container exits and return its exit code.
    pub async fn wait_exit(&self, id: &str) -> Result<i64> {
        let out = self
            .call(Method::POST, &format!("/containers/{id}/wait"), None)
            .await?;
        let v: Value =
            serde_json::from_slice(&out).map_err(|e| DockerError::Other(e.to_string()))?;
        Ok(v["StatusCode"].as_i64().unwrap_or(-1))
    }

    /// Copy `path` out of a container (running or not) into `dest` as a tar archive, streamed to
    /// the file. Returns the size in bytes.
    pub async fn get_archive_to_file(
        &self,
        id: &str,
        path: &str,
        dest: &std::path::Path,
    ) -> Result<u64> {
        use tokio::io::AsyncWriteExt;
        let resp = self
            .send(
                Method::GET,
                &format!("/containers/{id}/archive?path={}", urlencode(path)),
                None,
                &[],
            )
            .await?;
        if !resp.status().is_success() {
            let (status, body) = Self::read_all(resp).await?;
            return Err(Self::api_error(status, &body));
        }
        let mut file = tokio::fs::File::create(dest)
            .await
            .map_err(|e| DockerError::Other(format!("{}: {e}", dest.display())))?;
        let mut body = resp.into_body();
        let mut total = 0u64;
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|e| DockerError::Other(e.to_string()))?;
            if let Some(data) = frame.data_ref() {
                total += data.len() as u64;
                file.write_all(data)
                    .await
                    .map_err(|e| DockerError::Other(e.to_string()))?;
            }
        }
        file.flush()
            .await
            .map_err(|e| DockerError::Other(e.to_string()))?;
        Ok(total)
    }

    /// Extract the tar archive in `file` into `path` inside a container, streamed from disk.
    pub async fn put_archive_file(
        &self,
        id: &str,
        path: &str,
        file: &std::path::Path,
    ) -> Result<()> {
        let body = crate::body::FileBody::open(file)
            .await
            .map_err(|e| DockerError::Other(format!("{}: {e}", file.display())))?;
        let stream = UnixStream::connect(&self.socket)
            .await
            .map_err(|e| DockerError::Unavailable(format!("{}: {e}", self.socket.display())))?;
        let (mut sender, conn) =
            hyper::client::conn::http1::handshake::<_, crate::body::FileBody>(TokioIo::new(stream))
                .await
                .map_err(|e| DockerError::Unavailable(e.to_string()))?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        let req = Request::builder()
            .method(Method::PUT)
            .uri(format!(
                "/containers/{id}/archive?path={}&noOverwriteDirNonDir=false",
                urlencode(path)
            ))
            .header("host", "docker")
            .header("content-type", "application/x-tar")
            .body(body)
            .map_err(|e| DockerError::Other(e.to_string()))?;
        let resp = sender
            .send_request(req)
            .await
            .map_err(|e| DockerError::Unavailable(e.to_string()))?;
        let (status, body) = Self::read_all(resp).await?;
        if status.is_success() {
            Ok(())
        } else {
            Err(Self::api_error(status, &body))
        }
    }

    /// Does this named volume exist?
    pub async fn volume_exists(&self, name: &str) -> Result<bool> {
        match self
            .call(Method::GET, &format!("/volumes/{}", urlencode(name)), None)
            .await
        {
            Ok(_) => Ok(true),
            Err(DockerError::Api { status: 404, .. }) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// `network` is the one whose address the caller wants (`Inspect::ip`).
    pub async fn inspect(&self, id: &str, network: &str) -> Result<Option<Inspect>> {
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
        let ip = v["NetworkSettings"]["Networks"][network]["IPAddress"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        // on the server's network it has no address of its own: it answers on the server's
        let running = v["State"]["Running"].as_bool().unwrap_or(false);
        let ip = if v["HostConfig"]["NetworkMode"].as_str() == Some(HOST_NETWORK) {
            running.then(|| "127.0.0.1".to_owned())
        } else {
            ip
        };
        Ok(Some(Inspect {
            id: v["Id"].as_str().unwrap_or(id).to_owned(),
            running,
            restarting: v["State"]["Restarting"].as_bool().unwrap_or(false),
            exit_code: v["State"]["ExitCode"].as_i64().unwrap_or(0),
            restart_count: v["RestartCount"].as_i64().unwrap_or(0),
            status: v["State"]["Status"].as_str().unwrap_or("").to_owned(),
            ip,
        }))
    }

    /// One reading of a container's resource use, like `docker stats --no-stream` (used only where
    /// its cgroup files cannot be read directly).
    pub async fn stats_once(&self, id: &str) -> Result<Value> {
        let out = self
            .call(
                Method::GET,
                &format!("/containers/{id}/stats?stream=false&one-shot=true"),
                None,
            )
            .await?;
        serde_json::from_slice(&out).map_err(|e| DockerError::Other(e.to_string()))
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

    /// Every host port a running container publishes right now: (container id, name, spec). Used to
    /// refuse a deploy early when something else already holds a port it wants (ADR 0027).
    pub async fn published_ports(&self) -> Result<Vec<(String, String, PortSpec)>> {
        let out = self.call(Method::GET, "/containers/json", None).await?;
        let v: Value =
            serde_json::from_slice(&out).map_err(|e| DockerError::Other(e.to_string()))?;
        let mut found = Vec::new();
        for c in v.as_array().into_iter().flatten() {
            let id = c["Id"].as_str().unwrap_or("").to_owned();
            let name = c["Names"][0]
                .as_str()
                .unwrap_or("")
                .trim_start_matches('/')
                .to_owned();
            for p in c["Ports"].as_array().into_iter().flatten() {
                let (Some(host), Some(kind)) = (p["PublicPort"].as_u64(), p["Type"].as_str())
                else {
                    continue;
                };
                let proto = if kind == "udp" {
                    Proto::Udp
                } else {
                    Proto::Tcp
                };
                let ip = p["IP"]
                    .as_str()
                    .and_then(|s| s.parse::<std::net::Ipv4Addr>().ok())
                    .filter(|i| !i.is_unspecified());
                found.push((
                    id.clone(),
                    name.clone(),
                    PortSpec {
                        ip,
                        host: host as u16,
                        container: host as u16,
                        count: 1,
                        proto,
                    },
                ));
            }
        }
        Ok(found)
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
    /// Starts and stops of containers labelled `key=value`, as (container name, event):
    /// `start` when Docker starts one (a restart policy bringing it back, `docker start`, a
    /// Docker or host restart), and `die`, `kill`, `stop` or `oom` when it goes down. The
    /// channel closes when the event stream ends, for example when Docker itself restarts.
    pub async fn container_events(
        &self,
        key: &str,
        value: &str,
    ) -> Result<mpsc::Receiver<(String, ContainerEvent)>> {
        let filters = json!({
            "type": ["container"],
            "event": ["start", "die", "kill", "stop", "oom"],
            "label": [format!("{key}={value}")],
        })
        .to_string();
        let path = format!("/events?filters={}", urlencode(&filters));
        let resp = self.send(Method::GET, &path, None, &[]).await?;
        if !resp.status().is_success() {
            let (status, body) = Self::read_all(resp).await?;
            return Err(Self::api_error(status, &body));
        }
        let (tx, rx) = mpsc::channel(64);
        tokio::spawn(async move {
            let mut body = resp.into_body();
            let mut buf: Vec<u8> = Vec::new();
            while let Some(Ok(frame)) = body.frame().await {
                let Some(data) = frame.data_ref() else {
                    continue;
                };
                buf.extend_from_slice(data);
                while let Some(nl) = buf.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = buf.drain(..=nl).collect();
                    let Ok(v) = serde_json::from_slice::<Value>(&line) else {
                        continue;
                    };
                    let event = match v["Action"].as_str().or(v["status"].as_str()) {
                        Some("start") => ContainerEvent::Started,
                        Some("die" | "kill" | "stop" | "oom") => ContainerEvent::Stopped,
                        _ => continue,
                    };
                    if let Some(name) = v["Actor"]["Attributes"]["name"].as_str() {
                        if tx.send((name.to_owned(), event)).await.is_err() {
                            return;
                        }
                    }
                }
            }
        });
        Ok(rx)
    }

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

impl Docker {
    /// Like [`Docker::logs_stream`], with Docker's timestamp on every line and which stream
    /// (`1` stdout, `2` stderr) it came from: for the dashboard's log view (ADR 0035).
    pub async fn logs_stream_tagged(
        &self,
        id: &str,
        tail: usize,
        follow: bool,
    ) -> Result<mpsc::Receiver<(u8, String)>> {
        let path = format!(
            "/containers/{id}/logs?stdout=true&stderr=true&timestamps=true&tail={tail}&follow={follow}"
        );
        let resp = self.send(Method::GET, &path, None, &[]).await?;
        if !resp.status().is_success() {
            let (status, body) = Self::read_all(resp).await?;
            return Err(Self::api_error(status, &body));
        }
        let (tx, rx) = mpsc::channel(256);
        tokio::spawn(async move {
            let mut body = resp.into_body();
            let mut demux = TaggedDemux::default();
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

/// Like [`LogDemux`], but keeps which stream each line came from (`1` stdout, `2` stderr), with a
/// separate partial line per stream so interleaved frames never glue two streams together.
#[derive(Default)]
pub struct TaggedDemux {
    raw: Vec<u8>,
    pending: [Vec<u8>; 3],
}

impl TaggedDemux {
    pub fn push(&mut self, data: &[u8]) -> Vec<(u8, String)> {
        self.raw.extend_from_slice(data);
        let mut lines = Vec::new();
        while self.raw.len() >= 8 {
            let stream = self.raw[0].min(2);
            let len =
                u32::from_be_bytes([self.raw[4], self.raw[5], self.raw[6], self.raw[7]]) as usize;
            if self.raw.len() < 8 + len {
                break;
            }
            let payload: Vec<u8> = self.raw[8..8 + len].to_vec();
            self.raw.drain(..8 + len);
            let pending = &mut self.pending[stream as usize];
            pending.extend_from_slice(&payload);
            while let Some(pos) = pending.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = pending.drain(..=pos).collect();
                lines.push((
                    stream,
                    String::from_utf8_lossy(&line[..line.len() - 1])
                        .trim_end_matches('\r')
                        .to_owned(),
                ));
            }
        }
        lines
    }

    /// Flush last lines that had no trailing newline.
    pub fn finish(&mut self) -> Vec<(u8, String)> {
        let mut out = Vec::new();
        for (i, pending) in self.pending.iter_mut().enumerate() {
            if !pending.is_empty() {
                let bytes = std::mem::take(pending);
                out.push((i as u8, String::from_utf8_lossy(&bytes).into_owned()));
            }
        }
        out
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

/// A tar archive (ustar) of regular files: `(path without a leading slash, mode, content)`.
/// No directory entries: Docker creates missing parents and leaves existing ones alone.
pub fn tar_archive(files: &[(String, u32, Vec<u8>)]) -> std::result::Result<Vec<u8>, String> {
    fn octal(buf: &mut [u8], value: u64) {
        let width = buf.len() - 1;
        let s = format!("{value:0width$o}");
        buf[..width].copy_from_slice(s.as_bytes());
        buf[width] = 0;
    }
    let mut out = Vec::new();
    for (path, mode, content) in files {
        // ustar: a name of at most 100 bytes, or a prefix of at most 155 plus a name of 100.
        let (prefix, name) = if path.len() <= 100 {
            ("", path.as_str())
        } else {
            let cut = path
                .match_indices('/')
                .map(|(i, _)| i)
                .find(|i| *i <= 155 && path.len() - i - 1 <= 100 && path.len() - i - 1 > 0)
                .ok_or_else(|| format!("path too long for a tar header: {path}"))?;
            (&path[..cut], &path[cut + 1..])
        };
        let mut h = [0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        octal(&mut h[100..108], u64::from(*mode & 0o7777));
        octal(&mut h[108..116], 0); // uid
        octal(&mut h[116..124], 0); // gid
        octal(&mut h[124..136], content.len() as u64);
        octal(&mut h[136..148], 0); // mtime
        h[148..156].fill(b' '); // checksum placeholder
        h[156] = b'0'; // regular file
        h[257..263].copy_from_slice(b"ustar\0");
        h[263..265].copy_from_slice(b"00");
        h[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
        let sum: u64 = h.iter().map(|b| u64::from(*b)).sum();
        let chk = format!("{sum:06o}\0 ");
        h[148..156].copy_from_slice(chk.as_bytes());
        out.extend_from_slice(&h);
        out.extend_from_slice(content);
        let pad = (512 - content.len() % 512) % 512;
        out.extend(std::iter::repeat_n(0u8, pad));
    }
    out.extend(std::iter::repeat_n(0u8, 1024));
    Ok(out)
}

#[cfg(test)]
mod tests {

    #[test]
    fn tagged_demux_keeps_each_stream_and_its_partial_lines_apart() {
        let mut bytes = frame(1, b"out one\nout tw");
        bytes.extend(frame(2, b"err one\n"));
        bytes.extend(frame(1, b"o\n"));
        bytes.extend(frame(2, b"tail without newline"));
        // split mid-header and mid-payload, as a network read would
        let mut d = TaggedDemux::default();
        let mut got = d.push(&bytes[..5]);
        got.extend(d.push(&bytes[5..19]));
        got.extend(d.push(&bytes[19..]));
        got.extend(d.finish());
        assert_eq!(
            got,
            vec![
                (1, "out one".to_owned()),
                (2, "err one".to_owned()),
                (1, "out two".to_owned()),
                (2, "tail without newline".to_owned()),
            ]
        );
    }
    use super::*;

    #[test]
    fn tar_archives_have_valid_headers_and_padding() {
        let t = tar_archive(&[
            ("etc/app/a.conf".into(), 0o640, b"hello".to_vec()),
            ("b".into(), 0o644, vec![7u8; 512]),
        ])
        .unwrap();
        // 2 headers + 1 block + 1 block (512 bytes exactly) + 1024 end
        assert_eq!(t.len(), 512 + 512 + 512 + 512 + 1024);
        assert_eq!(&t[..14], b"etc/app/a.conf");
        assert_eq!(&t[257..262], b"ustar");
        assert_eq!(&t[100..107], b"0000640");
        assert_eq!(&t[124..135], b"00000000005");
        // checksum: sum of all header bytes with the checksum field as spaces
        let mut hdr = t[..512].to_vec();
        let stored = std::str::from_utf8(&hdr[148..154]).unwrap().to_owned();
        hdr[148..156].fill(b' ');
        let sum: u64 = hdr.iter().map(|b| *b as u64).sum();
        assert_eq!(stored, format!("{sum:06o}"));
        // a long path goes through the prefix field
        let long = format!("{}/{}", "d".repeat(90), "f".repeat(90));
        let t = tar_archive(&[(long.clone(), 0o644, vec![])]).unwrap();
        assert_eq!(&t[345..345 + 90], "d".repeat(90).as_bytes());
        assert_eq!(&t[..90], "f".repeat(90).as_bytes());
        assert!(tar_archive(&[("x".repeat(300), 0o644, vec![])]).is_err());
    }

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
