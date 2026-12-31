//! Running GitHub work (ADR 0037): fetch the exact commit, plan it from the repository's own
//! crabploy.toml, build and swap it in through the usual engine, and report back on GitHub.
//!
//! The checkout is one folder per app (`<data>/git/<app>`), fetched shallowly by commit, so a
//! push only moves what changed. The installation token reaches git only through the
//! environment of the git process (an `http.extraHeader`): never the command line, the remote
//! URL or `.git/config`, and it is dropped when the job ends.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crabploy_appfile::appfile::{AppFile, Plan, SharedEnv};
use crabploy_types::{CommitInfo, DeployOk, EnvTarget};

use super::events::{Target, Work};
use super::{app_and_jwt, public_base};
use crate::accounts::PeerIp;
use crate::engine::{self, DeployInput, PullMode};
use crate::state::State;
use crate::store::{GitConnectionRow, StoreError};

const GIT_TIMEOUT: Duration = Duration::from_secs(600);

/// Run one git command in `dir`. With a token, git authenticates to HTTPS remotes with it.
async fn git(dir: &Path, args: &[&str], token: Option<&str>) -> Result<String, String> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ALLOW_PROTOCOL", "https:http:file")
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if let Some(t) = token {
        let basic = crabploy_types::b64::encode(format!("x-access-token:{t}").as_bytes());
        cmd.env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "http.extraHeader")
            .env(
                "GIT_CONFIG_VALUE_0",
                format!("Authorization: Basic {basic}"),
            );
    }
    let child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "git is not installed on the server (apt install git)".to_string()
        } else {
            format!("cannot run git: {e}")
        }
    })?;
    let out = tokio::time::timeout(GIT_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| "git took more than 10 minutes".to_string())?
        .map_err(|e| e.to_string())?;
    let redact = |s: String| match token {
        Some(t) if !t.is_empty() => s.replace(t, "***"),
        _ => s,
    };
    if out.status.success() {
        Ok(redact(
            String::from_utf8_lossy(&out.stdout).trim().to_owned(),
        ))
    } else {
        let err = redact(String::from_utf8_lossy(&out.stderr).into_owned());
        let last = err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("git failed")
            .trim()
            .to_owned();
        Err(last)
    }
}

/// The app's checkout, at `sha`. The caller holds the app's checkout lock.
async fn checkout(
    state: &State,
    row: &GitConnectionRow,
    token: &str,
    sha: &str,
) -> Result<PathBuf, String> {
    let dir = state.cfg.data_dir.join("git").join(&row.app);
    if !dir.join(".git").is_dir() {
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        git(&dir, &["init", "-q"], None).await?;
    }
    let url = format!(
        "{}/{}.git",
        state.cfg.github_url.trim_end_matches('/'),
        row.repo
    );
    git(
        &dir,
        &[
            "fetch",
            "--depth=1",
            "--no-tags",
            "--force",
            "--quiet",
            "--",
            &url,
            sha,
        ],
        Some(token),
    )
    .await
    .map_err(|e| {
        format!(
            "cannot fetch {} from {}: {e}",
            &sha[..7.min(sha.len())],
            row.repo
        )
    })?;
    git(
        &dir,
        &["checkout", "--quiet", "--force", "--detach", sha],
        None,
    )
    .await?;
    git(&dir, &["clean", "-ffdxq"], None).await?;
    let head = git(&dir, &["rev-parse", "HEAD"], None).await?;
    if head != sha {
        return Err(format!("the checkout is at {head}, not {sha}"));
    }
    Ok(dir)
}

/// The app's server envs for `target` (and its services' for a multi-service app): what
/// `${VAR}` in the repository's crabploy.toml is filled in from. There is no laptop shell and no
/// `.env` here: the server envs are the only source.
fn server_lookup(
    state: &State,
    app: &str,
    file: &AppFile,
    target: EnvTarget,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    // Server envs are keyed by the stable app id plus the service (ADR 0045); without an id in
    // the file the connected app's root id is the fallback (equal to its first name).
    let root = if !file.id.is_empty() {
        file.id.clone()
    } else {
        state
            .store
            .root_id_of(app)
            .map_err(|e| e.to_string())?
            .unwrap_or_else(|| app.to_owned())
    };
    let keys: Vec<String> = if file.services.is_empty() {
        vec![crabploy_types::app_row_id(&root, "", "")]
    } else {
        file.services
            .keys()
            .map(|k| crabploy_types::app_row_id(&root, k, ""))
            .collect()
    };
    let mut all = std::collections::BTreeMap::new();
    for key in keys {
        let snap = state
            .store
            .envs_for_deploy(&file.id, app, &key, target)
            .map_err(|e| match e {
                StoreError::NameTaken { name, app } => format!(
                    "{name} is another app on this server ({app}): give the service another name"
                ),
                e => format!("cannot read the server envs: {e}"),
            })?;
        all.extend(snap.build);
        all.extend(snap.runtime);
    }
    Ok(all)
}

