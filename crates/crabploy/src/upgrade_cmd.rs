//! `crabploy upgrade` (this client replaces itself), `crabploy version`, and `crabploy server
//! version | upgrade | github-token` (ADR 0036). The server upgrade itself runs on the server
//! (`crabployd upgrade`); these commands ask for it through the API and follow it.

use std::time::{Duration, Instant};

use crabploy_release::{Source, Version};
use crabploy_types::{code, exit, ServerVersionResponse, UpgradeStatus};
use hyper::Method;

use crate::cfg::{self, Store};
use crate::cli::{Cli, ServerAction, TokenAction, UpgradeArgs};
use crate::http::{Api, ApiError};
use crate::output::{exit_code_for, Out};
use crate::{input, wait};

const GITHUB: &str = "Waiting for GitHub to say what the newest release is. Ctrl+C stops.";

/// The token for release downloads while the repository is private.
fn download_token() -> Option<String> {
    std::env::var("CRABPLOY_DOWNLOAD_TOKEN")
        .ok()
        .filter(|t| !t.trim().is_empty())
}

fn api_failure(out: &Out, e: ApiError) -> i32 {
    match e {
        ApiError::Unreachable(m) => out.fail(
            "unreachable",
            format!("cannot reach the server: {m}"),
            Some("Check the server URL (`crabploy profiles`) and your network."),
        ),
        ApiError::Server { error, .. } => {
            out.error(&error);
            exit_code_for(&error.code)
        }
        ApiError::Other(m) => out.fail(code::INTERNAL, m, None),
    }
}

fn target(cli: &Cli, out: &Out, store: &Store) -> Result<(cfg::Target, Api), i32> {
    match cfg::resolve(store, &cli.selection(None)) {
        Ok(t) => {
            let api = Api::new(&t.server, &t.token);
            Ok((t, api))
        }
        Err(e) => Err(out.unresolved(&e)),
    }
}

// ---------------------------------------------------------------------------------------------
// crabploy upgrade
// ---------------------------------------------------------------------------------------------

