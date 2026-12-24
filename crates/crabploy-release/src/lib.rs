//! Crabploy releases (ADR 0036): which one is the newest, whether two versions work together, and
//! downloading a release archive with its checksum checked. Used by `crabploy upgrade` (the client
//! replaces itself) and by `crabployd upgrade` (the server, also behind `crabploy server upgrade`
//! and the dashboard).
//!
//! Releases are GitHub releases made by cargo-dist: `<app>-<target>.tar.gz` with a `.sha256` file
//! next to it. While the repository is private every request needs a GitHub token that can read
//! it; once it is public, none does.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper::body::Incoming;
use hyper::{Request, Response};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Where the releases are published.
pub const REPO: &str = "Blankeos/crabploy";
/// GitHub's API.
pub const API: &str = "https://api.github.com";
/// A downloaded archive larger than this is refused.
const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;

/// major.minor.patch. A pre-release or build suffix (`-rc.1`, `+abc`) is ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    /// Reads `v0.3.1`, `0.3.1`, `0.3.1-rc.1`, or a `--version` line like `crabployd 0.3.1 (abc123)`.
    pub fn parse(s: &str) -> Option<Version> {
        let word = s.split_whitespace().find(|w| {
            w.trim_start_matches('v')
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit())
        })?;
        let core = word.trim_start_matches('v').split(['-', '+']).next()?;
        let mut parts = core.split('.');
        let mut n = || parts.next().and_then(|p| p.parse::<u64>().ok());
        let v = Version {
            major: n()?,
            minor: n()?,
            patch: n()?,
        };
        n().is_none().then_some(v)
    }

    /// The version of this build (the workspace version).
    pub fn this_build() -> Version {
        Version::parse(env!("CARGO_PKG_VERSION")).expect("the workspace version is x.y.z")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// The compatibility rule: a client and a server work together when their major and minor numbers
/// are the same (0.3.1 with 0.3.4). Anything else gets a warning, never a refusal.
pub fn compatible(a: Version, b: Version) -> bool {
    a.major == b.major && a.minor == b.minor
}

/// What to tell someone whose client and server do not match, or None when they do.
pub fn compatibility_warning(client: Version, server: Version) -> Option<String> {
    if compatible(client, server) {
        None
    } else if client < server {
        Some(format!(
            "this crabploy is {client} and the server runs {server}: they may not work together. Update this client: `crabploy upgrade`."
        ))
    } else {
        Some(format!(
            "this crabploy is {client} and the server runs {server}: they may not work together. Update the server: `crabploy server upgrade` (Owner), or `sudo crabployd upgrade` on the server."
        ))
    }
}

/// The target this binary was built for, as cargo-dist names its archives.
pub fn this_target() -> Option<&'static str> {
    if cfg!(all(target_arch = "x86_64", target_os = "linux")) {
        Some("x86_64-unknown-linux-musl")
    } else if cfg!(all(target_arch = "aarch64", target_os = "linux")) {
        Some("aarch64-unknown-linux-musl")
    } else if cfg!(all(target_arch = "aarch64", target_os = "macos")) {
        Some("aarch64-apple-darwin")
    } else if cfg!(all(target_arch = "x86_64", target_os = "macos")) {
        Some("x86_64-apple-darwin")
    } else {
        None
    }
}

/// `crabployd-x86_64-unknown-linux-musl.tar.gz`
pub fn archive_name(app: &str, target: &str) -> String {
    format!("{app}-{target}.tar.gz")
}

/// Where releases are looked up, and the token for a private repository.
#[derive(Debug, Clone)]
pub struct Source {
    /// GitHub's API, or a mirror or stand-in with the same shape (`CRABPLOY_API_URL`).
    pub api: String,
    /// `owner/name` (`CRABPLOY_REPO`).
    pub repo: String,
    /// A GitHub token that can read the repository. Needed while it is private.
    pub token: Option<String>,
}

impl Source {
    /// GitHub and this project, unless `CRABPLOY_API_URL` or `CRABPLOY_REPO` say otherwise.
    pub fn from_env(token: Option<String>) -> Source {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        Source {
            api: var("CRABPLOY_API_URL")
                .unwrap_or_else(|| API.into())
                .trim_end_matches('/')
                .to_owned(),
            repo: var("CRABPLOY_REPO").unwrap_or_else(|| REPO.into()),
            token: token.filter(|t| !t.trim().is_empty()),
        }
    }
}

