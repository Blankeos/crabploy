//! Push to deploy from GitHub (ADR 0037), the whole story with real Docker: the daemon, a fake
//! GitHub API and a local git repository. Signed webhooks drive it: a push deploys that commit
//! (and the next push swaps in with no failed request), pushes in a row deploy the newest, a
//! pull request gets its own preview with the preview envs, and closing it removes the preview.
//! Signatures, replays and forks are covered at the API in `github_api.rs`.

use std::time::Duration;

use crate::common::github::*;
use crate::common::*;
use hyper::Method;

fn dockerfile() -> String {
    format!(
        "FROM {}\n\
         RUN mkdir -p /www/cgi-bin && echo ok > /www/up \
         && printf '#!/bin/sh\\necho \"Content-type: text/plain\"\\necho\\nenv\\n' > /www/cgi-bin/env \
         && chmod +x /www/cgi-bin/env\n\
         COPY version.txt /www/index.html\n\
         STOPSIGNAL SIGKILL\n\
         CMD [\"httpd\",\"-f\",\"-p\",\"3000\",\"-h\",\"/www\"]\n",
        busybox_image()
    )
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Wait for the commit's status to settle; return its last (state, description).
async fn settled(fake: &FakeGithub, sha: &str) -> (String, String) {
    let wait = Deadline::new(
        format!("a final status on {}", &sha[..7]),
        Duration::from_secs(240),
    );
    loop {
        if let Some(last) = fake.statuses(sha).into_iter().last() {
            if last.0 != "pending" {
                return last;
            }
        }
        wait.tick().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn pushes_and_pull_requests_deploy_through_the_github_app() {
    if let Some(why) = skip_reason() {
        eprintln!("SKIPPED: {why}");
        return;
    }
    if std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("SKIPPED: git is not installed");
        return;
    }
    let fake = FakeGithub::start().await;
    let root = std::env::temp_dir().join(format!(
        "crabploy-gh-e2e-{}",
        crabployd::util::random_hex(4)
    ));
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = test_config(free_port());
    cfg.github_api_url = fake.url();
    cfg.github_url = format!("file://{}", root.display());
    let d = start_daemon_with(cfg, crabployd::store::Store::open_memory().unwrap()).await;
    let app = unique("gh");
    let domain = format!("{app}.test");
    let _leftovers = Leftovers(app.clone());
    let _preview_leftovers = Leftovers(format!("{app}--pr-7"));

    let toml = format!("name = \"{app}\"\nbuild = \".\"\nport = 3000\ndomain = \"{domain}\"\n[env]\nGREETING = \"hello ${{APP_MODE}}\"\n");
    let df = dockerfile();
    let (repo, v1) = Repo::create(
        &root,
        &format!("acme/{app}"),
        &[
            ("crabploy.toml", &toml),
            ("Dockerfile", &df),
            ("version.txt", "v1\n"),
        ],
    );
    let full = repo.full_name.clone();
    fake.install(&repo);
    set_up(d.api).await;
    // `${APP_MODE}` comes from the server envs of each target: there is no laptop shell here
    let envs = r#"{"set":[{"key":"APP_MODE","value":"production-mode","target":"production"},{"key":"APP_MODE","value":"preview-mode","target":"preview"}]}"#;
    let r = call(
        d.api,
        Method::PUT,
        &format!("/v1/apps/{app}/envs"),
        Some(KEY),
        Some(envs),
    )
    .await;
    assert!(r.status < 300, "{}", r.body);
    let r = connect(d.api, &app, &format!(r#"{{"repo":"{full}"}}"#)).await;
    assert_eq!(r.status, 200, "{}", r.body);

    // ---- 1. a push deploys exactly that commit ------------------------------------------------
    assert_eq!(
        deliver(d.api, "push", &push(&full, "main", &v1, "First"))
            .await
            .status,
        202
    );
    let (state, desc) = settled(&fake, &v1).await;
    assert_eq!(state, "success", "{desc}");
    assert!(desc.contains(&domain), "the status links the app: {desc}");
    assert_eq!(
        get(d.proxy, &domain, "/").await.unwrap(),
        (200, "v1".into())
    );
    let env = get(d.proxy, &domain, "/cgi-bin/env").await.unwrap().1;
    assert!(env.contains("GREETING=hello production-mode"), "{env}");
    // the deploy remembers its commit
    let st = call(d.api, Method::GET, "/v1/status", Some(KEY), None).await;
    assert!(
        st.body.contains(&v1),
        "the running version's commit: {}",
        st.body
    );

    // ---- 2. the next push swaps in with no failed request -------------------------------------
    let v2 = repo.commit("main", &[("version.txt", "v2\n")], "Second");
    let curl = Loop::start(d.proxy, &domain, "/", 3);
    assert_eq!(
        deliver(d.api, "push", &push(&full, "main", &v2, "Second"))
            .await
            .status,
        202
    );
    assert_eq!(settled(&fake, &v2).await.0, "success");
    let r = curl.stop().await;
    assert_eq!(r.failed, 0, "{:?}", r.bodies);
    assert_eq!(
        get(d.proxy, &domain, "/").await.unwrap(),
        (200, "v2".into())
    );

    // ---- 3. three pushes in a row: the first runs, the last follows, the middle is skipped ---
    let a = repo.commit("main", &[("version.txt", "a\n")], "A");
    let b = repo.commit("main", &[("version.txt", "b\n")], "B");
    let c = repo.commit("main", &[("version.txt", "c\n")], "C");
    for sha in [&a, &b, &c] {
        assert_eq!(
            deliver(d.api, "push", &push(&full, "main", sha, "x"))
                .await
                .status,
            202
        );
    }
    assert_eq!(settled(&fake, &a).await.0, "success");
    assert_eq!(settled(&fake, &c).await.0, "success");
    assert_eq!(get(d.proxy, &domain, "/").await.unwrap(), (200, "c".into()));
    assert!(
        fake.statuses(&b).is_empty(),
        "B never started: {:?}",
        fake.statuses(&b)
    );
    let audit = call(d.api, Method::GET, "/v1/audit?limit=200", Some(KEY), None).await;
    assert!(
        audit.body.contains(&format!("{} skipped", &b[..7])),
        "{}",
        audit.body
    );

    // ---- 4. a pull request gets a preview with the preview envs, and a comment with its URL ---
    let p1 = repo.commit("feature", &[("version.txt", "preview\n")], "Try something");
    assert_eq!(
        deliver(
            d.api,
            "pull_request",
            &pull_request(&full, "opened", 7, &p1, &full)
        )
        .await
        .status,
        202
    );
    assert_eq!(settled(&fake, &p1).await.0, "success");
    let preview_host = format!("pr-7.{domain}");
    assert_eq!(
        get(d.proxy, &preview_host, "/").await.unwrap(),
        (200, "preview".into())
    );
    let env = get(d.proxy, &preview_host, "/cgi-bin/env").await.unwrap().1;
    assert!(env.contains("GREETING=hello preview-mode"), "{env}");
    assert_eq!(
        get(d.proxy, &domain, "/").await.unwrap(),
        (200, "c".into()),
        "production untouched"
    );
    let comments = fake.comments();
    assert!(
        comments.last().unwrap().1.contains(&preview_host),
        "{comments:?}"
    );

    // ---- 5. closing it removes the preview, and the comment says so --------------------------
    assert_eq!(
        deliver(
            d.api,
            "pull_request",
            &pull_request(&full, "closed", 7, &p1, &full)
        )
        .await
        .status,
        202
    );
    let gone = Deadline::new("the preview to be removed", Duration::from_secs(60));
    while call(d.api, Method::GET, "/v1/status", Some(KEY), None)
        .await
        .body
        .contains("--pr-7")
    {
        gone.tick().await;
    }
    let wait = Deadline::new("the comment to say removed", Duration::from_secs(30));
    while !fake
        .comments()
        .last()
        .is_some_and(|c| c.1.contains("Removed"))
    {
        wait.tick().await;
    }
    assert_eq!(
        get(d.proxy, &domain, "/").await.unwrap(),
        (200, "c".into()),
        "production stays"
    );

    let r = call(
        d.api,
        Method::DELETE,
        &format!("/v1/apps/{app}"),
        Some(KEY),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let _ = std::fs::remove_dir_all(&root);
}