pub async fn self_upgrade(out: &Out, a: &UpgradeArgs) -> i32 {
    let this = Version::this_build();
    let src = Source::from_env(download_token());
    let lookup = crabploy_release::release(&src, a.version.as_deref());
    let release = match wait::during(GITHUB, lookup).await {
        Ok(r) => r,
        Err(e) => {
            return out.fail(
                "unreachable",
                e,
                Some("While the repository is private, set CRABPLOY_DOWNLOAD_TOKEN to a GitHub token that can read it."),
            )
        }
    };
    let Some(to) = release.version() else {
        return out.fail(
            code::INTERNAL,
            format!("release {} has no version number", release.tag_name),
            None,
        );
    };
    if a.check {
        let available = to > this;
        if out.json {
            out.json_value(&serde_json::json!({
                "ok": true, "version": this.to_string(), "latest": to.to_string(), "update_available": available,
            }));
        } else if available {
            println!("crabploy {to} is available (this is {this}): crabploy upgrade");
        } else {
            println!("crabploy {this} is up to date");
        }
        return exit::OK;
    }
    if to <= this && !a.force {
        if out.json {
            out.json_value(
                &serde_json::json!({"ok": true, "version": this.to_string(), "changed": false}),
            );
        } else {
            println!("crabploy {this} is up to date (the newest release is {to})");
        }
        return exit::OK;
    }
    let Some(target) = crabploy_release::this_target() else {
        return out.fail(
            "usage",
            "there is no release build for this CPU and system",
            None,
        );
    };
    let exe = match std::env::current_exe().and_then(|p| p.canonicalize()) {
        Ok(p) => p,
        Err(e) => {
            return out.fail(
                code::INTERNAL,
                format!("cannot tell where crabploy is installed: {e}"),
                None,
            )
        }
    };
    let work = std::env::temp_dir().join(format!("crabploy-upgrade-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    if let Err(e) = std::fs::create_dir_all(&work) {
        return out.fail(
            code::INTERNAL,
            format!("cannot create {}: {e}", work.display()),
            None,
        );
    }
    out.info(format!("-> downloading crabploy {to} for {target}"));
    let result = async {
        let new = wait::during_after(
            wait::QUIET,
            || wait::say("   (still downloading. Ctrl+C stops; nothing has changed yet.)"),
            crabploy_release::fetch_binary(&src, &release, "crabploy", target, &work),
        )
        .await?;
        let reported = std::process::Command::new(&new)
            .arg("--version")
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default();
        if Version::parse(&reported) != Some(to) {
            return Err(format!("the downloaded binary does not run here or is not {to} ({reported:?})"));
        }
        // a rename in the same folder: never half a binary
        let staged = exe.with_file_name(".crabploy.new");
        std::fs::copy(&new, &staged).map_err(|e| {
            format!(
                "cannot write to {}: {e}. If crabploy was installed by root, run: sudo crabploy upgrade",
                exe.parent().map(|p| p.display().to_string()).unwrap_or_default()
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755));
        }
        std::fs::rename(&staged, &exe).map_err(|e| {
            let _ = std::fs::remove_file(&staged);
            format!("cannot replace {}: {e}", exe.display())
        })
    }
    .await;
    let _ = std::fs::remove_dir_all(&work);
    match result {
        Ok(()) => {
            if out.json {
                out.json_value(&serde_json::json!({
                    "ok": true, "from": this.to_string(), "version": to.to_string(), "changed": true, "path": exe,
                }));
            } else {
                println!("upgraded crabploy {this} -> {to} ({})", exe.display());
            }
            exit::OK
        }
        Err(e) => out.fail(code::INTERNAL, e, Some("Nothing was changed.")),
    }
}

// ---------------------------------------------------------------------------------------------
// crabploy version
// ---------------------------------------------------------------------------------------------

/// What the server says about itself: the version endpoint, or only `/v1/health` on a server
/// from before it.
async fn server_version(api: &Api, refresh: bool) -> Result<ServerVersionResponse, ApiError> {
    let path = if refresh {
        "/v1/server/version?refresh=1"
    } else {
        "/v1/server/version"
    };
    match api
        .json::<ServerVersionResponse>(Method::GET, path, None::<&()>)
        .await
    {
        Err(ApiError::Server { status: 404, .. }) => {
            let h: crabploy_types::HealthResponse =
                api.json(Method::GET, "/v1/health", None::<&()>).await?;
            Ok(ServerVersionResponse {
                ok: true,
                version: h.version,
                ..Default::default()
            })
        }
        other => other,
    }
}

pub async fn version(cli: &Cli, out: &Out, store: &Store) -> i32 {
    let this = Version::this_build();
    let src = Source::from_env(download_token());
    let lookup = tokio::time::timeout(Duration::from_secs(10), crabploy_release::latest(&src));
    let latest = wait::during(GITHUB, lookup)
        .await
        .unwrap_or_else(|_| Err("GitHub did not answer within 10 s".into()));
    let client_latest = latest.as_ref().ok().and_then(|r| r.version());
    let server = match cfg::resolve(store, &cli.selection(None)) {
        Ok(t) => {
            let api = Api::new(&t.server, &t.token);
            Some((t.name, t.server, server_version(&api, false).await))
        }
        // logged in, but the token cannot be read: say so instead of "not logged in"
        Err(cfg::ResolveError::Keychain {
            profile,
            server,
            error,
        }) => Some((profile, server, Err(ApiError::Other(error.to_string())))),
        Err(_) => None,
    };
    let server_v = server
        .as_ref()
        .and_then(|(_, _, r)| r.as_ref().ok())
        .and_then(|r| Version::parse(&r.version));
    let warning = server_v.and_then(|s| crabploy_release::compatibility_warning(this, s));
    if out.json {
        let server_json = server.as_ref().map(|(name, url, r)| match r {
            Ok(v) => serde_json::json!({
                "profile": name, "url": url, "version": v.version, "latest": v.latest,
                "update_available": v.update_available, "checked_at": v.checked_at,
            }),
            Err(e) => serde_json::json!({"profile": name, "url": url, "error": e.to_string()}),
        });
        out.json_value(&serde_json::json!({
            "ok": true,
            "client": {
                "version": this.to_string(),
                "version_text": env!("CRABPLOY_VERSION"),
                "latest": client_latest.map(|v| v.to_string()),
                "update_available": client_latest.is_some_and(|l| l > this),
                "check_error": latest.as_ref().err(),
            },
            "server": server_json,
            "compatible": warning.is_none(),
            "warning": warning,
        }));
        return exit::OK;
    }
    let client_note = match (&latest, client_latest) {
        (_, Some(l)) if l > this => format!("{l} available: crabploy upgrade"),
        (_, Some(_)) => "up to date".into(),
        (Err(e), _) => format!("could not check for updates ({})", first_sentence(e)),
        (Ok(_), None) => String::new(),
    };
    println!(
        "client  crabploy {}  ·  {client_note}",
        env!("CRABPLOY_VERSION")
    );
    match &server {
        None => println!("server  (not logged in to one)"),
        Some((name, url, Ok(v))) => {
            let note = if v.update_available {
                format!(
                    "{} available: crabploy server upgrade",
                    v.latest.clone().unwrap_or_default()
                )
            } else if v.latest.is_some() {
                "up to date".into()
            } else if let Some(e) = &v.check_error {
                format!("could not check for updates ({})", first_sentence(e))
            } else {
                String::new()
            };
            println!(
                "server  crabployd {}  ·  {note}  ({name}, {url})",
                v.version
            );
        }
        Some((name, url, Err(e))) => println!("server  unknown: {e}  ({name}, {url})"),
    }
    if let Some(w) = warning {
        eprintln!("warning: {w}");
    }
    exit::OK
}

fn first_sentence(s: &str) -> String {
    s.split(". ")
        .next()
        .unwrap_or(s)
        .trim_end_matches('.')
        .to_owned()
}

// ---------------------------------------------------------------------------------------------
// crabploy server ...
// ---------------------------------------------------------------------------------------------

pub async fn server(cli: &Cli, out: &Out, store: &Store, action: &ServerAction) -> i32 {
    let (t, api) = match target(cli, out, store) {
        Ok(x) => x,
        Err(code) => return code,
    };
    match action {
        ServerAction::Version { check } => match server_version(&api, *check).await {
            Ok(v) => {
                if out.json {
                    out.json_value(&v);
                } else {
                    print_server_version(&t.name, &v);
                }
                exit::OK
            }
            Err(e) => api_failure(out, e),
        },
        ServerAction::Upgrade {
            version,
            force,
            no_wait,
            status,
        } => {
            if *status {
                return match api
                    .json::<UpgradeStatus>(Method::GET, "/v1/server/upgrade", None::<&()>)
                    .await
                {
                    Ok(s) => {
                        if out.json {
                            out.json_value(&s);
                        } else {
                            print_status(&s);
                        }
                        exit::OK
                    }
                    Err(e) => api_failure(out, e),
                };
            }
            let req = crabploy_types::UpgradeRequest {
                version: version.clone(),
                force: *force,
            };
            let accepted: crabploy_types::UpgradeAccepted = match api
                .json(Method::POST, "/v1/server/upgrade", Some(&req))
                .await
            {
                Ok(a) => a,
                Err(e) => return api_failure(out, e),
            };
            if out.json {
                out.json_value(&serde_json::json!({"event": "upgrade", "status": "requested", "from": accepted.from, "to": accepted.to, "id": accepted.id}));
            } else {
                println!(
                    "asked {} to upgrade {} -> {}",
                    t.name, accepted.from, accepted.to
                );
            }
            if *no_wait {
                return exit::OK;
            }
            follow(out, &api, &accepted.id).await
        }
        ServerAction::Usage => crate::clean_cmd::usage(out, &api, &t.name).await,
        ServerAction::Clean(a) => crate::clean_cmd::clean(cli.yes, out, &api, a).await,
        ServerAction::GithubToken { action } => match action {
            TokenAction::Set => {
                let token = if input::at_terminal() {
                    match input::hidden_line("GitHub token (it will not be shown): ") {
                        Ok(t) => t,
                        Err(e) => {
                            return out.fail("usage", format!("cannot read the token: {e}"), None)
                        }
                    }
                } else {
                    match input::piped("the GitHub token") {
                        Ok(t) => t,
                        Err(e) => {
                            return out.fail(
                                "usage",
                                format!("cannot read the token from standard input: {e}"),
                                None,
                            )
                        }
                    }
                };
                if token.trim().is_empty() {
                    return out.fail(
                        "usage",
                        "the token is empty, nothing was changed",
                        Some("`crabploy server github-token remove` removes the stored one."),
                    );
                }
                let body = crabploy_types::GithubTokenRequest {
                    token: token.trim().to_owned(),
                };
                match api
                    .json::<serde_json::Value>(Method::PUT, "/v1/server/github-token", Some(&body))
                    .await
                {
                    Ok(_) => {
                        if out.json {
                            out.json_value(&serde_json::json!({"ok": true, "github_token": true}));
                        } else {
                            println!(
                                "stored the GitHub token on {} (sealed; never shown again)",
                                t.name
                            );
                        }
                        exit::OK
                    }
                    Err(e) => api_failure(out, e),
                }
            }
            TokenAction::Remove => match api
                .json::<serde_json::Value>(Method::DELETE, "/v1/server/github-token", None::<&()>)
                .await
            {
                Ok(_) => {
                    if out.json {
                        out.json_value(&serde_json::json!({"ok": true, "github_token": false}));
                    } else {
                        println!("removed the GitHub token from {}", t.name);
                    }
                    exit::OK
                }
                Err(e) => api_failure(out, e),
            },
        },
    }
}

fn print_server_version(name: &str, v: &ServerVersionResponse) {
    println!(
        "{name}: crabployd {} (store schema {})",
        v.version, v.schema
    );
    match (&v.latest, v.update_available) {
        (Some(l), true) => println!("update available: {l}  ->  crabploy server upgrade"),
        (Some(l), false) => println!("up to date (the newest release is {l})"),
        (None, _) => println!(
            "newest release unknown{}",
            v.check_error
                .as_deref()
                .map(|e| format!(": {e}"))
                .unwrap_or_default()
        ),
    }
    if !v.github_token && v.check_error.is_some() {
        println!("while the repository is private the server needs a GitHub token: crabploy server github-token set");
    }
    if !v.upgrade_service {
        println!("the upgrade service is not installed yet: run `sudo crabployd upgrade` once on the server");
    }
    if let Some(u) = v
        .upgrade
        .as_ref()
        .filter(|u| u.state != UpgradeStatus::IDLE)
    {
        println!(
            "last upgrade: {} -> {}: {} ({})",
            u.from, u.to, u.state, u.message
        );
    }
}

fn print_status(s: &UpgradeStatus) {
    if s.state == UpgradeStatus::IDLE {
        println!("no upgrade has run on this server");
        return;
    }
    println!(
        "upgrade {} -> {}: {} (asked for by {})",
        s.from, s.to, s.state, s.by
    );
    for step in &s.steps {
        println!("  {step}");
    }
    if !s.message.is_empty() {
        println!("{}", s.message);
    }
}

/// Follow an upgrade until it has an outcome. The server restarts on the way, so a moment
/// without an answer is expected.
async fn follow(out: &Out, api: &Api, id: &str) -> i32 {
    let started = Instant::now();
    let mut shown = 0usize;
    let mut said_restarting = false;
    let mut last_news = Instant::now();
    loop {
        if started.elapsed() > Duration::from_secs(15 * 60) {
            return out.fail(
                code::INTERNAL,
                "the upgrade has not finished after 15 minutes",
                Some("See where it is: crabploy server upgrade --status (or on the server: journalctl -u crabployd-upgrade)"),
            );
        }
        match api
            .json::<UpgradeStatus>(Method::GET, "/v1/server/upgrade", None::<&()>)
            .await
        {
            Ok(s) if s.id == id => {
                for step in s.steps.iter().skip(shown) {
                    if out.json {
                        out.json_value(&serde_json::json!({"event": "upgrade", "status": "step", "message": step}));
                    } else {
                        println!("-> {step}");
                    }
                }
                if s.steps.len() > shown {
                    last_news = Instant::now();
                } else if last_news.elapsed() >= wait::QUIET {
                    wait::say("   (still upgrading. Ctrl+C stops watching; the upgrade goes on. See it with: crabploy server upgrade --status)");
                }
                shown = s.steps.len();
                if s.state == UpgradeStatus::REQUESTED
                    && started.elapsed() > Duration::from_secs(90)
                {
                    return out.fail(
                        code::STATE_CONFLICT,
                        "the server has not started the upgrade after 90 seconds",
                        Some("Is the upgrade service running? On the server: systemctl status crabployd-upgrade.path"),
                    );
                }
                if s.finished() {
                    return finish(out, &s);
                }
            }
            Ok(_) => {}
            Err(ApiError::Unreachable(_))
            | Err(ApiError::Server {
                status: 502..=504, ..
            }) => {
                if !said_restarting && !out.json {
                    println!("   (the server is restarting)");
                    said_restarting = true;
                }
            }
            Err(e) => return api_failure(out, e),
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

fn finish(out: &Out, s: &UpgradeStatus) -> i32 {
    let code_ = match s.state.as_str() {
        UpgradeStatus::SUCCEEDED | UpgradeStatus::UP_TO_DATE => exit::OK,
        // the new version was refused and the old one is serving, like a rejected deploy
        UpgradeStatus::ROLLED_BACK => exit::DEPLOY_REJECTED,
        _ => exit::UNEXPECTED,
    };
    if out.json {
        out.json_value(&serde_json::json!({
            "ok": code_ == exit::OK, "state": s.state, "from": s.from, "to": s.to, "message": s.message,
            "backup_dir": s.backup_dir,
        }));
    } else if code_ == exit::OK {
        println!("{}", s.message);
    } else {
        eprintln!("error: {}", s.message);
    }
    code_
}