/// A file or folder of the checkout that the plan reads must be in the checkout, links followed:
/// the repository says what to deploy, never which files of the server to read. A path that does
/// not exist is left to whoever reads it.
fn inside(root: &Path, path: &Path, shown: &str) -> Result<(), String> {
    let outside = || format!("{shown} is outside the repository");
    match path.canonicalize() {
        Ok(p) if p.starts_with(root) => Ok(()),
        Ok(_) => Err(outside()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(outside()),
    }
}

/// Plan the deploy of the checked-out commit.
fn plan_at(
    state: &State,
    row: &GitConnectionRow,
    dir: &Path,
    target: &Target,
    sha: &str,
) -> Result<Plan, String> {
    let base = if row.path == "." {
        dir.to_path_buf()
    } else {
        dir.join(&row.path)
    };
    let short = &sha[..7.min(sha.len())];
    let root = dir
        .canonicalize()
        .map_err(|e| format!("cannot read the checkout: {e}"))?;
    inside(&root, &base, &row.path)?;
    for name in ["crabploy.toml", "vars.toml", ".env.schema"] {
        inside(&root, &base.join(name), name)?;
    }
    let file_path = base.join("crabploy.toml");
    if !file_path.is_file() {
        return Err(format!(
            "{}@{short} has no crabploy.toml{}",
            row.repo,
            if row.path == "." {
                String::new()
            } else {
                format!(" in {}", row.path)
            }
        ));
    }
    let mut file = AppFile::load(&file_path).map_err(|m| format!("crabploy.toml: {m}"))?;
    for rel in file.env_names_from.iter().chain(
        file.services
            .values()
            .filter_map(|s| s.env_names_from.as_ref()),
    ) {
        inside(&root, &base.join(rel), &format!("env_names_from {rel:?}"))?;
    }
    let connected_id = state
        .store
        .root_id_of(&row.app)
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let same_id = !file.id.is_empty() && file.id == connected_id;
    if !file.id.is_empty() && !same_id {
        let owner = state
            .store
            .root_name_of(&file.id)
            .map_err(|e| e.to_string())?;
        if owner.is_some() || !connected_id.is_empty() {
            return Err(format!(
                "the id {:?} in the crabploy.toml of {} is another app's, not {}'s: remove it, or write the id this server gave {}",
                file.id, row.repo, row.app, row.app
            ));
        }
    }
    if !same_id && file.name != row.app {
        return Err(format!(
            "the crabploy.toml in {} names the app {:?}, but {} is the app connected to it: write name = \"{}\", or connect {:?} instead{}",
            row.repo,
            file.name,
            row.app,
            row.app,
            file.name,
            if file.id.is_empty() {
                String::new()
            } else {
                format!(" (its id is {:?})", file.id)
            }
        ));
    }
    // a preview is a copy: only a deploy of the app itself renames it
    if same_id && target.label().is_some() {
        file.name = row.app.clone();
    }
    let env_target = match target {
        Target::Production => EnvTarget::Production,
        Target::Preview { .. } => EnvTarget::Preview,
    };
    let values = server_lookup(state, &row.app, &file, env_target)?;
    let lookup = |n: &str| values.get(n).cloned();
    if let Some(label) = target.label() {
        file.name = crabploy_types::preview_name(&file.name, &label);
    }
    // the schema's required names travel with the deploy, so the dashboard can say which have
    // no server env (a push has only the server's values)
    let shared = SharedEnv {
        names: Vec::new(),
        required: std::fs::read_to_string(base.join(".env.schema"))
            .map(|t| crabploy_appfile::appfile::schema_required(&t))
            .unwrap_or_default(),
    };
    let plan = file
        .plan_with(&base, &lookup, &shared)
        .map_err(|m| format!("crabploy.toml: {m}"))?;
    for b in plan.services.iter().filter_map(|s| s.build.as_ref()) {
        inside(&root, &b.context, "the build context")?;
        inside(&root, &b.context.join(".dockerignore"), ".dockerignore")?;
        inside(&root, &b.context.join(&b.dockerfile), &b.dockerfile)?;
    }
    let plan = match target.label() {
        Some(label) => plan
            .into_preview(&label, 0)
            .map_err(|m| format!("crabploy.toml: {m}"))?,
        None => plan,
    };
    if !plan.missing.is_empty() {
        let names = plan.missing.join(", ");
        let flag = if matches!(target, Target::Preview { .. }) {
            " --target preview"
        } else {
            ""
        };
        return Err(format!(
            "these variables are not set on the server: {names}. Set them with `crabploy env set NAME=value{flag}` (a push has no .env or shell to read them from)"
        ));
    }
    if !plan.services.iter().any(|s| s.build.is_some()) {
        return Err(format!(
            "the crabploy.toml in {} has nothing to build (only `image`): a push cannot build it. Add `build`, or keep deploying the image from your CI with `crabploy deploy --tag`",
            row.repo
        ));
    }
    Ok(plan)
}

/// What `crabploy git connect` checks: the file at the branch head plans, names this app, and
/// builds something. One line per service.
pub async fn check(
    state: &Arc<State>,
    row: &GitConnectionRow,
    token: &str,
    head: &str,
) -> Result<(Vec<String>, Option<crabploy_types::DnsHint>), String> {
    let lock = state.github.checkout_lock(&row.app);
    let _held = lock.lock().await;
    let dir = checkout(state, row, token, head).await?;
    let plan = plan_at(state, row, &dir, &Target::Production, head)?;
    let domain = plan
        .services
        .iter()
        .find_map(|s| s.spec.public_host())
        .unwrap_or_default();
    let hint = crate::wildcard_dns::connect_hint(&domain, state.cfg.public_ip).await;
    let lines = plan
        .services
        .iter()
        .map(|s| match &s.build {
            Some(b) => format!("{}: build {} on the server", s.key, b.dockerfile),
            None => format!(
                "{}: pull {}",
                s.key,
                crabploy_appfile::appfile::image_ref(
                    &s.spec.image,
                    if s.tag.is_empty() { "latest" } else { &s.tag }
                )
            ),
        })
        .collect();
    Ok((lines, hint))
}

/// Run one piece of GitHub work to the end, reporting on GitHub. Never panics the worker.
pub async fn run(state: &Arc<State>, work: Work) {
    match work {
        Work::Deploy {
            conn,
            target,
            commit,
        } => {
            let row = match state.store.git_connection(&conn.app) {
                Ok(Some(r)) => r,
                // disconnected meanwhile: nothing to do
                _ => return,
            };
            deploy(state, &row, &target, &commit).await;
        }
        Work::RemovePreview { conn, pr, .. } => {
            remove_preview(state, &conn.repo, &conn.app, pr).await
        }
    }
}

fn status_context(target: &Target) -> &'static str {
    match target {
        Target::Production => "crabploy/production",
        Target::Preview { .. } => "crabploy/preview",
    }
}

