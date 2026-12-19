//! `crabploy git setup | repos | connect | status | disconnect`: push to deploy from GitHub
//! through the server's own GitHub App (ADR 0037).

use std::time::Duration;

use crabploy_types::{
    exit, GitConnectRequest, GitConnectResponse, GitStatusResponse, GithubInfo,
    GithubReposResponse, GithubSetupRequest, GithubSetupResponse,
};
use hyper::Method;

use crate::cli::{api_failure, GitAction};
use crate::http::Api;
use crate::output::Out;

pub async fn run(out: &Out, api: &Api, action: &GitAction) -> i32 {
    match action {
        GitAction::Setup {
            org,
            force,
            remove,
            no_browser,
        } => {
            if *remove {
                remove_setup(out, api).await
            } else {
                setup(out, api, org.clone(), *force, *no_browser).await
            }
        }
        GitAction::Repos => repos(out, api).await,
        GitAction::Connect {
            app,
            repo,
            branch,
            path,
            allow_forks,
        } => {
            let req = GitConnectRequest {
                repo: repo.clone(),
                branch: branch.clone(),
                path: path.clone(),
                allow_forks: *allow_forks,
            };
            connect(out, api, app, &req).await
        }
        GitAction::Status { app } => status(out, api, app.as_deref()).await,
        GitAction::Disconnect { app } => disconnect(out, api, app).await,
    }
}

async fn setup(out: &Out, api: &Api, org: Option<String>, force: bool, no_browser: bool) -> i32 {
    let r: GithubSetupResponse = match api
        .json(
            Method::POST,
            "/v1/github/setup",
            Some(&GithubSetupRequest { org, force }),
        )
        .await
    {
        Ok(r) => r,
        Err(e) => return api_failure(out, e),
    };
    if out.json {
        out.json_value(&r);
        return exit::OK;
    }
    let opened = !no_browser && crate::account::open_browser(&r.url);
    println!(
        "{} this link to register the server's GitHub App (it works for {} minutes):",
        if opened { "Opened" } else { "Open" },
        r.expires_in / 60
    );
    println!("  {}", r.url);
    println!();
    println!("1. Press Continue, then Create GitHub App on GitHub.");
    println!("2. GitHub asks where to install it: pick the repositories to deploy.");
    println!("3. Then link an app:  crabploy git connect <app> --repo owner/name");
    exit::OK
}

async fn remove_setup(out: &Out, api: &Api) -> i32 {
    let v: serde_json::Value = match api
        .json(Method::DELETE, "/v1/github/setup", None::<&()>)
        .await
    {
        Ok(v) => v,
        Err(e) => return api_failure(out, e),
    };
    if out.json {
        out.json_value(&v);
        return exit::OK;
    }
    println!("Deleted the GitHub App's credentials from the server. Pushes no longer deploy.");
    if let Some(u) = v["delete_on_github"].as_str().filter(|u| !u.is_empty()) {
        println!("Delete the app on GitHub too: {u}");
    }
    exit::OK
}

async fn repos(out: &Out, api: &Api) -> i32 {
    let r: GithubReposResponse = match api
        .json_within(
            Duration::from_secs(60),
            Method::GET,
            "/v1/github/repos",
            None::<&()>,
        )
        .await
    {
        Ok(r) => r,
        Err(e) => return api_failure(out, e),
    };
    if out.json {
        out.json_value(&r);
        return exit::OK;
    }
    if r.repos.is_empty() {
        println!("The GitHub App is not on any repository yet.");
    } else {
        let w = r
            .repos
            .iter()
            .map(|x| x.full_name.len())
            .max()
            .unwrap_or(4)
            .max(4);
        println!(
            "{:w$}  {:7}  {:14}  CONNECTED",
            "REPO", "PRIVATE", "DEFAULT BRANCH"
        );
        for x in &r.repos {
            println!(
                "{:w$}  {:7}  {:14}  {}",
                x.full_name,
                if x.private { "yes" } else { "no" },
                x.default_branch,
                if x.connected_apps.is_empty() {
                    "-".to_owned()
                } else {
                    x.connected_apps.join(", ")
                }
            );
        }
    }
    println!("\nAdd or remove repositories: {}", r.install_url);
    exit::OK
}

