//! A small S3 client for backups (ADR 0026): signed requests built by `rusty-s3`, sent with
//! the HTTP client the daemon already links (`hyper` with `rustls`). Path-style addressing,
//! which Cloudflare R2 and MinIO accept. Objects are streamed from and to files.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use crabploy_types::BackupConfig;
use http_body_util::BodyExt;
use hyper::{Method, Request};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::TokioExecutor;
use rusty_s3::actions::ListObjectsV2;
use rusty_s3::{Bucket, Credentials, S3Action, UrlStyle};
use tokio::io::AsyncWriteExt;

use crate::body::FileBody;

/// Signed URLs are used right away; five minutes covers a slow start.
const SIGN_FOR: Duration = Duration::from_secs(300);
/// One object may take this long to move (a large dump over a slow link).
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(2 * 3600);

pub struct S3 {
    bucket: Bucket,
    creds: Credentials,
    client: Client<HttpsConnector<HttpConnector>, FileBody>,
}

impl S3 {
    pub fn new(cfg: &BackupConfig) -> Result<Self, String> {
        let endpoint: url::Url = cfg
            .endpoint
            .trim()
            .parse()
            .map_err(|e| format!("endpoint {:?}: {e}", cfg.endpoint))?;
        let style = if cfg.path_style {
            UrlStyle::Path
        } else {
            UrlStyle::VirtualHost
        };
        let bucket = Bucket::new(endpoint, style, cfg.bucket.clone(), cfg.region.clone())
            .map_err(|e| format!("endpoint: {e}"))?;
        let creds = Credentials::new(cfg.access_key.clone(), cfg.secret_key.clone());
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let https = HttpsConnectorBuilder::new()
            .with_provider_and_webpki_roots(provider)
            .map_err(|e| format!("tls: {e}"))?
            .https_or_http()
            .enable_http1()
            .build();
        let client = Client::builder(TokioExecutor::new()).build(https);
        Ok(Self {
            bucket,
            creds,
            client,
        })
    }

    async fn send(
        &self,
        method: Method,
        url: url::Url,
        body: FileBody,
    ) -> Result<hyper::Response<hyper::body::Incoming>, String> {
        let req = Request::builder()
            .method(method)
            .uri(url.as_str())
            .body(body)
            .map_err(|e| e.to_string())?;
        tokio::time::timeout(TRANSFER_TIMEOUT, self.client.request(req))
            .await
            .map_err(|_| "the storage server did not answer in time".to_string())?
            .map_err(|e| format!("cannot reach the storage endpoint: {e}"))
    }

    async fn fail(resp: hyper::Response<hyper::body::Incoming>, what: &str) -> String {
        let status = resp.status();
        let text = match resp.into_body().collect().await {
            Ok(b) => String::from_utf8_lossy(&b.to_bytes()).into_owned(),
            Err(_) => String::new(),
        };
        // S3 errors are XML: <Code>NoSuchBucket</Code><Message>...</Message>
        let pick = |tag: &str| {
            let open = format!("<{tag}>");
            let close = format!("</{tag}>");
            text.split_once(&open)
                .and_then(|(_, r)| r.split_once(&close))
                .map(|(v, _)| v.to_owned())
        };
        let detail = match (pick("Code"), pick("Message")) {
            (Some(c), Some(m)) => format!("{c}: {m}"),
            (Some(c), None) => c,
            _ => text.chars().take(200).collect(),
        };
        format!("{what}: storage answered {status} {detail}")
    }

    /// Create the bucket (used by tests and by setup helpers; an existing bucket is fine).
    pub async fn create_bucket(&self) -> Result<(), String> {
        let url = rusty_s3::actions::CreateBucket::new(&self.bucket, &self.creds).sign(SIGN_FOR);
        let resp = self
            .send(Method::PUT, url, FileBody::from_bytes(Vec::new()))
            .await?;
        let status = resp.status();
        if status.is_success() {
            return Ok(());
        }
        let msg = Self::fail(resp, "create the bucket").await;
        if msg.contains("BucketAlreadyOwnedByYou") || msg.contains("BucketAlreadyExists") {
            Ok(())
        } else {
            Err(msg)
        }
    }

    pub async fn put_file(&self, key: &str, path: &Path) -> Result<u64, String> {
        let body = FileBody::open(path)
            .await
            .map_err(|e| format!("{}: {e}", path.display()))?;
        self.put_body(key, body).await
    }

    pub async fn put_bytes(&self, key: &str, data: Vec<u8>) -> Result<u64, String> {
        self.put_body(key, FileBody::from_bytes(data)).await
    }

    async fn put_body(&self, key: &str, body: FileBody) -> Result<u64, String> {
        let len = body.len();
        let url = self
            .bucket
            .put_object(Some(&self.creds), key)
            .sign(SIGN_FOR);
        let resp = self.send(Method::PUT, url, body).await?;
        if resp.status().is_success() {
            Ok(len)
        } else {
            Err(Self::fail(resp, &format!("upload {key}")).await)
        }
    }

