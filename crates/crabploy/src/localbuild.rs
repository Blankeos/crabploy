//! Building on this machine (a laptop or a CI runner) with Docker, for the server's platform:
//! - `crabploy deploy --build local` (ADR 0031): upload the image to the server, which loads it
//!   instead of building. No registry is involved.
//! - `build` with `image` (ADR 0033): push the image to that registry name; the server pulls it.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::RecvTimeoutError;

use crabploy_types::{code, local_image_ref, BuildRequest, PlatformResponse, UploadedImage};
use hyper::Method;

use crate::appfile::BuildPlan;
use crate::cli::{api_failure, send_upload};
use crate::http::Api;
use crate::output::Out;
use crate::wait;

/// The `docker` arguments of the build: for the server's platform, loaded into the local image
/// store under `tag`, with build arguments passed by NAME only (their values travel in the
/// environment of the `docker` process, so they are not in the process list).
pub fn buildx_args(
    platform: &str,
    tag: &str,
    dockerfile: &Path,
    arg_names: &[&str],
    no_cache: bool,
    context: &Path,
) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "buildx".into(),
        "build".into(),
        "--progress=plain".into(),
        "--platform".into(),
        platform.into(),
        "--load".into(),
        "-t".into(),
        tag.into(),
        "-f".into(),
        dockerfile.display().to_string(),
    ];
    if no_cache {
        a.push("--no-cache".into());
    }
    for n in arg_names {
        a.push("--build-arg".into());
        a.push((*n).into());
    }
    a.push(context.display().to_string());
    a
}

fn mb(b: u64) -> String {
    format!("{:.1} MB", b as f64 / 1024.0 / 1024.0)
}

/// `docker save` the image into a gzipped file. Returns (path, uncompressed bytes, compressed
/// bytes, sha256 of the compressed file).
fn save(tag: &str, dir: &Path) -> Result<(PathBuf, u64, u64, String), String> {
    use sha2::Digest;
    struct Hashing<W: Write> {
        inner: W,
        hash: sha2::Sha256,
        bytes: u64,
    }
    impl<W: Write> Write for Hashing<W> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let n = self.inner.write(buf)?;
            self.hash.update(&buf[..n]);
            self.bytes += n as u64;
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.inner.flush()
        }
    }
    let path = dir.join("image.tar.gz");
    let file = {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        o.open(&path)
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?
    };
    let mut gz = flate2::write::GzEncoder::new(
        Hashing {
            inner: std::io::BufWriter::new(file),
            hash: sha2::Sha256::new(),
            bytes: 0,
        },
        flate2::Compression::fast(),
    );
    let mut child = Command::new("docker")
        .args(["save", tag])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run docker save: {e}"))?;
    let mut stdout = child.stdout.take().expect("piped");
    let mut raw = 0u64;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = stdout
            .read(&mut buf)
            .map_err(|e| format!("docker save: {e}"))?;
        if n == 0 {
            break;
        }
        raw += n as u64;
        gz.write_all(&buf[..n])
            .map_err(|e| format!("cannot write the image file: {e}"))?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "docker save failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let mut w = gz.finish().map_err(|e| e.to_string())?;
    w.flush().map_err(|e| e.to_string())?;
    let sum: String = w
        .hash
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((path, raw, w.bytes, sum))
}