async fn deploy(state: &Arc<State>, row: &GitConnectionRow, target: &Target, commit: &CommitInfo) {
    let ip = PeerIp(None);
    let token = match token_for(state, row.installation_id).await {
        Ok(t) => t,
        Err(m) => {
            crate::accounts::record(
                state,
                None,
                &ip,
                "deploy",
                &row.app,
                "failed",
                &format!("GitHub {}: {m}", commit.short_sha()),
            );
            return;
        }
    };
    let gh = &state.github.gh;
    let ctx = status_context(target);
    let _ = gh
        .set_status(
            &token,
            &row.repo,
            &commit.sha,
            "pending",
            "Building and deploying",
            "",
            ctx,
        )
        .await;
    if let Target::Preview { pr } = target {
        comment(
            state,
            &token,
            row,
            *pr,
            &format!("⏳ Building `{}`…", commit.short_sha()),
        )
        .await;
    }
    match deploy_commit(state, row, target, commit, &token).await {
        Ok(oks) => {
            let url = oks.iter().find_map(|o| o.url.clone()).unwrap_or_default();
            // "Live" only once the link opens without a certificate warning: a new host (every
            // new preview) gets its certificate a few seconds after it starts serving.
            let host = oks
                .iter()
                .find(|o| o.url.is_some())
                .and_then(|o| url_host(o.url.as_deref()?))
                .unwrap_or_default();
            let mut secured = true;
            if state.cfg.tls && !host.is_empty() && !state.certs.has(&host) {
                let _ = gh
                    .set_status(
                        &token,
                        &row.repo,
                        &commit.sha,
                        "pending",
                        "Securing the address",
                        "",
                        ctx,
                    )
                    .await;
                if let Target::Preview { pr } = target {
                    comment(
                        state,
                        &token,
                        row,
                        *pr,
                        &format!(
                            "🔒 Securing the address… (`{}` is deployed)",
                            commit.short_sha()
                        ),
                    )
                    .await;
                }
                secured =
                    wait_for_cert(&state.certs, &host, CERT_WAIT, Duration::from_secs(2)).await;
            }
            let _ = gh
                .set_status(
                    &token,
                    &row.repo,
                    &commit.sha,
                    "success",
                    &if url.is_empty() {
                        "Live".to_owned()
                    } else if !secured {
                        "Live; its HTTPS certificate is not ready yet".to_owned()
                    } else {
                        format!("Live at {url}")
                    },
                    &url,
                    ctx,
                )
                .await;
            if let Target::Preview { pr } = target {
                let line = if url.is_empty() {
                    "✅ Live (no public address)".to_owned()
                } else if !secured {
                    format!(
                        "⚠️ Deployed at {url}, but its HTTPS certificate is not ready after {} minutes, so the link shows a certificate warning for now. Crabploy keeps trying by itself; the server log says why (often DNS or port 80 not reaching the server).",
                        CERT_WAIT.as_secs() / 60
                    )
                } else {
                    format!("✅ Live at {url}")
                };
                let hint = oks
                    .iter()
                    .find_map(|o| o.dns_hint.as_ref())
                    .map(preview_dns_line)
                    .unwrap_or_default();
                // who can open it (ADR 0043)
                let line = if url.is_empty() {
                    line
                } else if state.router.gate().is_some_and(|g| g.enabled()) {
                    format!("{line}\n\n🔒 Sign-in required: only people signed in to this Crabploy server can open it.")
                } else {
                    format!("{line}\n\nPublic: anyone with the link can open it.")
                };
                comment(
                    state,
                    &token,
                    row,
                    *pr,
                    &format!("{line}\n\nBuilt from `{}`.{hint}", commit.short_sha()),
                )
                .await;
            }
        }
        Err(reason) => {
            let _ = gh
                .set_status(&token, &row.repo, &commit.sha, "failure", &reason, "", ctx)
                .await;
            if let Target::Preview { pr } = target {
                comment(
                    state,
                    &token,
                    row,
                    *pr,
                    &format!(
                        "❌ `{}` did not deploy: {reason}\n\nWhatever was live before keeps serving.",
                        commit.short_sha()
                    ),
                )
                .await;
            }
            crate::accounts::record(
                state,
                None,
                &ip,
                "deploy",
                &row.app,
                "failed",
                &format!("GitHub {}: {reason}", commit.short_sha()),
            );
        }
    }
}

