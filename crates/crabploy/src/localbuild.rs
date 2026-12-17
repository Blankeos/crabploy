//! `crabploy deploy --build local` (ADR 0031): build the image on this machine (a laptop or a
//! CI runner) with Docker, for the server's platform, and upload it to the server, which loads
//! it instead of building. No registry is involved.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crabploy_types::{code, local_image_ref, BuildRequest, PlatformResponse, UploadedImage};
use hyper::Method;

use crate::appfile::BuildPlan;
use crate::cli::{api_failure, send_upload};
use crate::http::Api;
use crate::output::Out;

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
    let file = std::fs::File::create(&path)
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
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

/// Build one service's image here and upload it. Returns the build request for the deploy.
pub async fn build_and_upload(
    out: &Out,
    api: &Api,
    app: &str,
    plan: &BuildPlan,
    no_cache: bool,
    upload_id: String,
) -> Result<BuildRequest, i32> {
    // 1. Docker with buildx on this machine
    let has_buildx = Command::new("docker")
        .args(["buildx", "version"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !has_buildx {
        return Err(out.fail(
            "usage",
            "`--build local` builds with Docker on this machine, and `docker buildx` is not available here",
            Some("Install Docker (Docker Desktop, OrbStack or Docker Engine with the buildx plugin), or build on the server: `crabploy deploy --build server`."),
        ));
    }
    // 2. what the server runs
    let platform = api
        .json::<PlatformResponse>(Method::GET, "/v1/build/platform", None::<&()>)
        .await
        .map_err(|e| api_failure(out, e))?
        .platform;
    let tag = local_image_ref(app, &upload_id);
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
    let args = buildx_args(
        &platform,
        &tag,
        &dockerfile,
        &names,
        no_cache,
        &plan.context,
    );
    let mut cmd = Command::new("docker");
    cmd.args(&args)
        .envs(&plan.args)
        .env("BUILDKIT_PROGRESS", "plain")
        .env("DOCKER_CLI_HINTS", "false")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let json = out.json;
    let secrets: Vec<String> = plan
        .args
        .values()
        .filter(|v| v.len() >= 3)
        .cloned()
        .collect();
    let built = tokio::task::spawn_blocking(move || -> Result<(), String> {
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
        for raw in rx {
            let mut line = raw;
            for s in &secrets {
                line = line.replace(s.as_str(), "***");
            }
            if json {
                println!(
                    "{}",
                    serde_json::json!({"event": "build", "status": "log", "message": line})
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
                .find(|l| l.contains("ERROR") || l.contains("error:"))
                .cloned()
                .unwrap_or_else(|| "docker build exited with an error".into());
            Err(failing.trim_start_matches("ERROR:").trim().to_owned())
        }
    })
    .await
    .map_err(|e| out.fail("unexpected", e.to_string(), None))?;
    let _untag = Untag(tag.clone());
    if let Err(m) = built {
        return Err(out.fail(
            code::BUILD_FAILED,
            format!("the build failed on this machine: {m}"),
            Some("Nothing was sent to the server. The previous version is still serving."),
        ));
    }
    // 4. save and compress
    let dir = std::env::temp_dir().join(format!("crabploy-image-{upload_id}"));
    std::fs::create_dir_all(&dir).map_err(|e| {
        out.fail(
            "unexpected",
            format!("cannot create {}: {e}", dir.display()),
            None,
        )
    })?;
    let _tmp = TempDir(dir.clone());
    let t = tag.clone();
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
}
