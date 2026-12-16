//! Commands (spec 1.2). Every command returns an exit code (spec 1.3); nothing here panics on
//! bad input.

use std::io::IsTerminal;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use crabploy_types::{
    code, exit, AppStatus, DeployRequest, DeploysResponse, ErrorBody, ErrorResponse, RegistryAuth,
    RollbackRequest, StatusResponse, StreamLine,
};
use hyper::Method;
use serde::Serialize;

use crate::appfile::{collect_env, AppFile, SpecError};
use crate::cfg::{self, Config, Context, ResolveError, Store};
use crate::http::{Api, ApiError};
use crate::output::{exit_code_for, Out};

#[derive(Parser)]
#[command(
    name = "crabploy",
    version = env!("CRABPLOY_VERSION"),
    about = "Deploy apps to your own server. Built for people and for agents."
)]
pub struct Cli {
    /// Which saved server to use (default: the current one).
    #[arg(short = 'c', long, global = true, env = "CRABPLOY_CONTEXT")]
    pub context: Option<String>,
    /// Machine-readable output: one JSON value per line, nothing else on stdout.
    #[arg(long, global = true)]
    pub json: bool,
    /// Never ask for confirmation.
    #[arg(long, short = 'y', global = true)]
    pub yes: bool,
    /// Accepted for compatibility; Crabploy does not print colors yet.
    #[arg(long, global = true)]
    pub no_color: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Save a server and its key, and check that they work.
    Login(LoginArgs),
    /// List or switch saved servers.
    Context {
        #[command(subcommand)]
        action: ContextAction,
    },
    /// Ship the app described by crabploy.toml: pull, health check, zero-downtime swap.
    Deploy(DeployArgs),
    /// Show what runs on the server.
    Status {
        /// Only this app.
        app: Option<String>,
    },
    /// Go back to the previous (or a chosen) version through the same health-checked swap.
    Rollback {
        app: String,
        /// A deploy id to go back to.
        #[arg(long)]
        to: Option<String>,
    },
    /// Show an app's logs.
    Logs {
        app: String,
        #[arg(long, short = 'f')]
        follow: bool,
        #[arg(long, default_value_t = 100)]
        lines: usize,
    },
    /// Remove an app and its containers. Protected apps refuse without --force-protected.
    Destroy {
        app: String,
        #[arg(long)]
        force_protected: bool,
    },
}

#[derive(Args)]
pub struct LoginArgs {
    /// The server, e.g. https://deploy.example.com
    pub url: String,
    /// Name to save it under (default: the host name).
    #[arg(long)]
    pub name: Option<String>,
    /// The key the server printed when it was installed.
    #[arg(long, env = "CRABPLOY_TOKEN", hide_env_values = true)]
    pub token: Option<String>,
}

#[derive(Subcommand)]
pub enum ContextAction {
    Ls,
    Use { name: String },
}

#[derive(Args)]
pub struct DeployArgs {
    /// Image tag to deploy.
    #[arg(long, default_value = "latest")]
    pub tag: String,
    /// The app definition file.
    #[arg(long, short = 'f', default_value = "crabploy.toml")]
    pub file: PathBuf,
    /// Check the file and the environment, print what would be sent (variable names only, never
    /// values), and send nothing.
    #[arg(long)]
    pub dry_run: bool,
}

/// Parse `args` (including the program name) and run. Returns the process exit code.
pub async fn run(args: Vec<String>) -> i32 {
    let cli = match Cli::try_parse_from(&args) {
        Ok(c) => c,
        Err(e) => {
            // --help and --version are not errors.
            let code = if e.use_stderr() {
                exit::USAGE
            } else {
                exit::OK
            };
            let _ = e.print();
            return code;
        }
    };
    let out = Out { json: cli.json };
    let store = match Store::from_env() {
        Ok(s) => s,
        Err(m) => return out.fail("usage", m, None),
    };
    match &cli.command {
        Command::Login(a) => login(&cli, &out, &store, a).await,
        Command::Context { action } => context(&out, &store, action),
        _ => with_api(&cli, &out, &store).await,
    }
}

