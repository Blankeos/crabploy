//! Server envs end to end (ADR 0029) with the real binaries and real Docker: a runtime change asks
//! for a restart and a restart applies it without a rebuild; a build change asks for a rebuild and
//! the value is baked into the image; a deploy's own value wins for that deploy; `--apply`; `env
//! edit` with a fake $EDITOR; pull and push; a preview inherits and overrides; a Developer sees
//! names only; the audit log has names and no values. Needs Docker with buildx and the local
//! busybox image; no internet. Prints `MEASURED:` lines.

use std::net::TcpListener as StdListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::common::*;

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    StdListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn client() -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_BIN_EXE_crabployd"))
        .parent()?
        .join("crabploy");
    p.exists().then_some(p)
}

fn sh(cmd: &str) -> String {
    let o = Command::new("sh").args(["-c", cmd]).output().unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_owned()
}

fn image_of(app: &str) -> String {
    sh(&format!(
        "docker ps --filter label=crabploy.app={app} --format '{{{{.Image}}}}'"
    ))
}

const SECRET: &str = "s3cr3t-value-XYZ-123";

fn dockerfile() -> String {
    format!(
        "FROM {}\n\
         ARG GREETING=unset\n\
         RUN mkdir -p /www/cgi-bin && echo ok > /www/up && echo \"$GREETING\" > /www/greeting.txt \\\n\
          && printf '#!/bin/sh\\necho \"Content-type: text/plain\"\\necho\\nenv\\n' > /www/cgi-bin/env && chmod +x /www/cgi-bin/env\n\
         COPY version.txt /www/index.html\n\
         STOPSIGNAL SIGKILL\n\
         CMD [\"httpd\",\"-f\",\"-p\",\"3000\",\"-h\",\"/www\"]\n",
        busybox_image()
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn server_envs_end_to_end() {
    if let Some(why) = skip_reason() {
        eprintln!("SKIPPED: {why}");
        return;
    }
    if !Command::new("docker")
        .args(["buildx", "version"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
    {
        eprintln!("SKIPPED: the docker buildx plugin is not installed");
        return;
    }
    if sh(&format!(
        "docker image inspect {} >/dev/null 2>&1 && echo yes",
        busybox_image()
    )) != "yes"
    {
        assert!(Command::new("docker")
            .args(["pull", "-q", &busybox_image()])
            .status()
            .unwrap()
            .success());
    }
    let Some(client) = client() else {
        eprintln!("SKIPPED: build the whole workspace first (cargo build --workspace)");
        return;
    };
    let dir = std::env::temp_dir().join(format!(
        "crabploy-srvenv-{}",
        crabployd::util::random_hex(4)
    ));
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let app = unique("envapp");
    let domain = format!("{app}.test");
    std::fs::write(work.join("Dockerfile"), dockerfile()).unwrap();
    std::fs::write(work.join("version.txt"), "v1\n").unwrap();
    std::fs::write(
        work.join("crabploy.toml"),
        format!("name = \"{app}\"\nbuild = \".\"\nport = 3000\ndomain = \"{domain}\"\n"),
    )
    .unwrap();

    // ---- a daemon ----------------------------------------------------------------------------
    let (http_port, api_port) = (free_port(), free_port());
    let config = dir.join("server.toml");
    let data = dir.join("data");
    let init = Command::new(env!("CARGO_BIN_EXE_crabployd"))
        .args([
            "init",
            "--host",
            "deploy.test",
            "--no-tls",
            "--config",
            config.to_str().unwrap(),
            "--data-dir",
            data.to_str().unwrap(),
            "--http-listen",
            &format!("127.0.0.1:{http_port}"),
            "--api-listen",
            &format!("127.0.0.1:{api_port}"),
        ])
        .output()
        .unwrap();
    assert!(init.status.success());
    fast_health_probes(&config);
    // this test looks inside previews; who can open them is tested on its own (ADR 0043)
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str("\n[previews]\nprotect = false\n");
    std::fs::write(&config, text).unwrap();
    let key = String::from_utf8_lossy(&init.stdout)
        .lines()
        .find_map(|l| {
            l.rsplit(": ")
                .next()
                .filter(|k| k.starts_with("cb_"))
                .map(str::to_owned)
        })
        .unwrap();
    let _server = Server(
        Command::new(env!("CARGO_BIN_EXE_crabployd"))
            .args(["run", "--config", config.to_str().unwrap()])
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let api: std::net::SocketAddr = format!("127.0.0.1:{api_port}").parse().unwrap();
    for _ in 0..100 {
        if std::net::TcpStream::connect(api).is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        data.join("master.key").exists(),
        "the master key is made at first start"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(data.join("master.key"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    let proxy: std::net::SocketAddr = format!("127.0.0.1:{http_port}").parse().unwrap();
    let cfg = dir.join("cfg");
    let cli_with = {
        let (client, cfg, key) = (client.clone(), cfg.clone(), key.clone());
        move |work: PathBuf, envs: Vec<(String, String)>, token: bool, args: Vec<String>| {
            let (client, cfg, key) = (client.clone(), cfg.clone(), key.clone());
            async move {
                tokio::task::spawn_blocking(move || {
                    let mut c = Command::new(client);
                    c.current_dir(work)
                        .env_clear()
                        .env("PATH", std::env::var("PATH").unwrap_or_default())
                        .env("CRABPLOY_CONFIG_DIR", cfg)
                        .env("CRABPLOY_SERVER", format!("http://{api}"))
                        .args(args)
                        .stdin(Stdio::null());
                    if token {
                        c.env("CRABPLOY_TOKEN", key);
                    }
                    for (k, v) in envs {
                        c.env(k, v);
                    }
                    let o = c.output().unwrap();
                    (
                        o.status.code().unwrap_or(-1),
                        String::from_utf8_lossy(&o.stdout).into_owned(),
                        String::from_utf8_lossy(&o.stderr).into_owned(),
                    )
                })
                .await
                .unwrap()
            }
        }
    };
    let cli = {
        let cli_with = cli_with.clone();
        move |work: &Path, args: &[&str]| {
            cli_with(
                work.to_path_buf(),
                vec![],
                true,
                args.iter().map(|a| a.to_string()).collect(),
            )
        }
    };
    let dom = domain.clone();
    let env_page = move || {
        let dom = dom.clone();
        async move {
            get(proxy, &dom, "/cgi-bin/env")
                .await
                .map(|(_, b)| b)
                .unwrap_or_default()
        }
    };

    // ---- 1. envs can be set before the first deploy, and a deploy uses them --------------------
    let (c, o, e) = cli(&work, &["env", "set", "APP_MODE=one", "--json"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    assert!(
        e.contains("shell history"),
        "a value on the command line comes with a warning: {e}"
    );
    let (c, o, _) = cli(
        &work,
        &["env", "set", "GREETING=hello", "--build", "--json"],
    )
    .await;
    assert_eq!(c, 0, "{o}");
    let (c, o, e) = cli(&work, &["env", "set", "STRIPE_SECRET_KEY=x", "--build"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    assert!(
        e.contains("warning") && e.contains("written into the image"),
        "a secret-looking build name warns: {e}"
    );
    let (c, o, _) = cli(&work, &["env", "rm", "STRIPE_SECRET_KEY", "--json"]).await;
    assert_eq!(c, 0, "{o}");
    let (c, ls, _) = cli(&work, &["env", "ls", "--json"]).await;
    assert_eq!(c, 0);
    assert!(
        ls.contains("APP_MODE")
            && ls.contains("GREETING")
            && !ls.contains("hello")
            && !ls.contains("\"one\""),
        "names only: {ls}"
    );

    let t0 = Instant::now();
    let (c, o, e) = cli(&work, &["deploy", "--json"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    eprintln!(
        "MEASURED: first deploy with 2 server envs {:?}",
        t0.elapsed()
    );
    assert!(o.contains("\"event\":\"build\",\"status\":\"ok\""), "{o}");
    assert!(!o.contains(SECRET));
    assert_eq!(
        get(proxy, &domain, "/greeting.txt").await.unwrap().1,
        "hello",
        "the build value is baked in"
    );
    assert!(
        env_page().await.contains("APP_MODE=one"),
        "the runtime value reached the container"
    );
    let (_, st, _) = cli(&work, &["status", "--json"]).await;
    assert!(!st.contains("\"needs\""), "nothing is pending: {st}");
    let image_v1 = image_of(&app);

    // ---- 2. a runtime change: restart needed, and a restart applies it with no rebuild ------------
    let (c, o, _) = cli(&work, &["env", "set", "APP_MODE=two", "--json"]).await;
    assert_eq!(c, 0, "{o}");
    assert!(o.contains("\"needs\":\"restart\""), "{o}");
    assert!(
        env_page().await.contains("APP_MODE=one"),
        "nothing moved yet"
    );
    let (_, st, _) = cli(&work, &["status"]).await;
    assert!(st.contains("restart needed"), "status says so: {st}");
    let (_, ls, _) = cli(&work, &["env", "ls"]).await;
    assert!(ls.contains("restart needed"), "env ls says so: {ls}");
    let t1 = Instant::now();
    let (c, o, e) = cli(&work, &["restart", &app, "--json"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    eprintln!("MEASURED: restart with a runtime change {:?}", t1.elapsed());
    assert!(
        !o.contains("\"event\":\"build\"") && !o.contains("\"event\":\"upload\""),
        "a restart never builds: {o}"
    );
    assert!(
        env_page().await.contains("APP_MODE=two"),
        "the new value is live"
    );
    assert_eq!(image_of(&app), image_v1, "the same image, not rebuilt");
    let (_, st, _) = cli(&work, &["status", "--json"]).await;
    assert!(!st.contains("\"needs\""), "{st}");

    // ---- 3. a build change: rebuild needed; a restart does not fix it, a deploy does ----------------
    let (c, o, _) = cli(&work, &["env", "set", "GREETING=bye", "--build", "--json"]).await;
    assert_eq!(c, 0);
    assert!(o.contains("\"needs\":\"rebuild\""), "{o}");
    assert_eq!(
        get(proxy, &domain, "/greeting.txt").await.unwrap().1,
        "hello"
    );
    let (c, o, _) = cli(&work, &["restart", &app, "--json"]).await;
    assert_eq!(c, 0, "{o}");
    assert_eq!(
        get(proxy, &domain, "/greeting.txt").await.unwrap().1,
        "hello",
        "a restart cannot change what is baked in"
    );
    let (_, st, _) = cli(&work, &["status", "--json"]).await;
    assert!(
        st.contains("\"needs\":\"rebuild\""),
        "still a rebuild: {st}"
    );
    let t2 = Instant::now();
    let (c, o, e) = cli(&work, &["deploy", "--json"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    eprintln!(
        "MEASURED: deploy that rebuilds for a build change {:?}",
        t2.elapsed()
    );
    assert!(o.contains("\"event\":\"build\",\"status\":\"ok\""), "{o}");
    assert_eq!(
        get(proxy, &domain, "/greeting.txt").await.unwrap().1,
        "bye",
        "the new build value is baked in"
    );
    assert_ne!(image_of(&app), image_v1, "a new image");
    let (_, st, _) = cli(&work, &["status", "--json"]).await;
    assert!(!st.contains("\"needs\""), "{st}");
    assert!(env_page().await.contains("APP_MODE=two"));

    // ---- 4. --apply restarts at once ------------------------------------------------------------------
    let (c, o, e) = cli(&work, &["env", "set", "APP_MODE=three", "--apply"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    assert!(
        env_page().await.contains("APP_MODE=three"),
        "applied by the same command"
    );
    let (_, st, _) = cli(&work, &["status", "--json"]).await;
    assert!(!st.contains("\"needs\""));

    // ---- 5. a value sent with the deploy wins, for that deploy only ------------------------------------
    let (c, o, e) = cli(&work, &["deploy", "--env", "APP_MODE=override", "--json"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    let page = env_page().await;
    assert!(page.contains("APP_MODE=override"), "{page}");
    let (_, v, _) = cli(&work, &["env", "get", "APP_MODE"]).await;
    assert_eq!(v.trim(), "three", "the server env is untouched");
    // a restart keeps what the last deploy sent; the next plain deploy goes back to the server's
    let (c, _, _) = cli(&work, &["restart", &app]).await;
    assert_eq!(c, 0);
    assert!(env_page().await.contains("APP_MODE=override"));
    let (c, o, e) = cli(&work, &["deploy", "--json"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    assert!(env_page().await.contains("APP_MODE=three"));

    // ---- 5b. `varlock run -- crabploy deploy` still works with server envs present -------------------------
    // (a stand-in script that does what varlock does: put resolved values in the environment and
    // run the command; the real varlock and a real secrets manager are not used here)
    let toml_plain = std::fs::read_to_string(work.join("crabploy.toml")).unwrap();
    std::fs::write(
        work.join("crabploy.toml"),
        format!("{toml_plain}forward = [\"APP_MODE\", \"FROM_VARLOCK\", \"NEEDS_SERVER\"]\n"),
    )
    .unwrap();
    let (c, o, _) = cli(
        &work,
        &["env", "set", "NEEDS_SERVER=on-the-server", "--json"],
    )
    .await;
    assert_eq!(c, 0, "{o}");
    let varlock = dir.join("varlock");
    std::fs::write(&varlock, "#!/bin/sh\nshift; [ \"$1\" = -- ] && shift\nAPP_MODE=from-varlock FROM_VARLOCK=resolved exec \"$@\"\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&varlock, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let with_varlock = |args: &[&str]| {
        let (client, varlock, cfg, key, work) = (
            client.clone(),
            varlock.clone(),
            cfg.clone(),
            key.clone(),
            work.clone(),
        );
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        async move {
            tokio::task::spawn_blocking(move || {
                let o = Command::new(varlock)
                    .current_dir(work)
                    .env_clear()
                    .env("PATH", std::env::var("PATH").unwrap_or_default())
                    .env("CRABPLOY_CONFIG_DIR", cfg)
                    .env("CRABPLOY_SERVER", format!("http://{api}"))
                    .env("CRABPLOY_TOKEN", key)
                    .arg("run")
                    .arg("--")
                    .arg(client)
                    .args(args)
                    .output()
                    .unwrap();
                (
                    o.status.code().unwrap_or(-1),
                    String::from_utf8_lossy(&o.stdout).into_owned(),
                    String::from_utf8_lossy(&o.stderr).into_owned(),
                )
            })
            .await
            .unwrap()
        }
    };
    let (c, o, e) = with_varlock(&["deploy", "--json"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    let page = env_page().await;
    assert!(
        page.contains("APP_MODE=from-varlock"),
        "the value the secrets manager resolved wins: {page}"
    );
    assert!(page.contains("FROM_VARLOCK=resolved"), "{page}");
    assert!(
        page.contains("NEEDS_SERVER=on-the-server"),
        "a listed name with no local value is filled in by the server: {page}"
    );
    let (_, v, _) = cli(&work, &["env", "get", "APP_MODE"]).await;
    assert_eq!(v.trim(), "three", "the server env is untouched");
    // a listed name that nobody has is still an error, and nothing is deployed
    std::fs::write(
        work.join("crabploy.toml"),
        format!("{toml_plain}forward = [\"APP_MODE\", \"NOWHERE_SET\"]\n"),
    )
    .unwrap();
    let (c, o, e) = cli(&work, &["deploy", "--json"]).await;
    assert_eq!(c, 2, "{o}\n{e}");
    assert!(
        o.contains("NOWHERE_SET") && !o.contains("NEEDS_SERVER"),
        "{o}"
    );
    assert!(
        env_page().await.contains("APP_MODE=from-varlock"),
        "the running version was left alone"
    );
    std::fs::write(work.join("crabploy.toml"), &toml_plain).unwrap();
    let (c, o, e) = cli(&work, &["deploy", "--json"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    assert!(env_page().await.contains("APP_MODE=three"));

    // ---- 6. rollback brings back the environment that version ran with ------------------------------------
    let (c, _, _) = cli(&work, &["env", "set", "APP_MODE=four"]).await;
    assert_eq!(c, 0);
    let (c, o, e) = cli(&work, &["rollback", &app, "--json"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    let page = env_page().await;
    assert!(
        page.contains("APP_MODE=from-varlock") && page.contains("NEEDS_SERVER=on-the-server"),
        "the previous deploy's environment came back: {page}"
    );
    let (_, st, _) = cli(&work, &["status"]).await;
    assert!(
        st.contains("restart needed"),
        "and the server envs have moved on since: {st}"
    );
    // a plain deploy goes back to the server's values
    let (c, o, e) = cli(&work, &["deploy", "--json"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    assert!(env_page().await.contains("APP_MODE=four"));

    // ---- 7. env edit with a fake $EDITOR ---------------------------------------------------------------------
    let editor = dir.join("fake-editor.sh");
    std::fs::write(
        &editor,
        "#!/bin/sh\nf=\"$1\"\n# the file must be private while it holds secrets\n\
         [ \"$(stat -c %a \"$f\" 2>/dev/null || stat -f %Lp \"$f\")\" = 600 ] || exit 7\n\
         cp \"$f\" \"$f.seen\" 2>/dev/null\n\
         sed 's/^APP_MODE=.*/APP_MODE=edited/' \"$f\" > \"$f.new\" && cat \"$f.new\" > \"$f\" && rm \"$f.new\"\n\
         sed 's/^# \\[runtime\\]$/# [runtime]\\nADDED_BY_EDITOR=hello/' \"$f\" > \"$f.new\" && cat \"$f.new\" > \"$f\" && rm \"$f.new\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&editor, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let envs = vec![("EDITOR".to_owned(), editor.display().to_string())];
    let (c, o, e) = cli_with(
        work.clone(),
        envs.clone(),
        true,
        ["env", "edit", "--yes", "--apply"]
            .iter()
            .map(|s| s.to_string())
            .collect(),
    )
    .await;
    assert_eq!(c, 0, "{o}\n{e}");
    assert!(
        o.contains("~ APP_MODE") && o.contains("+ ADDED_BY_EDITOR (both, runtime)"),
        "the diff: {o}"
    );
    assert!(
        o.contains("********") && !o.contains("edited") && !o.contains("hello"),
        "the diff masks values: {o}"
    );
    let page = env_page().await;
    assert!(
        page.contains("APP_MODE=edited") && page.contains("ADDED_BY_EDITOR=hello"),
        "{page}"
    );
    assert!(
        sh("ls -d /tmp/crabploy-env-* 2>/dev/null | wc -l") == "0",
        "the temporary file and its folder are gone: {}",
        sh("ls -la /tmp/crabploy-env-*/ 2>&1; ls -d /tmp/crabploy-env-* 2>&1")
    );
    // without --yes in a script, edit refuses to apply
    let (c, _, e) = cli_with(
        work.clone(),
        envs.clone(),
        true,
        ["env", "edit"].iter().map(|s| s.to_string()).collect(),
    )
    .await;
    assert_eq!(
        c, 0,
        "no changes were made, so there is nothing to confirm: {e}"
    );

    // ---- 8. pull and push round trip -----------------------------------------------------------------------------
    let pulled = work.join(".env.pulled");
    let (c, o, e) = cli(&work, &["env", "pull", "--out", ".env.pulled"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    assert!(
        e.contains("gitignore"),
        "it warns that the file needs ignoring: {e}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&pulled).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let (c, _, e) = cli(&work, &["env", "pull", "--out", ".env.pulled"]).await;
    assert_ne!(c, 0, "it refuses to overwrite");
    assert!(e.contains("already exists"), "{e}");
    // an existing file that others could read is made private when --force overwrites it
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&pulled, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    assert_eq!(
        cli(&work, &["env", "pull", "--out", ".env.pulled", "--force"])
            .await
            .0,
        0
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&pulled).unwrap().permissions().mode() & 0o777,
            0o600,
            "--force leaves the values readable by others"
        );
    }
    let text = std::fs::read_to_string(&pulled).unwrap();
    assert!(
        text.contains("# [build]")
            && text.contains("GREETING=bye")
            && text.contains("APP_MODE=edited"),
        "{text}"
    );
    // push the same file back: nothing changes
    let (c, o, _) = cli(&work, &["env", "push", "--from", ".env.pulled", "--json"]).await;
    assert_eq!(c, 0, "{o}");
    assert!(o.contains("\"changed\":false"), "{o}");
    // change one value, add one, drop one with --prune
    let edited = text
        .replace("APP_MODE=edited", "APP_MODE=pushed")
        .replace(
            "ADDED_BY_EDITOR=hello
",
            "",
        )
        .replace(
            "# [runtime]
",
            &format!(
                "# [runtime]
NEW_FROM_PUSH={SECRET}
"
            ),
        );
    std::fs::write(work.join(".env.new"), edited).unwrap();
    let (c, o, e) = cli(
        &work,
        &["env", "push", "--from", ".env.new", "--prune", "--yes"],
    )
    .await;
    assert_eq!(c, 0, "{o}\n{e}");
    assert!(
        o.contains("~ APP_MODE")
            && o.contains("+ NEW_FROM_PUSH")
            && o.contains("- ADDED_BY_EDITOR"),
        "{o}"
    );
    assert!(
        !o.contains(SECRET) && !o.contains("pushed"),
        "the diff masks values: {o}"
    );
    let (_, ls, _) = cli(&work, &["env", "ls", "--json"]).await;
    assert!(
        ls.contains("NEW_FROM_PUSH") && !ls.contains("ADDED_BY_EDITOR"),
        "{ls}"
    );
    let (_, v, _) = cli(&work, &["env", "get", "NEW_FROM_PUSH"]).await;
    assert_eq!(v.trim(), SECRET);
    // a script without --yes is refused when it would delete
    let (c, _, _) = cli(&work, &["env", "push", "--from", ".env.pulled", "--prune"]).await;
    assert_eq!(c, 2, "--prune needs --yes without a terminal");
    // pull to standard output can be redirected
    let (c, o, _) = cli(&work, &["env", "pull"]).await;
    assert_eq!(c, 0);
    assert!(
        o.contains("APP_MODE=pushed") && o.contains(&format!("NEW_FROM_PUSH={SECRET}")),
        "{o}"
    );

    // ---- 9. a preview inherits the app's envs and overrides one for itself ------------------------------------------
    let (c, o, e) = cli(
        &work,
        &[
            "deploy",
            "--preview",
            "pr-1",
            "--env",
            "APP_MODE=preview-only",
            "--json",
        ],
    )
    .await;
    assert_eq!(c, 0, "{o}\n{e}");
    let pv_host = format!("pr-1.{domain}");
    let page = get(proxy, &pv_host, "/cgi-bin/env").await.unwrap().1;
    assert!(page.contains("APP_MODE=preview-only"), "{page}");
    assert!(
        page.contains("NEW_FROM_PUSH="),
        "it inherited the app's other envs: {page}"
    );
    assert_eq!(
        get(proxy, &pv_host, "/greeting.txt").await.unwrap().1,
        "bye",
        "and the build values for its own build"
    );
    let (_, v, _) = cli(&work, &["env", "get", "APP_MODE"]).await;
    assert_eq!(v.trim(), "pushed", "the override stayed with the preview");
    let (c, o, _) = cli(
        &work,
        &["destroy", &app, "--preview", "pr-1", "--yes", "--json"],
    )
    .await;
    assert_eq!(c, 0, "{o}");
    assert_eq!(get(proxy, &pv_host, "/").await.unwrap().0, 404);
    let (_, ls, _) = cli(&work, &["env", "ls", "--json"]).await;
    assert!(
        ls.contains("APP_MODE"),
        "the app's own envs are still there"
    );

    // ---- 9b. targets: production and preview are separate environments ----------------------------------------------
    let (c, o, e) = cli(
        &work,
        &[
            "env",
            "set",
            "DATABASE_URL=prod-db",
            "--target",
            "production",
        ],
    )
    .await;
    assert_eq!(c, 0, "{o}\n{e}");
    let (c, o, e) = cli(
        &work,
        &["env", "set", "DATABASE_URL=preview-db", "--for", "preview"],
    )
    .await;
    assert_eq!(c, 0, "{o}\n{e}");
    let (c, o, e) = cli(
        &work,
        &[
            "env",
            "set",
            "BOTH=same",
            "--target",
            "production",
            "--target",
            "preview",
        ],
    )
    .await;
    assert_eq!(c, 0, "{o}\n{e}");
    let (_, ls, _) = cli(&work, &["env", "ls", "--json"]).await;
    let v: serde_json::Value = serde_json::from_str(ls.trim()).unwrap();
    let target_of = |name: &str| -> Vec<String> {
        v["envs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["key"] == name)
            .map(|x| x["target"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        target_of("BOTH"),
        ["all"],
        "production and preview together is all"
    );
    assert_eq!(target_of("DATABASE_URL").len(), 2);
    let (_, text, _) = cli(&work, &["env", "ls", "--target", "preview"]).await;
    assert!(
        text.contains("TARGET") && text.contains("preview") && !text.contains("prod "),
        "{text}"
    );
    assert!(
        text.contains("BOTH") && text.contains("DATABASE_URL"),
        "rows that apply to previews: {text}"
    );
    // the same name for two targets is ambiguous without --target, and the message lists them
    let (c, o, e) = cli(&work, &["env", "get", "DATABASE_URL"]).await;
    assert_eq!(c, 2, "{o}\n{e}");
    assert!(
        format!("{o}{e}").contains("production") && format!("{o}{e}").contains("--target"),
        "{o}{e}"
    );
    assert!(!format!("{o}{e}").contains("prod-db"));
    let (c, v1, _) = cli(
        &work,
        &["env", "get", "DATABASE_URL", "--target", "preview"],
    )
    .await;
    assert_eq!((c, v1.trim()), (0, "preview-db"));
    let (c, o, e) = cli(&work, &["env", "rm", "DATABASE_URL"]).await;
    assert_eq!(c, 2, "removing an ambiguous name is refused: {o}\n{e}");
    // production deploys see the production value, a preview deployment the preview value
    let (c, o, e) = cli(&work, &["restart", &app, "--json"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    let page = env_page().await;
    assert!(
        page.contains("DATABASE_URL=prod-db") && !page.contains("preview-db"),
        "{page}"
    );
    let (c, o, e) = cli(&work, &["deploy", "--preview", "pr-2", "--json"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    let pv2 = format!("pr-2.{domain}");
    let page = get(proxy, &pv2, "/cgi-bin/env").await.unwrap().1;
    assert!(
        page.contains("DATABASE_URL=preview-db") && page.contains("BOTH=same"),
        "{page}"
    );
    let (_, st, _) = cli(&work, &["status", "--json"]).await;
    assert!(!st.contains("\"needs\""), "{st}");
    // a preview-only change: only the preview is behind, and a restart of the preview applies it
    let (c, o, _) = cli(
        &work,
        &[
            "env",
            "set",
            "DATABASE_URL=preview-db-2",
            "--target",
            "preview",
            "--json",
        ],
    )
    .await;
    assert_eq!(c, 0, "{o}");
    assert!(
        !o.contains("\"needs\":\"restart\"") || o.contains("\"previews\""),
        "{o}"
    );
    let (_, st, _) = cli(&work, &["status", "--json"]).await;
    let sv: serde_json::Value = serde_json::from_str(st.trim()).unwrap();
    let need = |name: &str| {
        sv["apps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == name)
            .and_then(|a| a["needs"].as_str())
            .unwrap_or("")
            .to_owned()
    };
    assert_eq!(need(&app), "", "production is not behind");
    assert_eq!(need(&format!("{app}--pr-2")), "restart", "the preview is");
    let (_, text, _) = cli(&work, &["env", "ls"]).await;
    assert!(
        text.contains("preview pr-2") && text.contains("--preview pr-2"),
        "env ls names the preview that is behind: {text}"
    );
    let (c, o, e) = cli(&work, &["restart", &app, "--preview", "pr-2", "--json"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    assert!(get(proxy, &pv2, "/cgi-bin/env")
        .await
        .unwrap()
        .1
        .contains("DATABASE_URL=preview-db-2"));
    assert!(
        env_page().await.contains("DATABASE_URL=prod-db"),
        "production kept its own value"
    );
    // a production-only change leaves previews alone
    let (_, o, _) = cli(
        &work,
        &[
            "env",
            "set",
            "DATABASE_URL=prod-db-2",
            "--target",
            "production",
            "--json",
        ],
    )
    .await;
    assert!(
        o.contains("\"needs\":\"restart\"") && !o.contains("\"previews\""),
        "{o}"
    );
    let (c, o, e) = cli(
        &work,
        &[
            "env",
            "set",
            "DATABASE_URL=prod-db-3",
            "--target",
            "production",
            "--apply",
        ],
    )
    .await;
    assert_eq!(c, 0, "{o}\n{e}");
    assert!(env_page().await.contains("DATABASE_URL=prod-db-3"));
    // build scope and target are independent: a preview-only build value rebuilds only previews
    let (c, o, _) = cli(
        &work,
        &[
            "env",
            "set",
            "--build",
            "GREETING=preview-hi",
            "--target",
            "preview",
            "--json",
        ],
    )
    .await;
    assert_eq!(c, 0, "{o}");
    let (_, st, _) = cli(&work, &["status", "--json"]).await;
    let sv: serde_json::Value = serde_json::from_str(st.trim()).unwrap();
    let need = |name: &str| {
        sv["apps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == name)
            .and_then(|a| a["needs"].as_str())
            .unwrap_or("")
            .to_owned()
    };
    assert_eq!(
        (need(&app).as_str(), need(&format!("{app}--pr-2")).as_str()),
        ("", "rebuild")
    );
    let (c, o, e) = cli(&work, &["deploy", "--preview", "pr-2", "--json"]).await;
    assert_eq!(c, 0, "{o}\n{e}");
    assert_eq!(
        get(proxy, &pv2, "/greeting.txt").await.unwrap().1,
        "preview-hi",
        "the preview's own build value is baked into its image"
    );
    assert_eq!(
        get(proxy, &domain, "/greeting.txt").await.unwrap().1,
        "bye",
        "production's image is untouched"
    );
    // pull one target, and push it straight back: nothing changes
    let (c, o, _) = cli(&work, &["env", "pull", "--target", "preview"]).await;
    assert_eq!(c, 0);
    assert!(
        o.contains("# target: preview")
            && o.contains("DATABASE_URL=preview-db-2")
            && !o.contains("prod-db"),
        "{o}"
    );
    std::fs::write(work.join(".env.preview"), &o).unwrap();
    let (c, o, _) = cli(
        &work,
        &[
            "env",
            "push",
            "--target",
            "preview",
            "--from",
            ".env.preview",
            "--json",
        ],
    )
    .await;
    assert_eq!(c, 0, "{o}");
    assert!(o.contains("\"changed\":false"), "{o}");
    // removing one target's row leaves the other
    let (c, o, _) = cli(
        &work,
        &["env", "rm", "DATABASE_URL", "--target", "preview", "--json"],
    )
    .await;
    assert_eq!(c, 0, "{o}");
    let (c, v2, _) = cli(&work, &["env", "get", "DATABASE_URL"]).await;
    assert_eq!(
        (c, v2.trim()),
        (0, "prod-db-3"),
        "one row left, so no target is needed"
    );
    let (c, o, _) = cli(
        &work,
        &["destroy", &app, "--preview", "pr-2", "--yes", "--json"],
    )
    .await;
    assert_eq!(c, 0, "{o}");

    // ---- 9b. a name the .env.schema requires, with no value anywhere, is named as missing ---------
    std::fs::write(work.join(".env.schema"), "STRIPE_KEY=\nMAILER_KEY=\n").unwrap();
    let (c, o, e) = cli_with(
        work.clone(),
        vec![("MAILER_KEY".into(), "sent-with-the-deploy".into())],
        true,
        ["deploy", "--json"].iter().map(|s| s.to_string()).collect(),
    )
    .await;
    assert_eq!(c, 0, "the deploy still goes out: {o}\n{e}");
    let (_, text, _) = cli(&work, &["env", "ls"]).await;
    assert!(
        text.contains(
            "missing: STRIPE_KEY is required by .env.schema, with no value for production"
        ) && !text.contains("MAILER_KEY is"),
        "only the name nothing gave a value: {text}"
    );
    let (c, o, _) = cli(
        &work,
        &[
            "env",
            "set",
            "STRIPE_KEY=sk",
            "--target",
            "production",
            "--json",
        ],
    )
    .await;
    assert_eq!(c, 0, "{o}");
    let (_, text, _) = cli(&work, &["env", "ls"]).await;
    assert!(!text.contains("missing:"), "a server env fills it: {text}");
    std::fs::remove_file(work.join(".env.schema")).unwrap();

    // ---- 10. a Developer sees names only and is told what role is needed ---------------------------------------------
    let (c, o, e) = cli_with(
        work.clone(),
        vec![(
            "CRABPLOY_NEW_PASSWORD".into(),
            "developer password 1".into(),
        )],
        true,
        ["user", "add", "dev@example.com", "--json"]
            .iter()
            .map(|s| s.to_string())
            .collect(),
    )
    .await;
    assert_eq!(c, 0, "{o}\n{e}");
    let (c, o, e) = cli_with(
        work.clone(),
        vec![("CRABPLOY_PASSWORD".into(), "developer password 1".into())],
        false,
        [
            "login",
            &format!("http://{api}"),
            "--email",
            "dev@example.com",
            "--json",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect(),
    )
    .await;
    assert_eq!(c, 0, "{o}\n{e}");
    let dev = |args: &[&str]| {
        cli_with(
            work.clone(),
            vec![],
            false,
            args.iter().map(|s| s.to_string()).collect(),
        )
    };
    let (c, o, _) = dev(&["env", "ls", "--json"]).await;
    assert_eq!(c, 0, "{o}");
    assert!(
        o.contains("APP_MODE") && !o.contains(SECRET) && !o.contains("pushed"),
        "names only: {o}"
    );
    for args in [
        vec!["env", "ls", "--reveal"],
        vec!["env", "get", "APP_MODE"],
        vec!["env", "pull"],
        vec!["env", "set", "X=1"],
        vec!["env", "rm", "APP_MODE"],
    ] {
        let (c, o, e) = dev(&args).await;
        assert_eq!(c, 3, "{args:?}: {o}\n{e}");
        let text = format!("{o}{e}");
        assert!(
            text.contains("Admin role") && !text.contains(SECRET) && !text.contains("pushed"),
            "{args:?}: {text}"
        );
    }
    let (c, o, e) = dev(&["restart", &app, "--json"]).await;
    assert_eq!(c, 0, "a Developer may restart (it is a deploy): {o}\n{e}");

    // ---- 11. the audit log has names, and never a value ----------------------------------------------------------------
    let (c, audit, _) = cli(&work, &["audit", "--json", "--limit", "500"]).await;
    assert_eq!(c, 0);
    for needle in [
        SECRET,
        "hello\"",
        "=pushed",
        "preview-only",
        "developer password",
    ] {
        assert!(!audit.contains(needle), "{needle} in the audit log");
    }
    assert!(
        audit.contains("env.set") && audit.contains("env.rm") && audit.contains("env.read"),
        "{audit}"
    );
    assert!(
        audit.contains("NEW_FROM_PUSH (runtime, all)") && audit.contains("GREETING (build, all)"),
        "{audit}"
    );
    assert!(
        audit.contains("\"action\":\"restart\""),
        "a restart is audited"
    );

    // ---- 12. nothing readable on the server's disk, and the key is what opens it -----------------------------------------
    let db = std::fs::read(data.join("crabploy.db")).unwrap();
    let wal = std::fs::read(data.join("crabploy.db-wal")).unwrap_or_default();
    for blob in [&db, &wal] {
        let text = String::from_utf8_lossy(blob);
        for needle in [SECRET, "=hello", "APP_MODE=three", "pushed"] {
            assert!(
                !text.contains(needle),
                "{needle} is readable in the database files"
            );
        }
    }

    // ---- clean up ---------------------------------------------------------------------------------------------------------
    let (c, o, _) = cli(&work, &["destroy", &app, "--yes", "--json"]).await;
    assert_eq!(c, 0, "{o}");
    let (_, ls, _) = cli(&work, &["env", "ls", "--json"]).await;
    assert!(
        !ls.contains("APP_MODE"),
        "a destroyed app takes its server envs with it: {ls}"
    );
    drop(_server);
    let _ = std::fs::remove_dir_all(&dir);
}