    /// Download `key` into `dest` (created or replaced). Returns the number of bytes. More than
    /// `max` bytes (the size the bucket listed for the object) is refused and the partial file
    /// removed: a bucket that streams without end cannot fill the server's disk.
    pub async fn get_to_file(&self, key: &str, dest: &Path, max: u64) -> Result<u64, String> {
        let url = self
            .bucket
            .get_object(Some(&self.creds), key)
            .sign(SIGN_FOR);
        let resp = self
            .send(Method::GET, url, FileBody::from_bytes(Vec::new()))
            .await?;
        if !resp.status().is_success() {
            return Err(Self::fail(resp, &format!("download {key}")).await);
        }
        let mut file = tokio::fs::File::create(dest)
            .await
            .map_err(|e| format!("{}: {e}", dest.display()))?;
        let mut body = resp.into_body();
        let mut total = 0u64;
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|e| format!("download {key}: {e}"))?;
            if let Some(data) = frame.data_ref() {
                total += data.len() as u64;
                if total > max {
                    drop(file);
                    let _ = tokio::fs::remove_file(dest).await;
                    return Err(format!(
                        "download {key}: the storage sent more than the {max} bytes it listed"
                    ));
                }
                file.write_all(data)
                    .await
                    .map_err(|e| format!("{}: {e}", dest.display()))?;
            }
        }
        file.flush().await.map_err(|e| e.to_string())?;
        Ok(total)
    }

    pub async fn get_bytes(&self, key: &str, max: usize) -> Result<Bytes, String> {
        let url = self
            .bucket
            .get_object(Some(&self.creds), key)
            .sign(SIGN_FOR);
        let resp = self
            .send(Method::GET, url, FileBody::from_bytes(Vec::new()))
            .await?;
        if !resp.status().is_success() {
            return Err(Self::fail(resp, &format!("download {key}")).await);
        }
        let b = http_body_util::Limited::new(resp.into_body(), max)
            .collect()
            .await
            .map_err(|e| format!("download {key}: {e}"))?
            .to_bytes();
        Ok(b)
    }

    pub async fn delete(&self, key: &str) -> Result<(), String> {
        let url = self
            .bucket
            .delete_object(Some(&self.creds), key)
            .sign(SIGN_FOR);
        let resp = self
            .send(Method::DELETE, url, FileBody::from_bytes(Vec::new()))
            .await?;
        // S3 answers 204 whether or not the key existed
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(Self::fail(resp, &format!("delete {key}")).await)
        }
    }

    /// Does the bucket keep old versions of objects? Then a deleted backup is only hidden and
    /// still takes space (Backblaze B2's default, "keep all versions"). `None` when the storage
    /// does not answer the question (not every S3-compatible service has versioning).
    pub async fn keeps_old_versions(&self) -> Result<Option<bool>, String> {
        let url = rusty_s3::signing::sign(
            &jiff::Timestamp::now(),
            rusty_s3::Method::Get,
            self.bucket.base_url().clone(),
            self.creds.key(),
            self.creds.secret(),
            self.creds.token(),
            self.bucket.region(),
            SIGN_FOR.as_secs(),
            std::iter::once(("versioning", "")),
            std::iter::empty(),
        );
        let resp = self
            .send(Method::GET, url, FileBody::from_bytes(Vec::new()))
            .await?;
        if !resp.status().is_success() {
            return Ok(None);
        }
        let bytes = resp
            .into_body()
            .collect()
            .await
            .map_err(|e| format!("read the bucket's versioning: {e}"))?
            .to_bytes();
        Ok(Some(versioning_enabled(&String::from_utf8_lossy(&bytes))))
    }

    /// Every object whose key starts with `prefix`, as (key, size).
    pub async fn list(&self, prefix: &str) -> Result<Vec<(String, u64)>, String> {
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut action = self.bucket.list_objects_v2(Some(&self.creds));
            action.with_prefix(prefix);
            if let Some(t) = &token {
                action.with_continuation_token(t.as_str());
            }
            let url = action.sign(SIGN_FOR);
            let resp = self
                .send(Method::GET, url, FileBody::from_bytes(Vec::new()))
                .await?;
            if !resp.status().is_success() {
                return Err(Self::fail(resp, "list the bucket").await);
            }
            let bytes = resp
                .into_body()
                .collect()
                .await
                .map_err(|e| format!("list the bucket: {e}"))?
                .to_bytes();
            let text = String::from_utf8_lossy(&bytes);
            let parsed = ListObjectsV2::parse_response(&text)
                .map_err(|e| format!("list the bucket: unexpected answer ({e})"))?;
            for o in parsed.contents {
                out.push((o.key, o.size.unwrap_or(0)));
            }
            match parsed.next_continuation_token {
                Some(t) if !t.is_empty() => token = Some(t),
                _ => break,
            }
        }
        Ok(out)
    }
}

/// `<Status>Enabled</Status>` in a GetBucketVersioning answer. "Suspended" keeps the versions
/// made so far but makes no new ones, so it is not counted; no status means never enabled.
pub fn versioning_enabled(xml: &str) -> bool {
    xml.split_once("<Status>")
        .and_then(|(_, r)| r.split_once("</Status>"))
        .is_some_and(|(v, _)| v.trim() == "Enabled")
}

#[cfg(test)]
mod versioning_tests {
    use super::versioning_enabled;

    #[test]
    fn a_bucket_that_keeps_every_version_is_recognised() {
        // Backblaze B2's answer for a bucket with its default "keep all versions" lifecycle
        let b2 = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<VersioningConfiguration xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
    <Status>Enabled</Status>
</VersioningConfiguration>"#;
        assert!(versioning_enabled(b2));
        let never = r#"<VersioningConfiguration xmlns="http://s3.amazonaws.com/doc/2006-03-01/"/>"#;
        assert!(!versioning_enabled(never));
        assert!(!versioning_enabled(
            "<VersioningConfiguration><Status>Suspended</Status></VersioningConfiguration>"
        ));
    }
}
