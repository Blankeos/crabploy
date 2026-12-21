//! Renaming an app from its config (ADR 0045): the same `id` under a new `name` keeps its
//! volumes, server envs and history while routes and containers move to the new name.

use crate::common::*;
use crabploy_types::{code, StreamLine};
use hyper::Method;

macro_rules! need_docker {
    () => {
        if let Some(why) = skip_reason() {
            eprintln!("SKIPPED: {why}");
            return;
        }
        ensure_test_images();
    };
}

fn ok(lines: &[StreamLine]) -> &crabploy_types::DeployOk {
    match result_of(lines) {
        StreamLine::Ok(o) => o,
        other => panic!("expected a successful deploy, got {other:?}\nall lines: {lines:#?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn renaming_an_app_keeps_its_volume_envs_and_history() {
    need_docker!();
    let d = start_daemon().await;
    let old = unique("old");
    let new = unique("new");
    let host1 = format!("{old}.test");
    let host2 = format!("{new}.test");

    let mut sp = spec(&old, &host1);
    sp.volumes = vec!["data:/data".into()];
    sp.strategy = crabploy_types::Strategy::Recreate;
    sp.command = Some(vec![
        "sh".into(),
        "-c".into(),
        "mkdir -p /data; [ -f /data/marker ] || echo made > /data/marker; echo run >> /data/runs; exec httpd -f -p 3000 -h /www".into(),
    ]);
    let first = deploy(&d, &sp, "v1", &[]).await;
    let o = ok(&first);
    assert_eq!(
        o.app_id, old,
        "the id starts as the name the app was created with"
    );
    assert_eq!(get(d.proxy, &host1, "/").await.unwrap(), (200, "v1".into()));

    // a server env set before the rename must still be there after it
    let r = call(
        d.api,
        Method::PUT,
        &format!("/v1/apps/{old}/envs"),
        Some(KEY),
        Some(r#"{"set":[{"key":"FROM_SERVER","value":"kept","target":"all"}]}"#),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // rename: the same id and domain, a new name, the same volume and command
    let mut renamed = sp.clone();
    renamed.id = old.clone();
    renamed.name = new.clone();
    let lines = deploy(&d, &renamed, "v2", &[]).await;
    let o = ok(&lines);
    assert_eq!(
        (o.app.as_str(), o.app_id.as_str()),
        (new.as_str(), old.as_str())
    );
    assert_eq!(get(d.proxy, &host1, "/").await.unwrap(), (200, "v2".into()));

    // one container, under the new name; the old name has none
    assert_eq!(containers_of(&d, &new).await.len(), 1);
    assert!(containers_of(&d, &old).await.is_empty());

    // the volume is still the one made under the old storage key, with both runs in it
    let vol = crabploy_types::volume_name(&old, "data");
    let out = std::process::Command::new("docker")
        .args([
            "run",
            "--rm",
            "--entrypoint",
            "sh",
            "-v",
            &format!("{vol}:/data"),
            &format!("{IMAGE}:v1"),
            "-c",
            "cat /data/runs",
        ])
        .output()
        .expect("docker run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let runs = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        runs.lines().filter(|l| l.trim() == "run").count(),
        2,
        "data survived the rename: {runs:?}"
    );

    // server envs are still found under the new name
    let r = call(
        d.api,
        Method::GET,
        &format!("/v1/apps/{new}/envs?reveal=1"),
        Some(KEY),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(
        r.body.contains("FROM_SERVER") && r.body.contains("kept"),
        "{}",
        r.body
    );

    // history follows the app: rollback goes back to the v1 deploy under the new name
    let r = call(
        d.api,
        Method::POST,
        &format!("/v1/apps/{new}/rollback"),
        Some(KEY),
        Some("{}"),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let lines = parse_stream(&r.body);
    match result_of(&lines) {
        StreamLine::Ok(o) => assert_eq!(o.app, new),
        other => panic!("rollback failed: {other:?}"),
    }
    assert_eq!(get(d.proxy, &host1, "/").await.unwrap(), (200, "v1".into()));

    // changing the domain withdraws the old host once the new one is live
    let mut moved = renamed.clone();
    moved.domain = host2.clone();
    let lines = deploy(&d, &moved, "v2", &[]).await;
    ok(&lines);
    assert_eq!(get(d.proxy, &host2, "/").await.unwrap(), (200, "v2".into()));
    let old_route = get(d.proxy, &host1, "/").await.map(|(s, _)| s).unwrap_or(0);
    assert_ne!(old_route, 200, "the old host must not keep serving");

    // a name that belongs to another app is refused
    let other = unique("other");
    let lines = deploy(&d, &spec(&other, &format!("{other}.test")), "v1", &[]).await;
    ok(&lines);
    let mut clash = renamed.clone();
    clash.id = old.clone();
    clash.name = other.clone();
    let lines = deploy(&d, &clash, "v2", &[]).await;
    match result_of(&lines) {
        StreamLine::Err(e) => assert_eq!(e.error.code, code::BAD_REQUEST),
        other => panic!("expected a refusal, got {other:?}"),
    }
    cleanup(&d, &other).await;

    // destroy removes the volume under its stable storage key too
    cleanup(&d, &new).await;
    let volumes = std::process::Command::new("docker")
        .args(["volume", "ls", "-q"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    assert!(
        !volumes.lines().any(|l| l == vol),
        "destroy removed the renamed app's volume"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn renaming_a_multi_service_app_renames_its_services_and_keeps_its_network_and_data() {
    need_docker!();
    let d = start_daemon().await;
    let old = unique("grp");
    let new = unique("app");
    let host = format!("{old}.test");
    let (old_db, old_web) = (format!("{old}-db"), format!("{old}-web"));
    let (new_db, new_web) = (format!("{new}-db"), format!("{new}-web"));

    let mut db = spec(&old_db, "");
    db.id = old.clone();
    db.group = old.clone();
    db.service = "db".into();
    db.kind = "database".into();
    db.protected = true;
    db.health = "tcp".into();
    db.port = 3000;
    db.volumes = vec!["data:/data".into()];
    db.strategy = crabploy_types::Strategy::Recreate;
    db.command = Some(vec![
        "sh".into(),
        "-c".into(),
        "mkdir -p /data; [ -f /data/m ] || echo made > /data/m; echo run >> /data/runs; exec httpd -f -p 3000 -h /www".into(),
    ]);
    let mut web = spec(&old_web, &host);
    web.id = old.clone();
    web.group = old.clone();
    web.service = "web".into();
    ok(&deploy(&d, &db, "v1", &[]).await);
    ok(&deploy(&d, &web, "v1", &[]).await);
    assert_eq!(get(d.proxy, &host, "/").await.unwrap(), (200, "v1".into()));

    let mut db2 = db.clone();
    db2.name = new_db.clone();
    db2.group = new.clone();
    let mut web2 = web.clone();
    web2.name = new_web.clone();
    web2.group = new.clone();
    let o = ok(&deploy(&d, &db2, "v2", &[]).await).clone();
    assert_eq!(
        (o.app.as_str(), o.app_id.as_str()),
        (new_db.as_str(), old.as_str())
    );
    let o = ok(&deploy(&d, &web2, "v2", &[]).await).clone();
    assert_eq!(
        (o.app.as_str(), o.app_id.as_str()),
        (new_web.as_str(), old.as_str())
    );
    assert_eq!(get(d.proxy, &host, "/").await.unwrap(), (200, "v2".into()));

    assert_eq!(containers_of(&d, &new_db).await.len(), 1);
    assert_eq!(containers_of(&d, &new_web).await.len(), 1);
    assert!(containers_of(&d, &old_db).await.is_empty());
    assert!(containers_of(&d, &old_web).await.is_empty());

    // the network and the volume keep the original root's stable keys
    let networks = std::process::Command::new("docker")
        .args(["network", "ls", "--format", "{{.Name}}"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    assert!(
        networks.lines().any(|l| l == format!("crabploy_{old}")),
        "{networks}"
    );
    assert!(
        !networks.lines().any(|l| l == format!("crabploy_{new}")),
        "{networks}"
    );
    let vol = crabploy_types::volume_name(&old_db, "data");
    let out = std::process::Command::new("docker")
        .args([
            "run",
            "--rm",
            "--entrypoint",
            "sh",
            "-v",
            &format!("{vol}:/data"),
            &format!("{IMAGE}:v1"),
            "-c",
            "cat /data/runs",
        ])
        .output()
        .expect("docker run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let runs = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        runs.lines().filter(|l| l.trim() == "run").count(),
        2,
        "{runs:?}"
    );

    // status lists the renamed services, not the old names
    let r = call(d.api, Method::GET, "/v1/status", Some(KEY), None).await;
    let st: crabploy_types::StatusResponse = serde_json::from_str(&r.body).unwrap();
    let names: Vec<&str> = st.apps.iter().map(|a| a.name.as_str()).collect();
    assert!(
        names.contains(&new_db.as_str()) && names.contains(&new_web.as_str()),
        "{names:?}"
    );
    assert!(
        !names.contains(&old_db.as_str()) && !names.contains(&old_web.as_str()),
        "{names:?}"
    );

    cleanup(&d, &new_db).await;
    cleanup(&d, &new_web).await;
}
