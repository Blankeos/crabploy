//! Integration test for the Docker client (task S1.2). Needs a local Docker; it says so and
//! passes trivially when there is none (set CRABPLOY_REQUIRE_DOCKER=1 to make that a failure,
//! which CI does).

use std::collections::BTreeMap;
use std::time::Duration;

use crate::common::{ensure_test_images, IMAGE};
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
    // pulled from the tests' own registry, so no public one can refuse it
    ensure_test_images();
    let busybox = format!("{IMAGE}:v1");
    d.ensure_network("crabploy").await.unwrap();
    d.ensure_network("crabploy").await.unwrap(); // idempotent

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
        // runs as this user instead of the image's (root for busybox)
        user: Some("1000:1000".into()),
        binds: vec![],
        aliases: vec![],
        network: "crabploy".into(),
        ports: vec![],
        cmd: Some(vec![
            "sh".into(),
            "-c".into(),
            "echo \"$GREETING\"; echo \"uid=$(id -u)\"; echo oops 1>&2; httpd -f -p 3000 -h /tmp"
                .into(),
        ]),
    };
    let id = d.create(&spec).await.unwrap();
    d.start(&id).await.unwrap();
    d.start(&id).await.unwrap(); // already started is fine

    // inspect: running with an IP on the crabploy network
    let mut info = None;
    for _ in 0..50 {
        let i = d.inspect(&id, "crabploy").await.unwrap().unwrap();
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
        if logs.len() >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        logs.contains(&"uid=1000".to_string()),
        "the container must run as the given user; logs: {logs:?}"
    );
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
    assert!(!d.inspect(&id, "crabploy").await.unwrap().unwrap().running);
    d.remove(&id).await.unwrap();
    assert!(
        d.inspect(&id, "crabploy").await.unwrap().is_none(),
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

/// Files are placed before the container starts, a group's services find each other by name on
/// their own network, and removing the network works once nothing is attached.
#[tokio::test]
async fn files_are_placed_and_a_group_has_its_own_network() {
    let Some(d) = docker_or_skip().await else {
        return;
    };
    // pulled from the tests' own registry, so no public one can refuse it
    ensure_test_images();
    let busybox = format!("{IMAGE}:v1");
    d.pull(&busybox, None).await.unwrap();
    let suffix = crabployd::util::random_hex(3);
    let network = format!("crabploy_it{suffix}");
    d.ensure_network(&network).await.unwrap();

    let mk = |name: &str, alias: &str, cmd: &str| ContainerSpec {
        name: format!("crabploy-test-{name}-{suffix}"),
        image: busybox.clone(),
        env: BTreeMap::new(),
        labels: BTreeMap::new(),
        port: 3000,
        entrypoint: None,
        user: None,
        binds: vec![],
        aliases: vec![alias.to_owned()],
        network: network.clone(),
        ports: vec![],
        cmd: Some(vec!["sh".into(), "-c".into(), cmd.into()]),
    };
    // `server` serves /srv; the file is placed in a directory that does not exist in the image
    let server = d
        .create(&mk("srv", "server", "httpd -f -p 3000 -h /srv/www"))
        .await
        .unwrap();
    d.put_files(
        &server,
        &[crabploy_types::FileMount {
            target: "/srv/www/conf/hello.txt".into(),
            content: crabploy_types::b64::encode(b"shipped with the app\n"),
            mode: 0o640,
        }],
    )
    .await
    .unwrap();
    d.start(&server).await.unwrap();
    // `client` reaches it by the service name, over the group's network
    let client = d
        .create(&mk(
            "cli",
            "client",
            "wget -q -O - http://server:3000/conf/hello.txt; sleep 30",
        ))
        .await
        .unwrap();
    d.start(&client).await.unwrap();
    let mut logs = Vec::new();
    for _ in 0..40 {
        logs = d.logs_tail(&client, 10).await.unwrap();
        if !logs.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert_eq!(logs, ["shipped with the app"], "client logs: {logs:?}");

    // the group network is separate: the container has no address on the common one
    let i = d.inspect(&server, &network).await.unwrap().unwrap();
    assert!(i.ip.is_some());
    assert!(d
        .inspect(&server, "crabploy")
        .await
        .unwrap()
        .unwrap()
        .ip
        .is_none());

    d.remove(&client).await.unwrap();
    d.remove(&server).await.unwrap();
    d.remove_network(&network).await.unwrap();
    d.remove_network(&network).await.unwrap(); // gone already: fine
}