/// How long a deploy waits for a new host's certificate before it reports anyway.
const CERT_WAIT: Duration = Duration::from_secs(180);

/// The host of an address: `https://pr-3.myapp.example.com:8443/` -> `pr-3.myapp.example.com`.
fn url_host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let host = rest.split(['/', ':']).next()?;
    (!host.is_empty()).then(|| host.to_owned())
}

/// Wait until the certificate store holds a certificate for `host`, at most `limit`. True when
/// it does.
pub(crate) async fn wait_for_cert(
    certs: &crabploy_proxy::tls::CertStore,
    host: &str,
    limit: Duration,
    every: Duration,
) -> bool {
    let until = tokio::time::Instant::now() + limit;
    loop {
        if certs.has(host) {
            return true;
        }
        if tokio::time::Instant::now() >= until {
            return false;
        }
        tokio::time::sleep(every).await;
    }
}

/// The pull request comment's one line about DNS, for a preview on a generated address
/// (ADR 0041). Starts with the blank line that separates it.
fn preview_dns_line(h: &crabploy_types::DnsHint) -> String {
    format!(
        "\n\nWant `{}`? Keep your `{}` record and add a second one next to it: `{}` {} `{}` (DNS only, not proxied). [How]({}/previews#nice-preview-addresses)",
        h.host,
        h.keep(),
        h.record,
        h.kind,
        h.value,
        crabploy_types::DOCS_URL
    )
}

