//! The S3 client and the encrypted object round trip, against a real S3 server (Versity S3
//! Gateway in a throwaway container). Needs Docker and CRABPLOY_TEST_REAL_IMAGES=1 (it pulls
//! the server image from Docker Hub).

use crate::common::*;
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
    assert_eq!(
        s3.put_file("crabploy/test/big.bin", &src).await.unwrap(),
        data.len() as u64
    );
    let dst = dir.join("big.back");
    assert_eq!(
        s3.get_to_file("crabploy/test/big.bin", &dst, data.len() as u64)
            .await
            .unwrap(),
        data.len() as u64
    );
    assert_eq!(std::fs::read(&dst).unwrap(), data);
    // a bucket that sends more than the size it listed is cut off and leaves no file behind
    let short = dir.join("big.capped");
    let err = s3
        .get_to_file("crabploy/test/big.bin", &short, 1_000_000)
        .await
        .unwrap_err();
    assert!(err.contains("more than"), "{err}");
    assert!(!short.exists(), "the partial download was left on disk");

    // small objects, listing with a prefix and across more than one page (a page is 1000 keys)
    let mut tasks = Vec::new();
    for i in 0..1010 {
        let s3 = S3::new(&cfg).unwrap();
        tasks.push(tokio::spawn(async move {
            s3.put_bytes(&format!("crabploy/test/many/{i:05}"), vec![b'x'; 3])
                .await
                .unwrap();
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
    let err = s3
        .get_to_file("crabploy/test/nothing", &dir.join("none"), 1024)
        .await
        .unwrap_err();
    assert!(err.contains("404") || err.contains("NoSuchKey"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_credentials_and_a_missing_bucket_are_explained() {
    let Some(srv) = server().await else { return };
    let (_, public) = crabployd::crypto::new_identity();
    let good = srv.config("probe-bucket", vec![public.clone()]);
    S3::new(&good).unwrap().create_bucket().await.unwrap();
    let notes = backup::probe(&good)
        .await
        .expect("the probe works with good settings");
    // the versioning question is signed and answered by a real S3 server; a new bucket keeps
    // no old versions, so there is nothing to warn about
    assert!(notes.is_empty(), "{notes:?}");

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
    std::fs::write(
        &plain,
        b"database password hunter2 and other secrets".repeat(1000),
    )
    .unwrap();
    let enc = dir.join("secret.age");
    crabployd::crypto::encrypt_file(&plain, &enc, std::slice::from_ref(&public)).unwrap();
    s3.put_file("crabploy/test/secret.age", &enc).await.unwrap();

    // what the bucket holds does not contain the plaintext
    let stored = s3
        .get_bytes("crabploy/test/secret.age", 10_000_000)
        .await
        .unwrap();
    assert!(
        !stored.windows(7).any(|w| w == b"hunter2"),
        "plaintext in the bucket"
    );
    // the identity reads it back
    let back = dir.join("back.age");
    s3.get_to_file("crabploy/test/secret.age", &back, stored.len() as u64)
        .await
        .unwrap();
    let out = dir.join("back.tar");
    crabployd::crypto::decrypt_file(&back, &out, &identity).unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), std::fs::read(&plain).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A state with an in-memory store, backups configured against `srv`, and no apps.
async fn state_with_backups(
    srv: &S3Server,
    bucket: &str,
    keep_daily: u32,
    keep_weekly: u32,
) -> (std::sync::Arc<crabployd::state::State>, String) {
    let (identity, public) = crabployd::crypto::new_identity();
    let mut cfg = srv.config(bucket, vec![public]);
    cfg.keep_daily = keep_daily;
    cfg.keep_weekly = keep_weekly;
    cfg.interval_hours = 1;
    S3::new(&cfg).unwrap().create_bucket().await.unwrap();
    let state = test_state(test_config(18090));
    backup::save_config(&state.store, &cfg).unwrap();
    (state, identity)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_backs_up_the_state_and_retention_deletes_only_old_backups_of_ours() {
    let Some(srv) = server().await else { return };
    let (state, identity) = state_with_backups(&srv, "retention", 3, 0).await;
    let cfg = backup::load_config(&state.store).unwrap();
    let s3 = S3::new(&cfg).unwrap();
    let day = 86_400;
    let now = crabployd::util::now_secs();
    // 8 older state backups on 8 different days, plus things that are not ours to delete
    for i in 1..=8 {
        let key = crabploy_types::state_key(&cfg.norm_prefix(), now - i * day);
        s3.put_bytes(&key, b"old".to_vec()).await.unwrap();
    }
    s3.put_bytes("crabploy/test/notes.txt", b"mine".to_vec())
        .await
        .unwrap();
    s3.put_bytes(
        "crabploy/other/state/20200101T000000Z.tar.age",
        b"other".to_vec(),
    )
    .await
    .unwrap();

    let progress = backup::Progress(Box::new(|_| {}));
    let r = backup::run_backup(&state, "all", None, &progress)
        .await
        .unwrap();
    assert!(r.ok, "{:?}", r.failures);
    assert_eq!(r.made.len(), 1, "one state backup, no data (no apps)");
    assert_eq!(r.pruned, 6, "8 old + 1 new, keeping the newest 3 days");

    let keys: Vec<String> = s3
        .list("crabploy/")
        .await
        .unwrap()
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    let ours: Vec<&String> = keys
        .iter()
        .filter(|k| k.starts_with("crabploy/test/state/") && !k.ends_with(".sig"))
        .collect();
    assert_eq!(ours.len(), 3, "{keys:?}");
    assert!(
        ours.iter().any(|k| **k == r.made[0].key),
        "the new backup is kept"
    );
    assert!(
        keys.contains(&format!("{}.sig", r.made[0].key)),
        "the new backup is signed: {keys:?}"
    );
    assert!(
        keys.contains(&"crabploy/test/notes.txt".to_owned()),
        "a file we did not make is untouched"
    );
    assert!(
        keys.contains(&"crabploy/other/state/20200101T000000Z.tar.age".to_owned()),
        "another prefix is untouched"
    );
    // and the backup we just made reads back with the identity and holds the database
    let verify = backup::run_verify(&state, &identity, &progress)
        .await
        .unwrap();
    assert!(verify.ok, "{:?}", verify.items);
    assert_eq!(verify.items.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_timer_runs_a_backup_when_it_is_due_and_not_before() {
    let Some(srv) = server().await else { return };
    let (state, _) = state_with_backups(&srv, "timer", 7, 4).await;
    let cfg = backup::load_config(&state.store).unwrap();
    let s3 = S3::new(&cfg).unwrap();
    // backups only, not their signatures
    async fn count(s3: &S3, prefix: &str) -> usize {
        let objects = s3.list(&format!("{prefix}state/")).await.unwrap();
        objects.iter().filter(|(k, _)| !k.ends_with(".sig")).count()
    }
    let prefix = cfg.norm_prefix();

    // the last run was just now: the next is an hour away, so nothing happens
    state
        .store
        .meta_set("backup_last_run", &crabployd::util::now_secs().to_string())
        .unwrap();
    let timer = tokio::spawn(backup::scheduler(state.clone()));
    // a negative check needs a window: nothing may be uploaded within 3 s of the timer starting
    // (it decides at once; a backup that ran would land well inside this window)
    // sleep-ok: a negative check needs a window of time
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    assert_eq!(count(&s3, &prefix).await, 0, "not due yet");
    timer.abort();

    // the last run was an hour and a bit ago: it is due, and the timer runs it by itself
    state
        .store
        .meta_set(
            "backup_last_run",
            &(crabployd::util::now_secs() - 3600 + 2).to_string(),
        )
        .unwrap();
    let timer = tokio::spawn(backup::scheduler(state.clone()));
    let mut n = 0;
    for _ in 0..40 {
        n = count(&s3, &prefix).await;
        if n == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    assert_eq!(n, 1, "the timer made a backup");
    let l = backup::list(&state).await;
    assert!(l.last_ok.is_some() && l.last_error.is_none());
    assert!(
        l.next_at.unwrap() > crabployd::util::now_secs() + 3000,
        "the next run is about an hour away"
    );
    timer.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_scheduled_run_is_retried_within_the_hour_not_after_a_whole_interval() {
    let Some(srv) = server().await else { return };
    let (state, _) = state_with_backups(&srv, "failing", 7, 4).await;
    // storage that does not exist any more: the run fails
    let mut cfg = backup::load_config(&state.store).unwrap();
    cfg.interval_hours = 24;
    cfg.bucket = "gone".into();
    backup::save_config(&state.store, &cfg).unwrap();
    state
        .store
        .meta_set(
            "backup_last_run",
            &(crabployd::util::now_secs() - 24 * 3600 + 1).to_string(),
        )
        .unwrap();
    let timer = tokio::spawn(backup::scheduler(state.clone()));
    let mut next = 0;
    for _ in 0..40 {
        let l = backup::list(&state).await;
        if l.last_error.is_some() {
            next = l.next_at.unwrap_or(0);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    timer.abort();
    let now = crabployd::util::now_secs();
    assert!(
        next > now && next <= now + 3700,
        "retry within about an hour, got {} s",
        next - now
    );
}

/// Anyone who can write to the bucket and knows the public recipient can make an archive that
/// decrypts. With the server's signer in the identity file, such a planted backup (unsigned, or
/// signed by another key) is refused, and the server's own backups pass.
#[tokio::test(flavor = "multi_thread")]
async fn a_planted_backup_is_refused_when_the_identity_names_the_signer() {
    let Some(srv) = server().await else { return };
    let (state, identity) = state_with_backups(&srv, "planted", 7, 0).await;
    let cfg = backup::load_config(&state.store).unwrap();
    let s3 = S3::new(&cfg).unwrap();
    let progress = backup::Progress(Box::new(|_| {}));
    let made = backup::run_backup(&state, "state", None, &progress)
        .await
        .unwrap();
    assert!(made.ok, "{:?}", made.failures);
    let signed_identity = format!(
        "{identity}{}{}\n",
        crabployd::crypto::SIGNER_LINE_PREFIX,
        backup::signer_public(&state)
    );
    let ok = backup::run_verify(&state, &signed_identity, &progress)
        .await
        .unwrap();
    assert!(ok.ok, "{:?}", ok.items);
    assert!(
        ok.items[0].detail.contains("signed by this server"),
        "{:?}",
        ok.items
    );

    // a newer state archive made with only the public recipient, and no signature
    let dir = tmp();
    let planted = dir.join("planted.age");
    let db = dir.join("db");
    state.store.snapshot_to(&db).unwrap();
    crabployd::crypto::encrypt_with(&planted, &cfg.recipients, |w| {
        backup::write_state_tar(w, &db, &dir, "host = \"x\"\n", None, "key")
    })
    .unwrap();
    let key = crabploy_types::state_key(&cfg.norm_prefix(), crabployd::util::now_secs() + 3600);
    s3.put_file(&key, &planted).await.unwrap();
    let r = backup::run_verify(&state, &signed_identity, &progress)
        .await
        .unwrap();
    assert!(!r.ok, "the planted backup must fail: {:?}", r.items);
    assert!(
        r.items[0].detail.contains("no signature from your server"),
        "{:?}",
        r.items
    );

    // signed, but by someone else's key
    let other = crabployd::crypto::backup_signer("not this server's key");
    let (sha, size) = crabployd::crypto::sha256_file(&planted).unwrap();
    s3.put_bytes(
        &format!("{key}.sig"),
        crabployd::crypto::sign_object(&other, &key, &sha, size).into_bytes(),
    )
    .await
    .unwrap();
    let r = backup::run_verify(&state, &signed_identity, &progress)
        .await
        .unwrap();
    assert!(!r.ok, "{:?}", r.items);
    assert!(
        r.items[0].detail.contains("was not signed by your server"),
        "{:?}",
        r.items
    );

    // an identity file without the signer line can't tell: it says so instead of passing quietly
    let r = backup::run_verify(&state, &identity, &progress)
        .await
        .unwrap();
    assert!(
        r.items[0].detail.contains("signature not checked"),
        "{:?}",
        r.items
    );
    let _ = std::fs::remove_dir_all(&dir);
}
