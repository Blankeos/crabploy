//! Integration test for the Docker client (task S1.2). Needs a local Docker; it says so and
//! passes trivially when there is none (set CRABPLOY_REQUIRE_DOCKER=1 to make that a failure,
//! which CI does).

use std::collections::BTreeMap;
use std::time::Duration;

use crabployd::docker::{ContainerSpec, Docker, LABEL_APP, LABEL_DEPLOY};

fn socket() -> String {
    std::env::var("CRABPLOY_DOCKER_SOCKET").unwrap_or_else(|_| "/var/run/docker.sock".into())
}

async fn docker_or_skip() -> Option<Docker> {
    let d = Docker::new(socket());
    match d.ping().await {
        Ok(()) => Some(d),
        Err(e) => {
            if std::env::var("CRABPLOY_REQUIRE_DOCKER").is_ok() {
                panic!("Docker is required but unavailable: {e}");
            }
            eprintln!("SKIPPED: no Docker available ({e})");
            None
        }
    }
}

#[tokio::test]
async fn container_lifecycle_inspect_logs_labels() {
    let Some(d) = docker_or_skip().await else {
        return;
    };
    let busybox = std::env::var("CRABPLOY_TEST_BUSYBOX").unwrap_or_else(|_| "busybox:1.37".into());
    d.ensure_network().await.unwrap();
    d.ensure_network().await.unwrap(); // idempotent

    d.pull(&busybox, None).await.unwrap();
    assert!(
        d.pull("crabploy-does-not-exist.invalid/x:1", None)
            .await
            .is_err(),
        "bad pull must fail"
    );

    let suffix = crabployd::util::random_hex(3);
    let name = format!("crabploy-test-{suffix}");
    let mut labels = BTreeMap::new();
    labels.insert(LABEL_APP.to_string(), format!("it-{suffix}"));
    labels.insert(LABEL_DEPLOY.to_string(), "d_test".to_string());
    let mut env = BTreeMap::new();
    env.insert("GREETING".to_string(), "hello from env".to_string());
    let spec = ContainerSpec {
        name: name.clone(),
        image: busybox.clone(),
        env,
        labels,
        port: 3000,
        entrypoint: None,
        binds: vec![],
        aliases: vec![],
        cmd: Some(vec![
            "sh".into(),
            "-c".into(),
            "echo \"$GREETING\"; echo oops 1>&2; httpd -f -p 3000 -h /tmp".into(),
        ]),
    };
    let id = d.create(&spec).await.unwrap();
    d.start(&id).await.unwrap();
    d.start(&id).await.unwrap(); // already started is fine

    // inspect: running with an IP on the crabploy network
    let mut info = None;
    for _ in 0..50 {
        let i = d.inspect(&id).await.unwrap().unwrap();
        if i.running && i.ip.is_some() {
            info = Some(i);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let info = info.expect("container never ran with an IP");
    assert_eq!(info.exit_code, 0);

    // labels find it
    let found = d
        .list_by_label(LABEL_APP, Some(&format!("it-{suffix}")))
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, name);
    assert_eq!(
        found[0].labels.get(LABEL_DEPLOY).map(String::as_str),
        Some("d_test")
    );

    // logs contain both streams, env was passed
    let mut logs = Vec::new();
    for _ in 0..30 {
        logs = d.logs_tail(&id, 20).await.unwrap();
        if logs.len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        logs.contains(&"hello from env".to_string()),
        "logs: {logs:?}"
    );
    assert!(logs.contains(&"oops".to_string()), "logs: {logs:?}");

    // streaming logs ends when the container is removed
    let mut rx = d.logs_stream(&id, 5, true).await.unwrap();
    let first = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap();
    assert!(first.is_some());

    d.stop(&id, 1).await.unwrap();
    assert!(!d.inspect(&id).await.unwrap().unwrap().running);
    d.remove(&id).await.unwrap();
    assert!(
        d.inspect(&id).await.unwrap().is_none(),
        "removed container is gone"
    );
    d.remove(&id).await.unwrap(); // removing twice is fine
}

#[tokio::test]
async fn unreachable_docker_is_reported_as_unavailable() {
    let d = Docker::new("/nonexistent/docker.sock");
    assert!(matches!(
        d.ping().await,
        Err(crabployd::docker::DockerError::Unavailable(_))
    ));
}
