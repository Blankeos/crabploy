//! Push to deploy from GitHub (ADR 0037) at the API boundary, with no Docker and no real
//! GitHub: a fake GitHub API (the shapes of GitHub's answers) and local git repositories. It
//! covers registering the app from a manifest, connecting a repository (the server fetches it
//! and reads its crabploy.toml), and the webhook: signatures, replays, routing, forks. The
//! deploys themselves run with real Docker in `github_e2e.rs`; here Docker is out of reach, so a
//! push ends in a failed build, which still proves the job ran and reported back on GitHub.

use crate::common::github::*;
use crate::common::*;
use hyper::Method;
use serde_json::Value;

const APP_FILES: &[(&str, &str)] = &[
    (
        "crabploy.toml",
        "name = \"shop\"\nbuild = \".\"\nport = 3000\ndomain = \"shop.test\"\n",
    ),
    ("Dockerfile", "FROM scratch\n"),
];

async fn server(fake: &FakeGithub, repos_root: &std::path::Path) -> std::net::SocketAddr {
    let mut cfg = test_config(0);
    cfg.github_api_url = fake.url();
    cfg.github_url = format!("file://{}", repos_root.display());
    start_api(test_state(cfg)).await
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "crabploy-gh-{name}-{}",
        crabployd::util::random_hex(4)
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn json_of(r: &Reply) -> Value {
    serde_json::from_str(&r.body).unwrap_or(Value::Null)
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_registers_the_app_from_a_manifest_and_sends_the_person_to_install_it() {
    let fake = FakeGithub::start().await;
    let api = server(&fake, &tmp("setup")).await;

    // the server has no domain of its own with HTTPS here: refused unless forced
    let r = call(api, Method::POST, "/v1/github/setup", Some(KEY), Some("{}")).await;
    assert_eq!(r.status, 400, "{}", r.body);
    assert!(
        r.body.contains("own domain") && r.body.contains("--force"),
        "{}",
        r.body
    );

    let r = call(
        api,
        Method::POST,
        "/v1/github/setup",
        Some(KEY),
        Some(r#"{"force":true,"org":"acme"}"#),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let url = json_of(&r)["url"].as_str().unwrap().to_owned();
    let path = &url[url.find("/github/setup").unwrap()..];

    // the page posts the manifest to the organization's "new app" form, and only there
    let page = call(api, Method::GET, path, None, None).await;
    assert_eq!(page.status, 200);
    assert!(
        page.body
            .contains("/organizations/acme/settings/apps/new?state="),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("hooks/github"),
        "the manifest names the webhook"
    );
    let state = page
        .body
        .split("state=")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_owned();

    // a wrong state, then GitHub's real way back
    let wrong = call(
        api,
        Method::GET,
        &format!("/github/setup/callback?code={GOOD_CODE}&state=nope"),
        None,
        None,
    )
    .await;
    assert_eq!(wrong.status, 400);
    let back = call(
        api,
        Method::GET,
        &format!("/github/setup/callback?code={GOOD_CODE}&state={state}"),
        None,
        None,
    )
    .await;
    assert_eq!(back.status, 302, "{}", back.body);
    // (the Location header is not in Reply; the info call below shows the install address)
    let info = json_of(&call(api, Method::GET, "/v1/github", Some(KEY), None).await);
    assert_eq!(info["configured"], true);
    assert_eq!(info["slug"], "crabploy-deploy-test");
    assert_eq!(
        info["install_url"],
        "https://github.com/apps/crabploy-deploy-test/installations/new"
    );
    assert!(
        !info.to_string().contains(WEBHOOK_SECRET) && !info.to_string().contains("PRIVATE KEY"),
        "never a secret: {info}"
    );
    // the link is spent: GitHub's way back works once
    let again = call(
        api,
        Method::GET,
        &format!("/github/setup/callback?code={GOOD_CODE}&state={state}"),
        None,
        None,
    )
    .await;
    assert_eq!(again.status, 400);
    // and a second setup is refused until the first is removed
    let r = call(
        api,
        Method::POST,
        "/v1/github/setup",
        Some(KEY),
        Some(r#"{"force":true}"#),
    )
    .await;
    assert_eq!(r.status, 409, "{}", r.body);
    let r = call(api, Method::DELETE, "/v1/github/setup", Some(KEY), None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(json_of(&r)["delete_on_github"]
        .as_str()
        .unwrap()
        .contains("/organizations/acme/settings/apps/crabploy-deploy-test"));
    assert_eq!(
        json_of(&call(api, Method::GET, "/v1/github", Some(KEY), None).await)["configured"],
        false
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn connect_reads_the_repository_and_refuses_what_a_push_could_not_deploy() {
    let fake = FakeGithub::start().await;
    let root = tmp("connect");
    let api = server(&fake, &root).await;
    set_up(api).await;
    let (shop, head) = Repo::create(&root, "acme/shop", APP_FILES);
    let (pulled, _) = Repo::create(
        &root,
        "acme/pulled",
        &[(
            "crabploy.toml",
            "name = \"pulled\"\nimage = \"ghcr.io/acme/pulled\"\n",
        )],
    );
    fake.install(&shop);
    fake.install(&pulled);

    // the app's repositories, live from GitHub
    let r = call(api, Method::GET, "/v1/github/repos", Some(KEY), None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let names: Vec<String> = json_of(&r)["repos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["full_name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["acme/pulled", "acme/shop"]);

    let r = connect(api, "shop", r#"{"repo":"acme/shop"}"#).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let v = json_of(&r);
    assert_eq!(v["head"], head.as_str());
    assert_eq!(
        v["connection"]["branch"], "main",
        "the repository's default branch"
    );
    assert_eq!(
        v["services"],
        serde_json::json!(["shop: build Dockerfile on the server"])
    );

    // (repository, app, the reason it is refused)
    let cases = [
        ("acme/pulled", "pulled", "nothing to build"),
        ("acme/shop", "other", "names the app \\\"shop\\\""),
        ("acme/missing", "x", "cannot reach acme/missing"),
        ("acme/shop --upload-pack=x", "shop", "must be owner/name"),
    ];
    for (repo, app, why) in cases {
        let r = connect(api, app, &format!(r#"{{"repo":"{repo}"}}"#)).await;
        assert!(r.status >= 400, "{repo}: {}", r.body);
        assert!(r.body.contains(why), "{repo}: {}", r.body);
    }
    let r = connect(api, "shop", r#"{"repo":"acme/shop","branch":"nope"}"#).await;
    assert!(r.body.contains("no branch nope"), "{}", r.body);
    let r = connect(api, "shop", r#"{"repo":"acme/shop","path":"../etc"}"#).await;
    assert!(r.body.contains("inside the repository"), "{}", r.body);

    // the link is readable by anyone who sees the app, and can be removed
    let s = json_of(&call(api, Method::GET, "/v1/apps/shop/git", Some(KEY), None).await);
    assert_eq!(s["connection"]["repo"], "acme/shop");
    let r = call(api, Method::DELETE, "/v1/apps/shop/git", Some(KEY), None).await;
    assert_eq!(r.status, 200);
    let s = json_of(&call(api, Method::GET, "/v1/apps/shop/git", Some(KEY), None).await);
    assert!(s["connection"].is_null());
}

#[tokio::test(flavor = "multi_thread")]
async fn only_signed_new_deliveries_are_acted_on_and_each_goes_where_it_belongs() {
    let fake = FakeGithub::start().await;
    let root = tmp("hooks");
    let api = server(&fake, &root).await;
    set_up(api).await;
    let (shop, head) = Repo::create(&root, "acme/shop", APP_FILES);
    fake.install(&shop);
    assert_eq!(
        connect(api, "shop", r#"{"repo":"acme/shop"}"#).await.status,
        200
    );

    // signatures: none, another secret's, a body changed after signing
    let body = push("acme/shop", "main", &head, "x").to_string();
    let other = crabployd::github::sign::webhook_signature("not-the-secret", body.as_bytes());
    for sig in ["", other.as_str(), "sha256=00"] {
        let r = deliver_as(api, "push", "d-unsigned", &body, Some(sig)).await;
        assert_eq!(r.status, 401, "{sig:?}: {}", r.body);
    }
    let r = deliver_as(
        api,
        "push",
        "d-tampered",
        &body.replace("main", "evil"),
        Some(&crabployd::github::sign::webhook_signature(
            WEBHOOK_SECRET,
            body.as_bytes(),
        )),
    )
    .await;
    assert_eq!(r.status, 401);

    // a ping, then the same delivery again: a replay
    let ping = r#"{"zen":"Design for failure.","hook_id":1}"#;
    assert_eq!(
        deliver_as(api, "ping", "d-ping-1", ping, None).await.status,
        200
    );
    assert_eq!(
        deliver_as(api, "ping", "d-ping-1", ping, None).await.status,
        409
    );

    // what is not ours: another branch, a fork's pull request
    let r = deliver(api, "push", &push("acme/shop", "feature", &head, "x")).await;
    assert_eq!(r.status, 202);
    assert!(
        json_of(&r)["ignored"].as_str().unwrap().contains("feature"),
        "{}",
        r.body
    );
    let r = deliver(
        api,
        "pull_request",
        &pull_request("acme/shop", "opened", 9, &head, "stranger/shop"),
    )
    .await;
    assert_eq!(r.status, 202);
    assert!(
        json_of(&r)["ignored"].as_str().unwrap().contains("fork"),
        "{}",
        r.body
    );

    // a push to main: accepted at once, then the job runs. Docker is out of reach in this test,
    // so the build fails, and that is reported on the commit: pending, then failure.
    let r = deliver(api, "push", &push("acme/shop", "main", &head, "Ship it")).await;
    assert_eq!(r.status, 202, "{}", r.body);
    assert!(
        json_of(&r)["accepted"][0]
            .as_str()
            .unwrap()
            .contains("to production"),
        "{}",
        r.body
    );
    let wait = Deadline::new(
        "a failure status on the pushed commit",
        std::time::Duration::from_secs(60),
    );
    while !fake.statuses(&head).iter().any(|(s, _)| s == "failure") {
        wait.tick().await;
    }
    let st = fake.statuses(&head);
    assert_eq!(st[0].0, "pending", "{st:?}");
    assert!(
        !st.last().unwrap().1.is_empty(),
        "the failure says why: {st:?}"
    );

    // a pull request from a branch of the same repository: one comment, created then updated
    let pr_head = shop.commit("feature", &[("README.md", "hello\n")], "Add a readme");
    assert_eq!(
        deliver(
            api,
            "pull_request",
            &pull_request("acme/shop", "opened", 7, &pr_head, "acme/shop")
        )
        .await
        .status,
        202
    );
    let wait = Deadline::new(
        "the preview's failure status and its comment saying so",
        std::time::Duration::from_secs(60),
    );
    // the status and the comment are two requests: the comment can land just after the status
    while !fake.statuses(&pr_head).iter().any(|(s, _)| s == "failure")
        || !fake
            .comments()
            .last()
            .is_some_and(|(_, body)| body.contains("did not deploy"))
    {
        wait.tick().await;
    }
    let comments = fake.comments();
    assert!(
        comments[0]
            .0
            .starts_with("POST /repos/acme/shop/issues/7/comments"),
        "{comments:?}"
    );
    assert!(
        comments
            .iter()
            .skip(1)
            .all(|(c, _)| c.starts_with("PATCH /repos/acme/shop/issues/comments/")),
        "one comment, edited: {comments:?}"
    );

    // every delivery the server verified is in the app's log, with what it did
    let s = json_of(&call(api, Method::GET, "/v1/apps/shop/git", Some(KEY), None).await);
    let outcomes: Vec<String> = s["deliveries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["outcome"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        outcomes
            .iter()
            .any(|o| o.starts_with("deploying") && o.contains("production")),
        "{outcomes:?}"
    );
    assert!(outcomes.iter().any(|o| o.contains("fork")), "{outcomes:?}");
    assert!(!s.to_string().contains(WEBHOOK_SECRET));
    // and the installation token never shows up in the audit log
    let audit = call(api, Method::GET, "/v1/audit?limit=200", Some(KEY), None).await;
    assert!(
        audit.body.contains("triggered by GitHub push"),
        "{}",
        audit.body
    );
    assert!(!audit.body.contains(INSTALL_TOKEN));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_setup_checklist_asks_github_where_the_app_is_installed() {
    let fake = FakeGithub::start().await;
    let api = server(&fake, &tmp("setup-list")).await;
    let push = |v: &Value| {
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == "push")
            .cloned()
            .unwrap()
    };

    // no app yet: the command to register one, for an account or an organization
    let r = call(api, Method::GET, "/v1/server/setup", Some(KEY), None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let row = push(&json_of(&r));
    assert_eq!(row["done"], false);
    let cmd = row["command"]["text"].as_str().unwrap();
    assert!(
        cmd.contains("crabploy git setup") && cmd.contains("--org"),
        "{cmd}"
    );
    assert!(row["docs"].as_str().unwrap().ends_with("/github"));
    // only verified emails only and backups always count as missing; email does when verified
    // emails only is on without it (off here); the rest is optional and untagged
    let items = json_of(&r)["items"].as_array().unwrap().clone();
    let by = |id: &str| items.iter().find(|i| i["id"] == id).cloned().unwrap();
    let missing: Vec<_> = items
        .iter()
        .filter(|i| i["recommended"] == true && i["done"] == false)
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(missing, ["verified", "backups"], "{items:?}");
    assert_eq!(by("email")["tag"], "Recommended if you use verified emails");
    assert!(by("domain").get("tag").is_none() && by("push").get("tag").is_none());
    // GitHub sign-in shows this server's callback URL, exactly as the sign-in will send it
    let callback = by("github")["value"]["text"].as_str().unwrap().to_owned();
    assert!(
        callback.starts_with("http") && callback.ends_with("/auth/oidc/github/callback"),
        "{callback}"
    );

    // registered and installed (the fake GitHub has one installation, on "acme")
    set_up(api).await;
    let r = call(api, Method::GET, "/v1/server/setup", Some(KEY), None).await;
    let row = push(&json_of(&r));
    assert_eq!(row["done"], true, "{row}");
    assert_eq!(row["status"], "Connected as acme");
    assert!(row.get("command").is_none(), "{row}");
    assert!(
        !r.body.contains("PRIVATE KEY") && !r.body.contains(WEBHOOK_SECRET),
        "never a secret"
    );
}

/// A server with `shop` connected, and its state and data folder.
struct Connected {
    fake: FakeGithub,
    api: std::net::SocketAddr,
    state: std::sync::Arc<crabployd::state::State>,
    shop: Repo,
}

async fn connected(name: &str) -> Connected {
    let fake = FakeGithub::start().await;
    let root = tmp(name);
    let mut cfg = test_config(0);
    cfg.github_api_url = fake.url();
    cfg.github_url = format!("file://{}", root.display());
    let state = test_state(cfg);
    let api = start_api(state.clone()).await;
    set_up(api).await;
    let (shop, _) = Repo::create(&root, "acme/shop", APP_FILES);
    fake.install(&shop);
    let r = connect(api, "shop", r#"{"repo":"acme/shop"}"#).await;
    assert_eq!(r.status, 200, "{}", r.body);
    Connected {
        fake,
        api,
        state,
        shop,
    }
}

impl Connected {
    /// Open pull request `pr` at `sha` and wait for the reason its preview failed with.
    async fn preview_failure(&self, pr: u64, sha: &str) -> String {
        let r = deliver(
            self.api,
            "pull_request",
            &pull_request("acme/shop", "opened", pr, sha, "acme/shop"),
        )
        .await;
        assert_eq!(r.status, 202, "{}", r.body);
        let wait = Deadline::new(
            "the preview's failure comment",
            std::time::Duration::from_secs(60),
        );
        loop {
            let found = self
                .fake
                .comments()
                .into_iter()
                .map(|(_, b)| b)
                .find(|b| b.contains("did not deploy") && b.contains(&format!("(pr-{pr})")));
            if let Some(b) = found {
                return b;
            }
            wait.tick().await;
        }
    }

    /// How many build contexts wait in the data folder.
    fn staged(&self) -> usize {
        std::fs::read_dir(self.state.cfg.builds_dir())
            .map(|d| {
                d.flatten()
                    .filter(|e| e.path().extension().is_some_and(|x| x == "tgz"))
                    .count()
            })
            .unwrap_or(0)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pushed_file_reads_only_its_own_repository() {
    let c = connected("inside").await;
    let data = c.state.cfg.data_dir.clone();
    std::fs::write(data.join("private.txt"), "KEEP-THIS = PRIVATE\n").unwrap();
    let toml = |rest: &str| format!("name = \"shop\"\nport = 3000\ndomain = \"shop.test\"\n{rest}");

    let builds = [
        "build = { context = \"../..\", dockerfile = \"git/shop/Dockerfile\" }\n".to_owned(),
        format!(
            "build = {{ context = \"{}\", dockerfile = \"git/shop/Dockerfile\" }}\n",
            data.display()
        ),
        format!(
            "build = \".\"\nenv_names_from = \"{}\"\n",
            data.join("private.txt").display()
        ),
    ];
    for (i, b) in builds.iter().enumerate() {
        let sha = c.shop.commit(
            &format!("outside-{i}"),
            &[("crabploy.toml", &toml(b))],
            "Change the build",
        );
        let why = c.preview_failure(10 + i as u64, &sha).await;
        assert!(why.contains("outside the repository"), "{b}: {why}");
        assert_eq!(c.staged(), 0, "{b}");
    }

    // the same through links in the repository
    for (i, name) in ["crabploy.toml", ".env.schema", "vars.toml"]
        .into_iter()
        .enumerate()
    {
        let sha = c.shop.link(
            &format!("link-{i}"),
            name,
            &data.join("private.txt").display().to_string(),
        );
        let why = c.preview_failure(20 + i as u64, &sha).await;
        assert!(why.contains("outside the repository"), "{name}: {why}");
        assert!(!why.contains("KEEP-THIS"), "{why}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pushed_file_cannot_speak_for_another_app() {
    let c = connected("other").await;
    for app in ["bank", "shop-admin"] {
        c.state
            .store
            .upsert_app(&spec(app, &format!("{app}.test")))
            .unwrap();
        c.state
            .store
            .upsert_app(&spec("shop", "shop.test"))
            .unwrap();
        let r = call(
            c.api,
            Method::PUT,
            &format!("/v1/apps/{app}/envs"),
            Some(KEY),
            Some(r#"{"set":[{"key":"ONLY_HERE","value":"PRIVATE-VALUE","target":"all"}]}"#),
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    // another app's id, then a service whose place is another app's
    let files = [
        "id = \"bank\"\nname = \"shop\"\nbuild = \".\"\nport = 3000\nenv = { A = \"${ONLY_HERE}\" }\n",
        "name = \"shop\"\n[services.admin]\nbuild = \".\"\nport = 3000\nenv = { A = \"${ONLY_HERE}\" }\n",
    ];
    for (i, f) in files.iter().enumerate() {
        let sha = c.shop.commit(
            &format!("other-{i}"),
            &[("crabploy.toml", f)],
            "Change the app",
        );
        let why = c.preview_failure(30 + i as u64, &sha).await;
        assert!(why.contains("another app"), "{f}: {why}");
        assert!(!why.contains("PRIVATE-VALUE"), "{why}");
        assert_eq!(c.staged(), 0, "{f}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pull_request_does_not_rename_the_app() {
    let c = connected("rename").await;
    c.state
        .store
        .upsert_app(&spec("shop", "shop.test"))
        .unwrap();
    let id = c.state.store.get_app("shop").unwrap().unwrap().spec.id;
    let long = "\u{e9}".repeat(60);
    for (i, name) in ["renamed", long.as_str()].into_iter().enumerate() {
        let sha = c.shop.commit(
            &format!("rename-{i}"),
            &[(
                "crabploy.toml",
                &format!("id = \"{id}\"\nname = \"{name}\"\n[services.web]\nbuild = \".\"\nport = 3000\n"),
            )],
            "Rename",
        );
        c.preview_failure(40 + i as u64, &sha).await;
        assert!(c.state.store.get_app("shop").unwrap().is_some(), "{name}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn unsigned_deliveries_do_not_crowd_out_github() {
    let c = connected("crowd").await;
    let mut refused = 0;
    for i in 0..200 {
        let r = deliver_as(c.api, "push", &format!("junk-{i}"), "{}", Some("sha256=00")).await;
        refused += (r.status == 429) as u32;
    }
    assert!(refused > 100, "{refused}");
    let log = call(c.api, Method::GET, "/v1/audit?limit=200", Some(KEY), None).await;
    assert!(log.body.matches("github-webhook").count() < 50);
}

#[tokio::test(flavor = "multi_thread")]
async fn apps_keep_their_envs_to_themselves() {
    use crabployd::engine::merge_envs;
    let state = test_state(test_config(0));
    let api = start_api(state.clone()).await;
    let store = &state.store;
    let mut old = spec("shop-admin", "admin.test");
    store.upsert_app(&old).unwrap();
    old = store.get_app("shop-admin").unwrap().unwrap().spec;
    let set = r#"{"set":[{"key":"ONLY_HERE","value":"x","target":"all"}]}"#;
    let r = call(
        api,
        Method::PUT,
        "/v1/apps/shop-admin/envs",
        Some(KEY),
        Some(set),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let envs = |s: &_| merge_envs(&state, s, Default::default()).map(|m| m.env.len());

    // a service that would land in another app's place
    let mut service = spec("shop-admin", "other.test");
    service.group = "shop".into();
    service.service = "admin".into();
    assert!(envs(&service).is_err());
    assert!(store.upsert_app(&service).is_err());

    // a renamed app keeps its envs; a new app with the old name starts without any
    old.name = "desk".into();
    assert_eq!(envs(&old).unwrap(), 1);
    store.upsert_app(&old).unwrap();
    let new = spec("shop-admin", "new.test");
    assert_eq!(envs(&new).unwrap(), 0);
    store.upsert_app(&new).unwrap();
    assert_eq!(envs(&new).unwrap(), 0);
    assert_eq!(envs(&old).unwrap(), 1);
}