async fn token_for(state: &State, installation: u64) -> Result<String, String> {
    let (_, jwt) = app_and_jwt(state).map_err(|e| e.message)?;
    state.github.gh.installation_token(&jwt, installation).await
}

/// The pull request's one Crabploy comment, created or updated.
async fn comment(state: &State, token: &str, row: &GitConnectionRow, pr: u64, status: &str) {
    let body = format!(
        "<!-- crabploy:{app} -->\n**Crabploy preview** of `{app}` (pr-{pr})\n\n{status}\n\n<sub>Updated on each push; removed when the pull request closes, or 7 days after the last push. Server: {base}</sub>",
        app = row.app,
        base = public_base(state),
    );
    let existing = state
        .store
        .github_pr_comment(&row.repo, pr, &row.app)
        .ok()
        .flatten();
    if let Ok(id) = state
        .github
        .gh
        .upsert_comment(token, &row.repo, pr, existing, &body)
        .await
    {
        if existing != Some(id) {
            let _ = state
                .store
                .github_pr_comment_set(&row.repo, pr, &row.app, id);
        }
    }
}

/// Fetch, plan, pack and deploy every service of the commit. The checkout lock is held only
/// while the files are read and packed; the builds and swaps run after.
async fn deploy_commit(
    state: &Arc<State>,
    row: &GitConnectionRow,
    target: &Target,
    commit: &CommitInfo,
    token: &str,
) -> Result<Vec<DeployOk>, String> {
    let (plan, contexts) = {
        let lock = state.github.checkout_lock(&row.app);
        let _held = lock.lock().await;
        let dir = checkout(state, row, token, &commit.sha).await?;
        let plan = plan_at(state, row, &dir, target, &commit.sha)?;
        // whoever can push is not an Admin of this server (ADR 0048)
        for svc in &plan.services {
            if engine::enters_host_network(state, &svc.spec) {
                return Err(format!(
                    "{} asks for `network = \"host\"`, which an Admin turns on: deploy it once with `crabploy deploy`. After that a push is enough",
                    svc.spec.name
                ));
            }
        }
        // pack every build now, so the next push may move the checkout while these build
        let mut contexts = Vec::new();
        for svc in &plan.services {
            contexts.push(match &svc.build {
                Some(b) => Some(stage_context(
                    state,
                    &svc.spec.name,
                    &b.context,
                    &b.dockerfile,
                )?),
                None => None,
            });
        }
        (plan, contexts)
    };
    let mut oks = Vec::new();
    for (svc, context) in plan.services.iter().zip(contexts) {
        let merged =
            engine::merge_envs(state, &svc.spec, svc.env.clone()).map_err(|e| e.message)?;
        let tag = if svc.tag.is_empty() {
            "latest".to_owned()
        } else {
            svc.tag.clone()
        };
        let build = match (&svc.build, context) {
            (Some(b), Some(id)) => Some(crabploy_types::BuildRequest {
                context: id,
                args: b.args.clone(),
                no_cache: false,
                image: None,
            }),
            _ => None,
        };
        let builds = build.is_some();
        let input = DeployInput {
            image_ref: engine::image_ref(&svc.spec.image, &tag),
            spec: svc.spec.clone(),
            env: merged.env,
            sent_env: merged.sent_env,
            runtime_rev: merged.runtime_rev,
            build_rev: merged.build_rev,
            server_build_env: merged.server_build_env,
            registry: None,
            pull: PullMode::Always,
            build,
            cancel: None,
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let result = engine::run_deploy(state, input, &tx).await;
        drop(tx);
        let _ = drain.await;
        if let Some(label) = target.label() {
            // every deploy of a preview, failed or not, moves its expiry (as `crabploy deploy`)
            let _ = label;
            let at = state.now() + crabploy_types::PREVIEW_DEFAULT_TTL_SECS as i64;
            if state
                .store
                .set_preview_expiry(&svc.spec.name, at)
                .unwrap_or(false)
            {
                state.preview_wake.notify_one();
            }
        }
        if builds {
            crate::accounts::record(
                state,
                None,
                &PeerIp(None),
                "build",
                &svc.spec.name,
                if result.is_ok() { "ok" } else { "failed" },
                &format!(
                    "built on the server from GitHub {}@{}",
                    row.repo,
                    commit.short_sha()
                ),
            );
        }
        match result {
            Ok(ok) => {
                let _ = state
                    .store
                    .set_deploy_by(&ok.deploy_id, &format!("{} (GitHub)", commit.author));
                let _ = state.store.set_deploy_commit(&ok.deploy_id, commit);
                oks.push(ok);
            }
            Err(e) => {
                let mut why = e.message;
                if plan.grouped {
                    why = format!("service {}: {why}", svc.key);
                }
                return Err(why);
            }
        }
    }
    Ok(oks)
}

/// Pack a build context from the checkout and leave it where an uploaded one would be.
fn stage_context(state: &State, app: &str, dir: &Path, dockerfile: &str) -> Result<String, String> {
    let packed = crabploy_appfile::context::pack(dir, dockerfile)?;
    let max = state.cfg.build_max_context_mb * 1024 * 1024;
    if packed.bytes > max {
        return Err(format!(
            "the build context is {} MB, over the server's limit of {} MB: add large files to .dockerignore",
            packed.bytes.div_ceil(1024 * 1024),
            state.cfg.build_max_context_mb
        ));
    }
    let id = crate::util::random_hex(16);
    let dest = crate::build::context_file(state, app, &id);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::copy(&packed.path, &dest)
        .map_err(|e| format!("cannot stage the build context: {e}"))?;
    Ok(id)
}

/// The pull request closed: remove its preview (every service of it) and say so on GitHub.
async fn remove_preview(state: &Arc<State>, repo: &str, app: &str, pr: u64) {
    let label = format!("pr-{pr}");
    let name = crabploy_types::preview_name(app, &label);
    let mut rows: Vec<_> = state
        .store
        .list_apps()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r.spec.preview == label && (r.spec.name == name || r.spec.group == name))
        .collect();
    // apps before their databases, as `destroy` does
    rows.sort_by_key(|r| r.kind == "database");
    let mut removed = 0;
    for r in &rows {
        let Some(_guard) = state.try_lock_app(&r.spec.name) else {
            crate::accounts::record(
                state,
                None,
                &PeerIp(None),
                "destroy",
                &r.spec.name,
                "failed",
                "busy; it expires on its own",
            );
            continue;
        };
        if crate::previews::destroy_app(state, r).await.is_ok() {
            removed += 1;
        }
    }
    if removed == 0 {
        return;
    }
    let row = match state.store.git_connection(app) {
        Ok(Some(r)) => r,
        _ => return,
    };
    debug_assert_eq!(row.repo.to_lowercase(), repo.to_lowercase());
    if let Ok(token) = token_for(state, row.installation_id).await {
        comment(
            state,
            &token,
            &row,
            pr,
            "🧹 Removed: the pull request was closed.",
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_of_an_address() {
        assert_eq!(
            url_host("https://pr-3.myapp.example.com").as_deref(),
            Some("pr-3.myapp.example.com")
        );
        assert_eq!(
            url_host("https://pr-3.myapp.example.com:8443/x").as_deref(),
            Some("pr-3.myapp.example.com")
        );
        assert_eq!(url_host("not a url"), None);
    }

    #[tokio::test]
    async fn waiting_for_a_certificate_gives_up_at_the_limit() {
        let certs = crabploy_proxy::tls::CertStore::new();
        let started = std::time::Instant::now();
        let got = wait_for_cert(
            &certs,
            "pr-3.myapp.example.com",
            Duration::from_millis(120),
            Duration::from_millis(20),
        )
        .await;
        assert!(!got);
        assert!(started.elapsed() >= Duration::from_millis(120));
    }
}
