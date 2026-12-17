//! The S3 client and the encrypted object round trip, against a real S3 server (Versity S3
//! Gateway in a throwaway container). Needs Docker and CRABPLOY_TEST_REAL_IMAGES=1 (it pulls
//! the server image from Docker Hub).

mod common;

use common::*;
use crabployd::backup;
use crabployd::s3::S3;

async fn server() -> Option<S3Server> {
    if std::env::var("CRABPLOY_TEST_REAL_IMAGES").is_err() {
        eprintln!("SKIPPED: set CRABPLOY_TEST_REAL_IMAGES=1 to pull the S3 test server");
        return None;
    }
    if !docker_available() {
        if std::env::var("CRABPLOY_REQUIRE_DOCKER").is_ok() {
            panic!("Docker is required but unavailable");
        }
        eprintln!("SKIPPED: no Docker");
        return None;
    }
    let s = S3Server::start().await;
    assert!(s.is_some(), "the S3 test server did not start");
    s
}

fn tmp() -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("crabploy-s3t-{}", crabployd::util::random_hex(4)));
    std::fs::create_dir_all(&p).unwrap();
    p
}

#[tokio::test(flavor = "multi_thread")]
async fn objects_round_trip_list_and_delete_with_a_real_s3_server() {
    let Some(srv) = server().await else { return };
    let dir = tmp();
    let (_, public) = crabployd::crypto::new_identity();
    let cfg = srv.config("backups", vec![public]);
    let s3 = S3::new(&cfg).unwrap();
    s3.create_bucket().await.unwrap();

    // a 24 MB object streams up and down unchanged
    let src = dir.join("big");
    let data: Vec<u8> = (0..6_000_000u32).flat_map(|i| i.to_le_bytes()).collect();
    std::fs::write(&src, &data).unwrap();
    assert_eq!(s3.put_file("crabploy/test/big.bin", &src).await.unwrap(), data.len() as u64);
    let dst = dir.join("big.back");
    assert_eq!(s3.get_to_file("crabploy/test/big.bin", &dst).await.unwrap(), data.len() as u64);
    assert_eq!(std::fs::read(&dst).unwrap(), data);

    // small objects, listing with a prefix and across more than one page (a page is 1000 keys)
    let mut tasks = Vec::new();
    for i in 0..1010 {
        let s3 = S3::new(&cfg).unwrap();
        tasks.push(tokio::spawn(async move {
            s3.put_bytes(&format!("crabploy/test/many/{i:05}"), vec![b'x'; 3]).await.unwrap();
        }));
        if tasks.len() >= 24 {
            for t in tasks.drain(..) {
                t.await.unwrap();
            }
        }
    }
    for t in tasks {
        t.await.unwrap();
    }
    let listed = s3.list("crabploy/test/many/").await.unwrap();
    assert_eq!(listed.len(), 1010, "every page is followed");
    assert!(listed.iter().all(|(_, size)| *size == 3));
    assert_eq!(s3.list("crabploy/test/big").await.unwrap().len(), 1);

    s3.delete("crabploy/test/big.bin").await.unwrap();
    assert!(s3.list("crabploy/test/big").await.unwrap().is_empty());
    // a missing object is a clear error, not a hang or an empty file
    let err = s3.get_to_file("crabploy/test/nothing", &dir.join("none")).await.unwrap_err();
    assert!(err.contains("404") || err.contains("NoSuchKey"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_credentials_and_a_missing_bucket_are_explained() {
    let Some(srv) = server().await else { return };
    let (_, public) = crabployd::crypto::new_identity();
    let good = srv.config("probe-bucket", vec![public.clone()]);
    S3::new(&good).unwrap().create_bucket().await.unwrap();
    backup::probe(&good).await.expect("the probe works with good settings");

    let mut bad = good.clone();
    bad.secret_key = "definitely-wrong-secret".into();
    let err = backup::probe(&bad).await.unwrap_err();
    assert!(
        err.contains("403") || err.contains("SignatureDoesNotMatch") || err.contains("Invalid"),
        "{err}"
    );

    let mut missing = good.clone();
    missing.bucket = "no-such-bucket".into();
    let err = backup::probe(&missing).await.unwrap_err();
    assert!(err.contains("NoSuchBucket") || err.contains("404"), "{err}");

    let mut unreachable = good.clone();
    unreachable.endpoint = "http://127.0.0.1:1".into();
    let err = backup::probe(&unreachable).await.unwrap_err();
    assert!(err.contains("cannot reach"), "{err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_stores_only_ciphertext_and_the_identity_reads_it_back() {
    let Some(srv) = server().await else { return };
    let dir = tmp();
    let (identity, public) = crabployd::crypto::new_identity();
    let cfg = srv.config("cipher", vec![public.clone()]);
    let s3 = S3::new(&cfg).unwrap();
    s3.create_bucket().await.unwrap();
    let plain = dir.join("secret.tar");
    std::fs::write(&plain, b"database password hunter2 and other secrets".repeat(1000)).unwrap();
    let enc = dir.join("secret.age");
    crabployd::crypto::encrypt_file(&plain, &enc, std::slice::from_ref(&public)).unwrap();
    s3.put_file("crabploy/test/secret.age", &enc).await.unwrap();

    // what the bucket holds does not contain the plaintext
    let stored = s3.get_bytes("crabploy/test/secret.age", 10_000_000).await.unwrap();
    assert!(!stored.windows(7).any(|w| w == b"hunter2"), "plaintext in the bucket");
    // the identity reads it back
    let back = dir.join("back.age");
    s3.get_to_file("crabploy/test/secret.age", &back).await.unwrap();
    let out = dir.join("back.tar");
    crabployd::crypto::decrypt_file(&back, &out, &identity).unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), std::fs::read(&plain).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}