async fn connect(out: &Out, api: &Api, app: &str, req: &GitConnectRequest) -> i32 {
    if req.allow_forks && !out.json {
        eprintln!("warning: pull requests from forks will be built and run with this app's preview envs. Allow it only where you trust every contributor.");
    }
    // the server fetches the branch head and reads its crabploy.toml before it answers
    let r: GitConnectResponse = match api
        .json_within(
            Duration::from_secs(300),
            Method::PUT,
            &format!("/v1/apps/{app}/git"),
            Some(req),
        )
        .await
    {
        Ok(r) => r,
        Err(e) => return api_failure(out, e),
    };
    if out.json {
        out.json_value(&r);
        return exit::OK;
    }
    let c = &r.connection;
    println!(
        "Connected {} to {} @ {} (head {}{}).",
        c.app,
        c.repo,
        c.branch,
        &r.head[..7.min(r.head.len())],
        if c.path == "." {
            String::new()
        } else {
            format!(", crabploy.toml in {}", c.path)
        }
    );
    for s in &r.services {
        println!("  {s}");
    }
    println!(
        "Every push to {} deploys it; every pull request gets a preview (pr-<number>).{}",
        c.branch,
        if c.allow_forks {
            " Pull requests from forks too."
        } else {
            " Not pull requests from forks."
        }
    );
    if let Some(h) = &r.dns_hint {
        println!(
            "Previews get a generated address for now. {}\n  How: {}/previews#nice-preview-addresses",
            h.line(),
            crabploy_types::DOCS_URL
        );
    }
    println!("Nothing was deployed now: push a commit, or run `crabploy deploy` once.");
    exit::OK
}

/// The app is the argument, or the one in crabploy.toml here.
fn app_or_file(out: &Out, app: Option<&str>) -> Result<String, i32> {
    if let Some(a) = app {
        return Ok(a.to_owned());
    }
    crate::appfile::AppFile::load(std::path::Path::new("crabploy.toml"))
        .map(|f| f.name)
        .map_err(|m| {
            out.fail(
                "usage",
                m,
                Some("Name the app: `crabploy git status <app>`."),
            )
        })
}

async fn status(out: &Out, api: &Api, app: Option<&str>) -> i32 {
    let app = match app_or_file(out, app) {
        Ok(a) => a,
        Err(code) => return code,
    };
    let info: GithubInfo = match api.json(Method::GET, "/v1/github", None::<&()>).await {
        Ok(i) => i,
        Err(e) => return api_failure(out, e),
    };
    let r: GitStatusResponse = match api
        .json(Method::GET, &format!("/v1/apps/{app}/git"), None::<&()>)
        .await
    {
        Ok(r) => r,
        Err(e) => return api_failure(out, e),
    };
    if out.json {
        out.json_value(&serde_json::json!({"github": info, "app": app, "connection": r.connection, "deliveries": r.deliveries}));
        return exit::OK;
    }
    if !info.configured {
        println!("GitHub is not set up on this server. The Owner runs `crabploy git setup`.");
        return exit::OK;
    }
    println!("GitHub App: {} ({})", info.app_name, info.html_url);
    let Some(c) = r.connection else {
        println!("{app} is not connected. `crabploy git connect {app} --repo owner/name`");
        return exit::OK;
    };
    println!(
        "{} deploys from {} @ {}{}; previews of forks: {}",
        c.app,
        c.repo,
        c.branch,
        if c.path == "." {
            String::new()
        } else {
            format!(" (path {})", c.path)
        },
        if c.allow_forks { "on" } else { "off" }
    );
    println!("Connected by {} at {}", c.created_by, c.created_at);
    if r.deliveries.is_empty() {
        println!("\nNo webhook deliveries yet.");
    } else {
        println!("\nLast deliveries:");
        for d in &r.deliveries {
            println!("  {}  {:13}  {}", d.received_at, d.event, d.outcome);
        }
    }
    exit::OK
}

async fn disconnect(out: &Out, api: &Api, app: &str) -> i32 {
    let v: serde_json::Value = match api
        .json(Method::DELETE, &format!("/v1/apps/{app}/git"), None::<&()>)
        .await
    {
        Ok(v) => v,
        Err(e) => return api_failure(out, e),
    };
    if out.json {
        out.json_value(&v);
    } else {
        println!("Disconnected {app}: pushes no longer deploy it. It keeps running as it is.");
    }
    exit::OK
}