async fn with_api(cli: &Cli, out: &Out, store: &Store) -> i32 {
    let env_server = std::env::var("CRABPLOY_SERVER").ok();
    let env_token = std::env::var("CRABPLOY_TOKEN").ok();
    // `deploy` may name a context in crabploy.toml; the --context flag wins over it.
    let mut context = cli.context.clone();
    let mut app_file: Option<AppFile> = None;
    if let Command::Deploy(a) = &cli.command {
        match AppFile::load(&a.file) {
            Ok(f) => {
                if context.is_none() {
                    context = f.server.clone();
                }
                app_file = Some(f);
            }
            Err(m) => return out.fail("usage", m, None),
        }
    }
    // `deploy --dry-run` only reads files and the environment: no server needed.
    if let (Command::Deploy(a), Some(file)) = (&cli.command, app_file.clone()) {
        if a.dry_run {
            let api = Api::new("http://127.0.0.1:0", "");
            return deploy(out, &api, a, file).await;
        }
    }
    let target = match cfg::resolve(
        store,
        context.as_deref(),
        env_server.as_deref(),
        env_token.as_deref(),
    ) {
        Ok(t) => t,
        Err(ResolveError::Other(m)) => return out.fail("usage", m, None),
        Err(e) => return out.fail(code::UNAUTHORIZED, e.to_string(), None),
    };
    let api = Api::new(&target.server, &target.token);

    match &cli.command {
        Command::Deploy(a) => deploy(out, &api, a, app_file.expect("loaded above")).await,
        Command::Status { app } => status(out, &api, &target.name, app.as_deref()).await,
        Command::Rollback { app, to } => rollback(out, &api, app, to.clone()).await,
        Command::Logs { app, follow, lines } => logs(out, &api, app, *follow, *lines).await,
        Command::Destroy {
            app,
            force_protected,
        } => destroy(cli, out, &api, app, *force_protected).await,
        Command::Login(_) | Command::Context { .. } => unreachable!("handled before"),
    }
}

/// Print an API error and return its exit code.
fn api_failure(out: &Out, e: ApiError) -> i32 {
    match e {
        ApiError::Unreachable(m) => out.fail(
            "unreachable",
            format!("cannot reach the server: {m}"),
            Some("Check the server URL (`crabploy context ls`) and your network."),
        ),
        ApiError::Server { error, .. } => {
            out.error(&error);
            exit_code_for(&error.code)
        }
        ApiError::Other(m) => out.fail(code::INTERNAL, m, None),
    }
}

async fn login(cli: &Cli, out: &Out, store: &Store, a: &LoginArgs) -> i32 {
    let Some(token) = a.token.clone().filter(|t| !t.is_empty()) else {
        return out.fail(
            "usage",
            "a key is needed: pass --token <key> (or set CRABPLOY_TOKEN)",
            Some("The server installer printed the key. Interactive login with a password arrives with accounts."),
        );
    };
    let server = match cfg::normalize_server(&a.url) {
        Ok(s) => s,
        Err(m) => return out.fail("usage", m, None),
    };
    // Check the key before saving anything.
    let api = Api::new(&server, &token);
    if let Err(e) = api
        .json::<StatusResponse>(Method::GET, "/v1/status", None::<&()>)
        .await
    {
        return api_failure(out, e);
    }
    let name = a
        .name
        .clone()
        .unwrap_or_else(|| cfg::default_context_name(&server));
    let mut config: Config = match store.load() {
        Ok(c) => c,
        Err(m) => return out.fail("usage", m, None),
    };
    config.contexts.insert(
        name.clone(),
        Context {
            server: server.clone(),
        },
    );
    if config.current.is_none() || cli.context.is_none() {
        config.current = Some(name.clone());
    }
    if let Err(m) = store
        .save(&config)
        .and_then(|_| store.set_token(&name, &token))
    {
        return out.fail(code::INTERNAL, m, None);
    }
    if out.json {
        out.json_value(&serde_json::json!({"ok": true, "context": name, "server": server}));
    } else {
        println!("Logged in. Saved {server} as {name:?} and made it the current server.");
    }
    exit::OK
}