/// A private folder for the image file, removed with it.
struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Removes the local tag when done: the layers stay in Docker's cache for the next build.
struct Untag(String);
impl Drop for Untag {
    fn drop(&mut self) {
        let _ = Command::new("docker")
            .args(["image", "rm", "-f", &self.0])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Build one service's image on this machine, for the server's platform, tagged `tag`, and
/// leave it in the local image store. `uses` is the flag in error messages that led here.
async fn build_here(
    out: &Out,
    api: &Api,
    app: &str,
    plan: &BuildPlan,
    no_cache: bool,
    tag: &str,
    uses: &str,
) -> Result<(), i32> {
    // 1. Docker with buildx on this machine
    let has_buildx = wait::blocking(
        "Waiting for Docker on this machine to answer. Is it running? Ctrl+C stops.",
        || {
            Command::new("docker")
                .args(["buildx", "version"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
        },
    )
    .map(|s| s.success())
    .unwrap_or(false);
    if !has_buildx {
        return Err(out.fail(
            "usage",
            format!("{uses} builds with Docker on this machine, and `docker buildx` is not available here"),
            Some("Install Docker (Docker Desktop, OrbStack or Docker Engine with the buildx plugin), or build on the server: `build` without `image`, and no `--build local`."),
        ));
    }
    // 2. what the server runs
    let platform = api
        .json::<PlatformResponse>(Method::GET, "/v1/build/platform", None::<&()>)
        .await
        .map_err(|e| api_failure(out, e))?
        .platform;
    // 3. build
    if out.json {
        out.json_value(&serde_json::json!({
            "event": "build", "status": "started", "message": format!("on this machine, for {platform}"),
        }));
    } else {
        println!("-> building {app} on this machine for {platform}");
    }
    let names: Vec<&str> = plan.args.keys().map(String::as_str).collect();
    let dockerfile = plan.context.join(&plan.dockerfile);
    let args = buildx_args(&platform, tag, &dockerfile, &names, no_cache, &plan.context);
    let mut cmd = Command::new("docker");
    cmd.args(&args)
        .envs(&plan.args)
        .env("BUILDKIT_PROGRESS", "plain")
        .env("DOCKER_CLI_HINTS", "false")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let secrets: Vec<String> = plan
        .args
        .values()
        .filter(|v| v.len() >= 3)
        .cloned()
        .collect();
    let built = run_streaming(cmd, out.json, "build", secrets)
        .await
        .map_err(|e| out.fail("unexpected", e, None))?;
    if let Err(m) = built {
        return Err(out.fail(
            code::BUILD_FAILED,
            format!("the build failed on this machine: {m}"),
            Some("Nothing was sent to the server. The previous version is still serving."),
        ));
    }
    Ok(())
}

/// Run a Docker command, print its output as it comes (as `event` log lines with `--json`), and
/// return Ok, or the line that says what went wrong.
async fn run_streaming(
    mut cmd: Command,
    json: bool,
    event: &'static str,
    secrets: Vec<String>,
) -> Result<Result<(), String>, String> {
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let mut child = cmd.spawn().map_err(|e| format!("cannot run docker: {e}"))?;
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        for stream in [
            child
                .stdout
                .take()
                .map(|s| Box::new(s) as Box<dyn Read + Send>),
            child
                .stderr
                .take()
                .map(|s| Box::new(s) as Box<dyn Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for l in BufReader::new(stream).lines().map_while(Result::ok) {
                    if tx.send(l).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        let mut tail: std::collections::VecDeque<String> = Default::default();
        loop {
            let next = rx.recv_timeout(wait::QUIET).or_else(|e| match e {
                RecvTimeoutError::Timeout => {
                    wait::say(
                        "   (Docker is still working: nothing new for 15 seconds. Ctrl+C stops.)",
                    );
                    rx.recv().map_err(RecvTimeoutError::from)
                }
                e => Err(e),
            });
            let Ok(mut line) = next else { break };
            for s in &secrets {
                line = line.replace(s.as_str(), "***");
            }
            if json {
                println!(
                    "{}",
                    serde_json::json!({"event": event, "status": "log", "message": line})
                );
            } else {
                println!("   {line}");
            }
            if tail.len() == 24 {
                tail.pop_front();
            }
            tail.push_back(line);
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            let failing = tail
                .iter()
                .rev()
                .find(|l| {
                    let l = l.to_ascii_lowercase();
                    l.contains("error") || l.contains("denied") || l.contains("unauthorized")
                })
                .cloned()
                .unwrap_or_else(|| format!("docker {event} exited with an error"));
            Err(failing.trim_start_matches("ERROR:").trim().to_owned())
        }
    })
    .await
    .map_err(|e| e.to_string())
}

/// The registry host of an image name: `ghcr.io/you/app` -> `ghcr.io`; `you/app` -> Docker Hub.
pub fn registry_of(image: &str) -> String {
    match image.split_once('/') {
        Some((first, _)) if first.contains('.') || first.contains(':') || first == "localhost" => {
            first.to_owned()
        }
        _ => "docker.io".into(),
    }
}

/// A push that failed for want of credentials says how to log in; other failures as they are.
pub fn push_failure(image: &str, detail: &str) -> (String, String) {
    let d = detail.to_ascii_lowercase();
    let auth = [
        "unauthorized",
        "denied",
        "authentication required",
        "no basic auth",
        "forbidden",
    ]
    .iter()
    .any(|w| d.contains(w));
    let registry = registry_of(image);
    if auth {
        (
            format!("push failed: this machine is not logged in to {registry} ({detail})"),
            format!("Run `docker login {registry}` here (in GitHub Actions: docker/login-action). Nothing reached the server; the previous version is still serving."),
        )
    } else {
        (
            format!("push to {image} failed: {detail}"),
            "Nothing reached the server; the previous version is still serving.".into(),
        )
    }
}

/// `build` + `image` (ADR 0033): build here for the server's platform, push the image to the
/// registry under `image_ref`, and leave the pull to the server.
pub async fn build_and_push(
    out: &Out,
    api: &Api,
    app: &str,
    plan: &BuildPlan,
    no_cache: bool,
    image_ref: &str,
) -> Result<(), i32> {
    build_here(
        out,
        api,
        app,
        plan,
        no_cache,
        image_ref,
        "`build` with `image`",
    )
    .await?;
    if out.json {
        out.json_value(&serde_json::json!({
            "event": "push", "status": "started", "message": image_ref,
        }));
    } else {
        println!("-> pushing {image_ref}");
    }
    let mut cmd = Command::new("docker");
    cmd.args(["push", image_ref])
        .env("DOCKER_CLI_HINTS", "false")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let pushed = run_streaming(cmd, out.json, "push", Vec::new())
        .await
        .map_err(|e| out.fail("unexpected", e, None))?;
    if let Err(detail) = pushed {
        let (msg, hint) = push_failure(image_ref, &detail);
        return Err(out.fail(code::BUILD_FAILED, msg, Some(&hint)));
    }
    if out.json {
        out.json_value(
            &serde_json::json!({ "event": "push", "status": "ok", "message": image_ref }),
        );
    }
    Ok(())
}

/// Build one service's image here and upload it. Returns the build request for the deploy.
pub async fn build_and_upload(
    out: &Out,
    api: &Api,
    app: &str,
    plan: &BuildPlan,
    no_cache: bool,
    upload_id: String,
) -> Result<BuildRequest, i32> {
    let tag = local_image_ref(app, &upload_id);
    let built = build_here(out, api, app, plan, no_cache, &tag, "`--build local`").await;
    let _untag = Untag(tag.clone());
    built?;
    // 4. save and compress
    let dir = std::env::temp_dir().join(format!("crabploy-image-{upload_id}"));
    let mut mk = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut mk, 0o700);
    mk.create(&dir).map_err(|e| {
        out.fail(
            "unexpected",
            format!("cannot create {}: {e}", dir.display()),
            None,
        )
    })?;
    let _tmp = TempDir(dir.clone());
    let t = tag.clone();
    wait::say(&format!("-> packing the image for {app}"));
    let (path, raw, packed, sha256) = tokio::task::spawn_blocking(move || save(&t, &dir))
        .await
        .map_err(|e| out.fail("unexpected", e.to_string(), None))?
        .map_err(|m| out.fail("unexpected", m, None))?;
    // 5. upload
    if out.json {
        out.json_value(&serde_json::json!({
            "event": "upload", "status": "started", "kind": "image", "bytes": packed, "image_bytes": raw,
        }));
    } else {
        println!(
            "-> uploading the image for {app} ({}, {} unpacked)",
            mb(packed),
            mb(raw)
        );
    }
    send_upload(out, api, app, &upload_id, &path, packed, true).await?;
    Ok(BuildRequest {
        context: upload_id,
        args: Default::default(),
        no_cache,
        image: Some(UploadedImage {
            tag,
            bytes: raw,
            sha256,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_build_targets_the_servers_platform_and_keeps_argument_values_off_the_command_line() {
        let a = buildx_args(
            "linux/arm64",
            "crabploy.local/shop:0123456789abcdef",
            Path::new("web/Dockerfile.prod"),
            &["NPM_TOKEN"],
            true,
            Path::new("web"),
        );
        let joined = a.join(" ");
        assert!(joined.contains("--platform linux/arm64"), "{joined}");
        assert!(
            joined.contains("--load"),
            "the image must land in the local store to be saved"
        );
        assert!(
            joined.contains("-t crabploy.local/shop:0123456789abcdef"),
            "{joined}"
        );
        assert!(joined.contains("-f web/Dockerfile.prod"), "{joined}");
        assert!(joined.contains("--no-cache"), "{joined}");
        // the name only: `--build-arg NPM_TOKEN` takes the value from the environment
        let i = a.iter().position(|x| x == "--build-arg").unwrap();
        assert_eq!(a[i + 1], "NPM_TOKEN");
        assert_eq!(a.last().unwrap(), "web", "the context comes last");
    }

    #[test]
    fn a_push_without_a_login_says_which_registry_to_log_in_to() {
        let (msg, hint) = push_failure(
            "ghcr.io/you/app:main-abc1234",
            "unauthorized: authentication required",
        );
        assert!(msg.starts_with("push failed"), "{msg}");
        assert!(hint.contains("`docker login ghcr.io`"), "{hint}");
        let (_, hint) = push_failure(
            "you/app:1",
            "denied: requested access to the resource is denied",
        );
        assert!(
            hint.contains("`docker login docker.io`"),
            "Docker Hub: {hint}"
        );
        let (_, hint) = push_failure("localhost:5000/app:1", "unauthorized");
        assert!(hint.contains("`docker login localhost:5000`"), "{hint}");
        let (msg, hint) = push_failure("ghcr.io/you/app:1", "connection refused");
        assert!(
            msg.contains("connection refused") && !hint.contains("docker login"),
            "{msg} / {hint}"
        );
    }
}