/// A release, as GitHub's API describes it (only the fields used).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    /// The API address (works with a token, for a private repository).
    pub url: String,
    /// The public download address.
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

impl Release {
    pub fn version(&self) -> Option<Version> {
        Version::parse(&self.tag_name)
    }

    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name == name)
    }
}

/// The checksum in a `.sha256` file: its first word, when that is 64 hex characters.
pub fn parse_sha256(text: &str) -> Option<String> {
    let first = text.split_whitespace().next()?.to_ascii_lowercase();
    (first.len() == 64 && first.chars().all(|c| c.is_ascii_hexdigit())).then_some(first)
}

/// The SHA-256 of a file, in hex.
pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f =
        std::fs::File::open(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

type HttpClient = Client<HttpsConnector<HttpConnector>, Empty<Bytes>>;

fn client() -> HttpClient {
    let mut http = HttpConnector::new();
    http.enforce_http(false);
    http.set_connect_timeout(Some(Duration::from_secs(10)));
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

/// `scheme://host:port` of an absolute URL.
fn origin(url: &str) -> Option<String> {
    let uri: hyper::Uri = url.parse().ok()?;
    Some(format!(
        "{}://{}",
        uri.scheme_str()?,
        uri.authority()?.as_str()
    ))
}

/// GET `url`, following redirects (GitHub sends downloads to another host). The token goes only
/// to the host it was meant for: never along a redirect to another one.
async fn get(
    client: &HttpClient,
    src: &Source,
    url: &str,
    accept: &str,
    auth: bool,
) -> Result<Response<Incoming>, String> {
    let token_origin = origin(url);
    let mut url = url.to_owned();
    for _ in 0..6 {
        let mut req = Request::get(&url)
            .header("user-agent", "crabploy-upgrade")
            .header("accept", accept);
        if let (true, Some(t)) = (auth, &src.token) {
            if origin(&url) == token_origin {
                req = req.header("authorization", format!("Bearer {t}"));
            }
        }
        let req = req
            .body(Empty::new())
            .map_err(|e| format!("bad address {url}: {e}"))?;
        let resp = tokio::time::timeout(Duration::from_secs(30), client.request(req))
            .await
            .map_err(|_| {
                format!(
                    "no answer from {} within 30 s",
                    origin(&url).unwrap_or_default()
                )
            })?
            .map_err(|e| format!("cannot reach {}: {e}", origin(&url).unwrap_or_default()))?;
        if resp.status().is_redirection() {
            let loc = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| format!("{url} redirected without a location"))?;
            url = if loc.starts_with('/') {
                format!("{}{loc}", origin(&url).unwrap_or_default())
            } else {
                loc.to_owned()
            };
            continue;
        }
        return Ok(resp);
    }
    Err(format!("too many redirects from {url}"))
}

/// How long a transfer may stand still. A slow one is fine; a dead one would wait forever.
const STALLED: Duration = Duration::from_secs(60);

async fn body_text(resp: Response<Incoming>) -> String {
    match tokio::time::timeout(STALLED, resp.into_body().collect()).await {
        Ok(Ok(b)) => String::from_utf8_lossy(&b.to_bytes())
            .chars()
            .take(300)
            .collect(),
        _ => String::new(),
    }
}

/// The newest published release.
pub async fn latest(src: &Source) -> Result<Release, String> {
    release(src, None).await
}

/// A release by its tag (`v0.3.1`), or the newest one.
pub async fn release(src: &Source, tag: Option<&str>) -> Result<Release, String> {
    let which = match tag {
        None => "latest".to_owned(),
        Some(t) => format!("tags/{t}"),
    };
    let url = format!("{}/repos/{}/releases/{which}", src.api, src.repo);
    let resp = get(&client(), src, &url, "application/vnd.github+json", true).await?;
    let status = resp.status().as_u16();
    match status {
        200 => {
            let text = tokio::time::timeout(STALLED, resp.into_body().collect())
                .await
                .map_err(|_| "GitHub stopped answering for 60 s".to_owned())?
                .map_err(|e| format!("reading the release from GitHub: {e}"))?
                .to_bytes();
            serde_json::from_slice(&text).map_err(|e| format!("unreadable release from GitHub: {e}"))
        }
        404 if src.token.is_none() => Err(format!(
            "no release {} found for {}. A private repository needs a token: sudo crabployd upgrade token set",
            tag.unwrap_or("(latest)"),
            src.repo
        )),
        404 => Err(format!(
            "no release {} found for {} (or the token cannot read the repository)",
            tag.unwrap_or("(latest)"),
            src.repo
        )),
        401 | 403 => Err(format!(
            "GitHub refused the request ({status}): the token is wrong or expired, or the rate limit was hit. {}",
            body_text(resp).await
        )),
        _ => Err(format!("GitHub answered {status}: {}", body_text(resp).await)),
    }
}

/// Download one asset into `dest`. With a token through the API (a private repository), without
/// one from the public download address.
pub async fn download(src: &Source, asset: &Asset, dest: &Path) -> Result<u64, String> {
    use tokio::io::AsyncWriteExt;
    let client = client();
    let resp = if src.token.is_some() {
        get(&client, src, &asset.url, "application/octet-stream", true).await?
    } else {
        get(
            &client,
            src,
            &asset.browser_download_url,
            "application/octet-stream",
            false,
        )
        .await?
    };
    if resp.status().as_u16() != 200 {
        let s = resp.status().as_u16();
        return Err(format!(
            "downloading {} failed ({s}): {}",
            asset.name,
            body_text(resp).await
        ));
    }
    let mut file = tokio::fs::File::create(dest)
        .await
        .map_err(|e| format!("cannot write {}: {e}", dest.display()))?;
    let mut body = resp.into_body();
    let mut total = 0u64;
    while let Some(frame) = tokio::time::timeout(STALLED, body.frame())
        .await
        .map_err(|_| {
            format!(
                "downloading {} stopped: nothing arrived for 60 s",
                asset.name
            )
        })?
    {
        let frame = frame.map_err(|e| format!("downloading {}: {e}", asset.name))?;
        if let Some(chunk) = frame.data_ref() {
            total += chunk.len() as u64;
            if total > MAX_DOWNLOAD {
                return Err(format!(
                    "{} is larger than {MAX_DOWNLOAD} bytes",
                    asset.name
                ));
            }
            file.write_all(chunk)
                .await
                .map_err(|e| format!("cannot write {}: {e}", dest.display()))?;
        }
    }
    file.flush().await.map_err(|e| e.to_string())?;
    Ok(total)
}

/// Download `<app>-<target>.tar.gz` of `release` and its `.sha256`, check the checksum, and unpack
/// the `app` binary into `dir`. Returns the path of the binary (mode 0755).
pub async fn fetch_binary(
    src: &Source,
    release: &Release,
    app: &str,
    target: &str,
    dir: &Path,
) -> Result<PathBuf, String> {
    let name = archive_name(app, target);
    let archive = release
        .asset(&name)
        .ok_or_else(|| format!("release {} has no {name}", release.tag_name))?;
    let sums = release.asset(&format!("{name}.sha256")).ok_or_else(|| {
        format!(
            "release {} has no {name}.sha256: not installing an unchecked binary",
            release.tag_name
        )
    })?;
    let archive_path = dir.join(&name);
    let sum_path = dir.join(format!("{name}.sha256"));
    download(src, archive, &archive_path).await?;
    download(src, sums, &sum_path).await?;
    let text = std::fs::read_to_string(&sum_path).map_err(|e| e.to_string())?;
    let want = parse_sha256(&text).ok_or_else(|| format!("no checksum in {name}.sha256"))?;
    let got = sha256_file(&archive_path)?;
    if got != want {
        return Err(format!(
            "checksum mismatch for {name} (expected {want}, got {got}): not installing it"
        ));
    }
    let out = dir.join(app);
    unpack_binary(&archive_path, app, &out)?;
    Ok(out)
}

/// Copy the regular file named `app` (at any depth) out of a `.tar.gz`.
fn unpack_binary(archive: &Path, app: &str, out: &Path) -> Result<(), String> {
    let f = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(f));
    let entries = tar
        .entries()
        .map_err(|e| format!("unreadable archive: {e}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("unreadable archive: {e}"))?;
        let is_it = entry
            .path()
            .ok()
            .and_then(|p| p.file_name().map(|n| n == app))
            .unwrap_or(false);
        if is_it && entry.header().entry_type().is_file() {
            let mut file = std::fs::File::create(out)
                .map_err(|e| format!("cannot write {}: {e}", out.display()))?;
            std::io::copy(&mut entry, &mut file).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(out, std::fs::Permissions::from_mode(0o755))
                    .map_err(|e| e.to_string())?;
            }
            return Ok(());
        }
    }
    Err(format!("the archive has no {app} in it"))
}

#[cfg(test)]
mod tests;