fn context(out: &Out, store: &Store, action: &ContextAction) -> i32 {
    let mut config = match store.load() {
        Ok(c) => c,
        Err(m) => return out.fail("usage", m, None),
    };
    match action {
        ContextAction::Ls => {
            if out.json {
                let list: Vec<_> = config
                    .contexts
                    .iter()
                    .map(|(n, c)| serde_json::json!({"name": n, "server": c.server, "current": config.current.as_deref() == Some(n)}))
                    .collect();
                out.json_value(&serde_json::json!({"current": config.current, "contexts": list}));
            } else if config.contexts.is_empty() {
                println!("No servers yet. Run `crabploy login <server-url> --token <key>`.");
            } else {
                for (n, c) in &config.contexts {
                    let mark = if config.current.as_deref() == Some(n) {
                        "*"
                    } else {
                        " "
                    };
                    println!("{mark} {n}  {}", c.server);
                }
            }
            exit::OK
        }
        ContextAction::Use { name } => {
            if !config.contexts.contains_key(name) {
                return out.fail(
                    "usage",
                    format!("no context named {name:?}. `crabploy context ls` lists them"),
                    None,
                );
            }
            config.current = Some(name.clone());
            if let Err(m) = store.save(&config) {
                return out.fail(code::INTERNAL, m, None);
            }
            if out.json {
                out.json_value(&serde_json::json!({"ok": true, "current": name}));
            } else {
                println!("Now using {name}.");
            }
            exit::OK
        }
    }
}

/// Run a streaming job (deploy or rollback) and turn its last line into an exit code.
async fn stream_job(out: &Out, api: &Api, path: &str, body: &impl Serialize) -> i32 {
    let mut result: Option<StreamLine> = None;
    let r = api
        .stream_lines(Method::POST, path, Some(body), |line| {
            if line.trim().is_empty() {
                return;
            }
            if out.json {
                println!("{line}"); // pass the daemon's lines through unchanged
            }
            match serde_json::from_str::<StreamLine>(line) {
                Ok(StreamLine::Event(e)) => out.progress(&e),
                Ok(done) => result = Some(done),
                Err(_) => {}
            }
        })
        .await;
    match (r, result) {
        (Err(e), _) => api_failure(out, e),
        (Ok(()), Some(StreamLine::Ok(ok))) => {
            match &ok.url {
                Some(url) => out.info(format!(
                    "done: {} is live at {url} (deploy {})",
                    ok.app, ok.deploy_id
                )),
                None => out.info(format!(
                    "done: {} is running (internal, deploy {})",
                    ok.app, ok.deploy_id
                )),
            }
            exit::OK
        }
        (Ok(()), Some(StreamLine::Err(ErrorResponse { error, .. }))) => {
            if !out.json {
                out.error(&error);
            }
            exit_code_for(&error.code)
        }
        _ => {
            let e = ErrorBody::new(
                "unreachable",
                "the connection ended before the server said whether the deploy finished",
            )
            .hint("Run `crabploy status` to see what is live; the deploy continues on the server.");
            out.error(&e);
            exit::UNREACHABLE
        }
    }
}

async fn deploy(out: &Out, api: &Api, a: &DeployArgs, file: AppFile) -> i32 {
    let base = a
        .file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let lookup = |n: &str| std::env::var(n).ok();
    let env = match collect_env(&file, &base, &lookup) {
        Ok(e) => e,
        Err(m) => return out.fail("usage", m, None),
    };
    let spec = match file.spec(&lookup) {
        Ok(s) => s,
        Err(SpecError::Syntax(m)) => {
            return out.fail("usage", format!("{}: {m}", a.file.display()), None)
        }
        Err(SpecError::Missing(names)) => {
            let mut all = env.missing_required.clone();
            for n in names {
                if !all.contains(&n) {
                    all.push(n);
                }
            }
            return out.fail(
                "usage",
                format!(
                    "these variables are needed by {} but not set: {}",
                    a.file.display(),
                    all.join(", ")
                ),
                Some(
                    "Run the deploy through your env tool, e.g. `varlock run -- crabploy deploy`.",
                ),
            );
        }
    };
    if !env.missing_required.is_empty() {
        return out.fail(
            "usage",
            format!(
                "these variables are needed by {} but not set: {}",
                a.file.display(),
                env.missing_required.join(", ")
            ),
            Some("Run the deploy through your env tool, e.g. `varlock run -- crabploy deploy`."),
        );
    }
    if !env.missing_optional.is_empty() && !out.json {
        eprintln!(
            "note: not set, so not sent: {}",
            env.missing_optional.join(", ")
        );
    }
    let registry = match (
        std::env::var("CRABPLOY_REGISTRY_USER"),
        std::env::var("CRABPLOY_REGISTRY_PASSWORD"),
    ) {
        (Ok(username), Ok(password)) if !username.is_empty() => {
            Some(RegistryAuth { username, password })
        }
        _ => None,
    };
    if a.dry_run {
        let names: Vec<&String> = env.values.keys().collect();
        out.json_value(&serde_json::json!({
            "ok": true,
            "dry_run": true,
            "app": spec,
            "tag": a.tag,
            "env_names": names,
            "env_not_set": env.missing_optional,
            "registry_auth": registry.is_some(),
        }));
        return exit::OK;
    }
    let req = DeployRequest {
        app: spec,
        tag: a.tag.clone(),
        env: env.values,
        registry,
    };
    stream_job(out, api, &format!("/v1/apps/{}/deploys", file.name), &req).await
}

async fn rollback(out: &Out, api: &Api, app: &str, to: Option<String>) -> i32 {
    let req = RollbackRequest { to, registry: None };
    stream_job(out, api, &format!("/v1/apps/{app}/rollback"), &req).await
}

#[derive(Serialize)]
struct StatusOut {
    server: String,
    apps: Vec<AppStatus>,
}

async fn status(out: &Out, api: &Api, server_name: &str, only: Option<&str>) -> i32 {
    let mut st: StatusResponse = match api.json(Method::GET, "/v1/status", None::<&()>).await {
        Ok(s) => s,
        Err(e) => return api_failure(out, e),
    };
    if let Some(name) = only {
        st.apps.retain(|a| a.name == name);
        if st.apps.is_empty() {
            return out.fail(
                code::NOT_FOUND,
                format!("no app named {name}"),
                Some("`crabploy status` lists the apps on this server."),
            );
        }
    }
    if out.json {
        out.json_value(&StatusOut {
            server: server_name.to_owned(),
            apps: st.apps,
        });
        return exit::OK;
    }
    if st.apps.is_empty() {
        println!("Nothing is deployed on {server_name} yet.");
    }
    for a in &st.apps {
        let health = serde_json::to_value(a.health)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        println!(
            "{}  {}  {}  {}{}",
            a.name,
            health,
            a.domain,
            a.image,
            if a.protected { "  (protected)" } else { "" }
        );
    }
    exit::OK
}

async fn logs(out: &Out, api: &Api, app: &str, follow: bool, lines: usize) -> i32 {
    let path = format!(
        "/v1/apps/{app}/logs?lines={lines}{}",
        if follow { "&follow=true" } else { "" }
    );
    let r = api
        .stream_lines(Method::GET, &path, None::<&()>, |l| println!("{l}"))
        .await;
    match r {
        Ok(()) => exit::OK,
        Err(e) => api_failure(out, e),
    }
}

async fn destroy(cli: &Cli, out: &Out, api: &Api, app: &str, force_protected: bool) -> i32 {
    if !cli.yes {
        if !std::io::stdin().is_terminal() {
            return out.fail(
                "usage",
                format!("refusing to destroy {app} without --yes in a non-interactive session"),
                Some("Add --yes if you are sure."),
            );
        }
        eprint!("Destroy {app} and its containers? Type the app name to confirm: ");
        let mut answer = String::new();
        if std::io::stdin().read_line(&mut answer).is_err() || answer.trim() != app {
            return out.fail("usage", "not confirmed, nothing was destroyed", None);
        }
    }
    let path = format!(
        "/v1/apps/{app}{}",
        if force_protected {
            "?force_protected=1"
        } else {
            ""
        }
    );
    match api
        .json::<serde_json::Value>(Method::DELETE, &path, None::<&()>)
        .await
    {
        Ok(v) => {
            if out.json {
                out.json_value(&v);
            } else {
                println!("Destroyed {app}.");
            }
            exit::OK
        }
        Err(e) => api_failure(out, e),
    }
}

// Keep the history type referenced so the shared crate stays the single source of truth.
#[allow(dead_code)]
type _History = DeploysResponse;
