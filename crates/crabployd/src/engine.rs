//! The deploy engine (spec 1.9): pull, start the new version next to the old one, wait until it
//! is healthy, move traffic in one atomic step, drain the old version, then remove it.
//! Anything that goes wrong before the switch leaves the old version serving, untouched.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use crabploy_proxy::health::probe_mode;
use crabploy_types::{
    app_network_name, code, parse_volume, volume_name, AppSpec, DeployOk, ErrorBody, Event,
    PortSpec, Proto, RegistryAuth, RouteClaim, Strategy, StreamLine,
};
use tokio::sync::mpsc::UnboundedSender;

use crate::docker::{
    ContainerEvent, ContainerSpec, DockerError, HOST_NETWORK, LABEL_APP, LABEL_APP_ID,
    LABEL_DEPLOY, LABEL_GROUP, LABEL_KIND, LABEL_SERVER,
};
use crate::state::State;
use crate::store::{AppRow, DeployRow, StoreError};
use crate::util::new_deploy_id;

/// Progress lines go here. A dropped receiver (the client left) never stops a deploy.
pub type Events = UnboundedSender<StreamLine>;

fn emit(tx: &Events, e: Event) {
    let _ = tx.send(StreamLine::Event(e));
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PullMode {
    /// A normal deploy always pulls, so a moved tag like `latest` is picked up.
    Always,
    /// A rollback reuses the image if it is still on the machine.
    IfMissing,
}

pub struct DeployInput {
    pub spec: AppSpec,
    /// Full image reference with tag.
    pub image_ref: String,
    /// What the container runs with: server envs and what the deployer sent, the deployer's
    /// values winning (see [`merge_envs`]).
    pub env: BTreeMap<String, String>,
    /// Only what the deployer sent. A restart starts from it.
    pub sent_env: BTreeMap<String, String>,
    /// The revisions of the app's server envs this deploy was made with.
    pub runtime_rev: i64,
    pub build_rev: i64,
    /// The server envs of the build scope: build arguments under the ones the deployer sent.
    pub server_build_env: BTreeMap<String, String>,
    pub registry: Option<RegistryAuth>,
    pub pull: PullMode,
    /// Build the image on the server instead of pulling it (ADR 0028). `None` for a rollback,
    /// which reuses the image a former build left behind.
    pub build: Option<crabploy_types::BuildRequest>,
    /// Flips to true when the client leaves. Only a build in progress listens: a deploy past
    /// its build finishes whether or not anyone is watching.
    pub cancel: Option<tokio::sync::watch::Receiver<bool>>,
}

fn docker_err(e: DockerError) -> ErrorBody {
    match e {
        DockerError::Unavailable(m) => ErrorBody::new(
            code::DOCKER_UNAVAILABLE,
            format!("cannot reach Docker: {m}"),
        )
        .hint("Check that Docker is running on the server (`systemctl status docker`)."),
        other => ErrorBody::new(code::INTERNAL, other.to_string()),
    }
}

fn store_err(e: StoreError) -> ErrorBody {
    match e {
        StoreError::DomainTaken { domain, app } => ErrorBody::new(
            code::BAD_REQUEST,
            format!("domain {domain} is already used by app {app}"),
        ),
        StoreError::NameTaken { name, app } => ErrorBody::new(
            code::BAD_REQUEST,
            format!("app name {name} is already used by {app}"),
        )
        .hint("Pick another name for the app, or remove the app that has it."),
        other => ErrorBody::new(code::INTERNAL, other.to_string()),
    }
}

/// The environment of a new deploy, from the server envs and what the deployer sent. A value the
/// deployer sent wins over a server env of the same name, for this deploy only: the server env
/// stays as it is. Returns the environment to run with (the server's runtime envs under the
/// deployer's values), the deployer's part alone, the build-scope envs, and the revisions that
/// were read.
pub struct MergedEnv {
    pub env: BTreeMap<String, String>,
    pub sent_env: BTreeMap<String, String>,
    pub server_build_env: BTreeMap<String, String>,
    pub runtime_rev: i64,
    pub build_rev: i64,
}

pub fn merge_envs(
    state: &State,
    spec: &AppSpec,
    sent: BTreeMap<String, String>,
) -> Result<MergedEnv, ErrorBody> {
    let root = crabploy_types::root_name(spec);
    let mut known = spec.clone();
    if known.id.is_empty() {
        known.id = state
            .store
            .root_id_of(&root)
            .map_err(store_err)?
            .unwrap_or_default();
    }
    let source = crabploy_types::env_source_name(&known);
    // production deploys see the production and all-target values, preview deployments the
    // preview and all-target ones; the target's own value wins over `all`
    let snap = state
        .store
        .envs_for_deploy(
            &known.id,
            &root,
            &source,
            crabploy_types::EnvTarget::of_spec(spec),
        )
        .map_err(store_err)?;
    let mut env = snap.runtime;
    for (k, v) in &sent {
        env.insert(k.clone(), v.clone());
    }
    Ok(MergedEnv {
        env,
        sent_env: sent,
        server_build_env: snap.build,
        runtime_rev: snap.runtime_rev,
        build_rev: snap.build_rev,
    })
}

/// Pick a preview's hosts (ADR 0041): its own where DNS points here, a generated one elsewhere.
/// Needs the server's `public_ip`; without it the preview keeps its own hosts, as before.
async fn preview_hosts(state: &State, spec: &mut AppSpec) {
    spec.wanted_host.clear();
    if spec.preview.is_empty() {
        return;
    }
    let Some(ip) = state
        .cfg
        .public_ip
        .and_then(|ip| crate::wildcard_dns::check_public_ip(ip).ok())
    else {
        return;
    };
    let mut here = std::collections::BTreeSet::new();
    for c in spec.claims() {
        if !crate::wildcard_dns::is_generated(&c.host)
            && !here.contains(&c.host)
            && crate::wildcard_dns::points_to(&c.host, ip).await
        {
            here.insert(c.host);
        }
    }
    crate::wildcard_dns::choose_preview_hosts(spec, ip, |h| here.contains(h));
}

pub fn image_ref(image: &str, tag: &str) -> String {
    if let Some(digest) = tag.strip_prefix('@') {
        return format!("{image}@{digest}");
    }
    format!("{image}:{tag}")
}

/// Withdraw the routes an app used to claim that its new definition no longer does (for
/// example an `auto` domain after a rename): only ones no other app claims, and only after the
/// new version is live.
fn drop_old_claims(state: &Arc<State>, spec: &AppSpec, old: &[RouteClaim]) {
    let now = spec.claims();
    let others = state.store.list_apps().unwrap_or_default();
    for c in old {
        if now
            .iter()
            .any(|n| n.host.eq_ignore_ascii_case(&c.host) && n.prefix == c.prefix)
        {
            continue;
        }
        let claimed = others.iter().any(|a| {
            a.spec.name != spec.name
                && a.spec
                    .claims()
                    .iter()
                    .any(|t| t.host.eq_ignore_ascii_case(&c.host) && t.prefix == c.prefix)
        });
        if claimed {
            continue;
        }
        state.router.unset_route(&c.host, &c.prefix);
        if !state.router.is_known_host(&c.host) {
            state.certs.remove(&c.host);
        }
    }
}

/// Run a deploy. On success the new version is live; on any error the old one still serves.
/// A real app's failed build or health check opens an alert, and its next good deploy closes it
/// (ADR 0042).
pub async fn run_deploy(
    state: &Arc<State>,
    input: DeployInput,
    tx: &Events,
) -> Result<DeployOk, ErrorBody> {
    let app = input.spec.name.clone();
    let preview = !input.spec.preview.is_empty();
    let result = run_deploy_inner(state, input, tx).await;
    match &result {
        Ok(_) => crate::alerts::deploy_result(state, &app, preview, None),
        Err(e) if code::is_deploy_rejection(&e.code) => {
            crate::alerts::deploy_result(state, &app, preview, Some(&e.message))
        }
        Err(_) => {}
    }
    result
}

async fn run_deploy_inner(
    state: &Arc<State>,
    mut input: DeployInput,
    tx: &Events,
) -> Result<DeployOk, ErrorBody> {
    if input.spec.domain == crabploy_types::AUTO_DOMAIN {
        input.spec.domain = state.generated_domain(&input.spec.name).map_err(|m| {
            ErrorBody::new(code::BAD_REQUEST, m).hint(
                "A generated domain needs the server's public IP; see `public_ip` in server.toml.",
            )
        })?;
    }
    // Route hosts can ask for the generated domain too.
    if input
        .spec
        .routes
        .iter()
        .any(|r| r.host == crabploy_types::AUTO_DOMAIN)
    {
        let generated = state.generated_domain(&input.spec.name).map_err(|m| {
            ErrorBody::new(code::BAD_REQUEST, m).hint(
                "A generated domain needs the server's public IP; see `public_ip` in server.toml.",
            )
        })?;
        for r in &mut input.spec.routes {
            if r.host == crabploy_types::AUTO_DOMAIN {
                r.host = generated.clone();
            }
        }
    }
    // A preview whose own host has no DNS record yet runs on a generated address, so its link
    // works from the first push; the hint says which record moves it (ADR 0041).
    preview_hosts(state, &mut input.spec).await;
    let id = new_deploy_id();
    // A build names its own image after the deploy, so every build is kept apart.
    if input.build.is_some() {
        input.image_ref = crabploy_types::build_image_ref(&input.spec.name, &id);
    }
    let spec = &input.spec;
    spec.validate()
        .map_err(|m| ErrorBody::new(code::BAD_REQUEST, m))?;
    if spec.build.is_some() != input.build.is_some() && input.pull == PullMode::Always {
        return Err(ErrorBody::new(
            code::BAD_REQUEST,
            if spec.build.is_some() {
                "this app builds on the server, but no build context came with the deploy"
            } else {
                "a build context came with an app that has no `build`"
            },
        ));
    }
    if spec.claims().iter().any(|c| c.host == state.cfg.host) {
        return Err(ErrorBody::new(
            code::BAD_REQUEST,
            "this domain is reserved for the Crabploy API",
        ));
    }
    let _guard = state.try_lock_app(&spec.name).ok_or_else(|| {
        ErrorBody::new(
            code::CONFLICT,
            format!("another deploy of {} is already running", spec.name),
        )
        .hint("Wait for it to finish, then deploy again.")
    })?;
    // the clean-up never runs under a deploy (ADR 0047)
    let _no_clean = match state.clean_gate.try_read() {
        Ok(g) => g,
        Err(_) => {
            emit(
                tx,
                Event::new("wait", "started").message("a clean-up is finishing"),
            );
            state.clean_gate.read().await
        }
    };
    state.docker.ping().await.map_err(docker_err)?;

    // A database that has not changed is left alone: restarting it on every deploy of the app
    // next to it would be downtime for nothing.
    if let Some(ok) = unchanged_database(state, &input).await {
        emit(
            tx,
            Event::new("unchanged", "skipped")
                .message(format!("{} has not changed and is running", spec.name)),
        );
        return Ok(ok);
    }

    // Raw ports: find out now, before anything is stopped, whether another app or container
    // already holds a host port this service wants.
    check_host_ports(state, spec).await?;

    let outcome = state
        .store
        .upsert_app_identified(&mut input.spec)
        .map_err(store_err)?;
    let spec = &input.spec;
    state
        .docker
        .ensure_network(&app_network_name(spec))
        .await
        .map_err(docker_err)?;
    state
        .store
        .create_deploy_with(
            &id,
            spec,
            &input.image_ref,
            &input.env,
            &input.sent_env,
            input.runtime_rev,
            input.build_rev,
        )
        .map_err(store_err)?;

    let mut container: Option<String> = None;
    let mut parked: Option<String> = None;
    match attempt(state, &input, &id, tx, &mut container, &mut parked).await {
        Ok(mut ok) => {
            ok.app_id = input.spec.id.clone();
            drop_old_claims(state, &input.spec, &outcome.old_claims);
            crate::preview_gate::sync(state);
            if input.spec.build.is_some() {
                crate::build::prune(state, &input.spec.name).await;
            }
            Ok(ok)
        }
        Err(mut err) => {
            // Nothing was switched: take the new container away and record why.
            if let Some(c) = &container {
                let _ = state.docker.remove(c).await;
            }
            // A service with ports stopped its old version first and kept it: start it again.
            if let Some(old) = parked.take() {
                emit(
                    tx,
                    Event::new("restore", "started").message("starting the previous version again"),
                );
                match restart_parked(state, &spec.name, &old).await {
                    Ok(()) => {
                        emit(tx, Event::new("restore", "ok"));
                        err.message
                            .push_str(" The previous version is running again.");
                    }
                    Err(why) => {
                        emit(tx, Event::new("restore", "failed").message(&why));
                        err.message.push_str(&format!(
                            " The previous version could not be started again ({why}), so the app is down."
                        ));
                    }
                }
            }
            let _ = state.store.mark_failed(&id, &err.message);
            let _ = state.store.set_last_logs(&id, &err.last_logs);
            Err(err)
        }
    }
}

/// Start the version that was stopped to make room for a failed deploy, and put its routes back.
async fn restart_parked(state: &Arc<State>, app: &str, container: &str) -> Result<(), String> {
    state
        .docker
        .start(container)
        .await
        .map_err(|e| e.to_string())?;
    let mut row = state
        .store
        .get_app(app)
        .ok()
        .flatten()
        .ok_or_else(|| "the app record is gone".to_owned())?;
    // The record already holds the failed deploy's definition; the old container runs the one
    // of the live deploy.
    if let Some(live) = row
        .live_deploy
        .as_ref()
        .and_then(|id| state.store.get_deploy(id).ok().flatten())
    {
        row.spec = live.spec;
    }
    let mut notes = Vec::new();
    restore_one(state, &row, &mut notes).await;
    Ok(())
}

/// Before a service with ports deploys: no host port it wants may be taken by Crabploy's own
/// listeners, another app's ports, or any other running container. The error says who holds it.
/// Nothing has been stopped yet, so a refusal leaves the running version alone.
async fn check_host_ports(state: &Arc<State>, spec: &AppSpec) -> Result<(), ErrorBody> {
    let mine = spec.host_ports();
    if mine.is_empty() {
        return Ok(());
    }
    let refuse = |what: String| {
        ErrorBody::new(code::START_FAILED, what).hint(
            "Pick another host port in `publish`, or stop the app that holds it. The previous version is still serving.",
        )
    };
    // Crabploy's own listeners.
    for (what, addr) in [
        ("HTTP proxy", state.cfg.http_listen),
        ("HTTPS proxy", state.cfg.https_listen),
        ("API", state.cfg.api_listen),
    ] {
        let own = PortSpec {
            ip: None,
            host: addr.port(),
            container: addr.port(),
            count: 1,
            proto: Proto::Tcp,
        };
        if let Some(p) = mine.iter().find(|p| p.overlaps(&own)) {
            return Err(refuse(format!(
                "host port {}/tcp (entry {p}) is Crabploy's {what}",
                addr.port()
            )));
        }
    }
    // Other apps on this server.
    for app in state.store.list_apps().map_err(store_err)? {
        if app.spec.name == spec.name || app.live_deploy.is_none() {
            continue;
        }
        for theirs in app.spec.host_ports() {
            if let Some(p) = mine.iter().find(|p| p.overlaps(&theirs)) {
                return Err(refuse(format!(
                    "host port {} (your entry {p}) is already used by the app {} (entry {theirs})",
                    p.host.max(theirs.host),
                    app.spec.name
                )));
            }
        }
    }
    // Anything else Docker is running (not this app's own older version).
    let mut own_ids: Vec<String> = Vec::new();
    let row_id = if spec.id.is_empty() {
        spec.name.clone()
    } else {
        crabploy_types::app_row_id(&spec.id, &spec.service, &spec.preview)
    };
    if let Ok(Some(row)) = state.store.get_app_by_id(&row_id) {
        for (label, value) in [
            (LABEL_APP_ID, row.id.as_str()),
            (LABEL_APP, row.storage_key.as_str()),
        ] {
            if let Ok(list) = state.docker.list_by_label(label, Some(value)).await {
                for c in list {
                    if !own_ids.contains(&c.id) {
                        own_ids.push(c.id);
                    }
                }
            }
        }
    }
    for (id, name, theirs) in state.docker.published_ports().await.map_err(docker_err)? {
        if own_ids.contains(&id) {
            continue;
        }
        if let Some(p) = mine.iter().find(|p| p.overlaps(&theirs)) {
            return Err(refuse(format!(
                "host port {}/{} (your entry {p}) is already in use by the container {name}",
                theirs.host,
                theirs.proto.as_str()
            )));
        }
    }
    // On the server's network a taken port is no Docker error but an app that fails to start, so
    // look at the ports themselves: SSH, a database installed by hand, anything. Not when the
    // running version is on that network too: it may be the one that holds the port, listed in
    // its `publish` or not. Then the look after it stopped has to do.
    if spec.network.is_some() {
        let live = live_spec(state, spec);
        if live.as_ref().is_none_or(|l| l.network.is_none()) {
            let old = live.map(|l| l.host_ports()).unwrap_or_default();
            if let Some(taken) = crate::hostports::first_taken(mine, old).await {
                return Err(refuse(format!(
                    "port {taken} is already in use on this server"
                )));
            }
        }
    }
    Ok(())
}

/// The definition of the version of this app that is live now, if any.
fn live_spec(state: &State, spec: &AppSpec) -> Option<AppSpec> {
    let by_id = (!spec.id.is_empty())
        .then(|| crabploy_types::app_row_id(&spec.id, &spec.service, &spec.preview))
        .and_then(|id| state.store.get_app_by_id(&id).ok().flatten());
    let row = by_id.or_else(|| state.store.get_app(&spec.name).ok().flatten())?;
    let live = state.store.get_deploy(row.live_deploy.as_ref()?).ok()??;
    Some(live.spec)
}

/// Would deploying `spec` put an app on the server's network that is not there now? That takes
/// `Action::HostNetwork`; later deploys of an app that is there do not (ADR 0048).
pub fn enters_host_network(state: &State, spec: &AppSpec) -> bool {
    spec.network.is_some() && live_spec(state, spec).is_none_or(|live| live.network.is_none())
}

/// For `kind = "database"`: the live deploy already has this exact image, definition and
/// environment and its container runs. Returns the answer to give instead of redeploying.
async fn unchanged_database(state: &Arc<State>, input: &DeployInput) -> Option<DeployOk> {
    let spec = &input.spec;
    if spec.kind != "database" {
        return None;
    }
    let app = state.store.get_app(&spec.name).ok().flatten()?;
    let live = state.store.get_deploy(app.live_deploy.as_ref()?).ok()??;
    let container = live.container.as_ref()?;
    let running = state
        .docker
        .inspect(container, &app_network_name(spec))
        .await
        .ok()
        .flatten()
        .is_some_and(|i| i.running && !i.restarting);
    (running && live.spec == *spec && live.image == input.image_ref && live.env == input.env).then(
        || DeployOk {
            ok: true,
            app: spec.name.clone(),
            app_id: app.spec.id.clone(),
            deploy_id: live.id.clone(),
            image: live.image.clone(),
            url: None,
            previous: None,
            ports: spec.ports.clone(),
            network: spec.network,
            dns_hint: crate::wildcard_dns::dns_hint(spec, state.cfg.public_ip),
        },
    )
}

async fn attempt(
    state: &Arc<State>,
    input: &DeployInput,
    id: &str,
    tx: &Events,
    container: &mut Option<String>,
    parked: &mut Option<String>,
) -> Result<DeployOk, ErrorBody> {
    let spec = &input.spec;

    // 1. get the image: build it on the server, or pull it
    if let Some(req) = &input.build {
        let dockerfile = spec
            .build
            .as_ref()
            .map(|b| b.dockerfile.clone())
            .unwrap_or_else(crabploy_types::default_dockerfile);
        let (_keep_open, cancel) = match &input.cancel {
            Some(rx) => (None, rx.clone()),
            None => {
                let (t, r) = tokio::sync::watch::channel(false);
                (Some(t), r)
            }
        };
        // server envs of the build scope are build arguments too; what the deployer put in
        // `build_args` wins for this build
        let mut merged = req.clone();
        for (k, v) in &input.server_build_env {
            merged.args.entry(k.clone()).or_insert_with(|| v.clone());
        }
        let job = crate::build::BuildJob {
            app: &spec.name,
            deploy_id: id,
            dockerfile: &dockerfile,
            request: &merged,
        };
        match &req.image {
            // built on the deployer's machine or in CI: load it instead of building
            Some(uploaded) => crate::build::load(state, &job, uploaded, tx, cancel).await?,
            None => crate::build::run(state, &job, tx, cancel).await?,
        }
    } else {
        let built_here = input
            .image_ref
            .starts_with(&format!("{}/", crabploy_types::BUILD_IMAGE_REPO));
        let need_pull = match input.pull {
            PullMode::Always => true,
            PullMode::IfMissing => !state
                .docker
                .image_exists(&input.image_ref)
                .await
                .unwrap_or(false),
        };
        if need_pull && built_here {
            return Err(ErrorBody::new(
                code::PULL_FAILED,
                format!("the image {} is no longer on this server", input.image_ref),
            )
            .hint("Crabploy keeps the last few builds of an app and removes older ones. Deploy again to build it anew. The current version is still serving."));
        }
        if need_pull {
            emit(tx, Event::new("pull", "started").message(&input.image_ref));
            match state
                .docker
                .pull(&input.image_ref, input.registry.as_ref())
                .await
            {
                Ok(()) => emit(tx, Event::new("pull", "ok")),
                Err(e @ DockerError::Unavailable(_)) => return Err(docker_err(e)),
                Err(other) => {
                    let detail = other.to_string();
                    // An image that only exists on this machine (made here by hand, or left by
                    // another tool) is in no registry, so the pull is refused. Use that copy.
                    if local_only_image(&input.image_ref, &detail)
                        && state
                            .docker
                            .image_exists(&input.image_ref)
                            .await
                            .unwrap_or(false)
                    {
                        emit(
                            tx,
                            Event::new("pull", "skipped").message(
                                "the image is in no registry: using the copy already on this server",
                            ),
                        );
                    } else {
                        let (message, hint) =
                            pull_failure(&input.image_ref, &detail, input.registry.is_some());
                        return Err(ErrorBody::new(code::PULL_FAILED, message).hint(hint));
                    }
                }
            }
        } else {
            emit(
                tx,
                Event::new("pull", "skipped").message("image already on the server"),
            );
        }
    }

    // 2a. recreate: an app that owns a volume cannot run two copies, so the old one goes first
    if spec.strategy == Strategy::Recreate {
        if let Some(old) = state
            .store
            .get_app(&spec.name)
            .ok()
            .flatten()
            .and_then(|a| a.live_deploy)
            .and_then(|d| state.store.get_deploy(&d).ok().flatten())
            .and_then(|d| d.container)
        {
            for c in spec.claims() {
                state.router.unset_route(&c.host, &c.prefix);
            }
            emit(
                tx,
                Event::new("stop", "started")
                    .message("strategy recreate: the old version stops first"),
            );
            let _ = state.docker.stop(&old, 30).await;
            if !spec.holds_host_ports() {
                let _ = state.docker.remove(&old).await;
            } else {
                // Keep it, stopped: if the new version cannot start or never gets healthy, this
                // is the one that is started again (ADR 0027).
                *parked = Some(old);
            }
            emit(tx, Event::new("stop", "ok"));
        }
    }
    if spec.network.is_some() {
        if let Some(taken) = crate::hostports::first_taken(spec.host_ports(), vec![]).await {
            return Err(ErrorBody::new(
                code::START_FAILED,
                format!("port {taken} is already in use on this server."),
            )
            .hint("Stop what uses it, or give the app another port."));
        }
    }

    // 2. start the new version (next to the old one, unless the strategy is recreate)
    let row = state
        .store
        .get_app(&spec.name)
        .map_err(store_err)?
        .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, format!("no app named {}", spec.name)))?;
    let binds: Vec<String> = spec
        .volumes
        .iter()
        .filter_map(|v| parse_volume(v).ok())
        .map(|(name, path, ro)| {
            format!(
                "{}:{}{}",
                volume_name(&row.storage_key, &name),
                path,
                if ro { ":ro" } else { "" }
            )
        })
        .collect();
    let mut labels = BTreeMap::new();
    labels.insert(LABEL_APP.to_owned(), spec.name.clone());
    labels.insert(LABEL_APP_ID.to_owned(), row.id.clone());
    labels.insert(LABEL_DEPLOY.to_owned(), id.to_owned());
    labels.insert(LABEL_KIND.to_owned(), "app".to_owned());
    if !state.cfg.server_id.is_empty() {
        labels.insert(LABEL_SERVER.to_owned(), state.cfg.server_id.clone());
    }
    if !spec.group.is_empty() {
        labels.insert(LABEL_GROUP.to_owned(), spec.group.clone());
    }
    let network = match spec.network {
        Some(crabploy_types::Network::Host) => HOST_NETWORK.to_owned(),
        None => app_network_name(spec),
    };
    let mut aliases = vec![spec.name.clone()];
    if !spec.service.is_empty() && spec.service != spec.name {
        aliases.push(spec.service.clone());
    }
    let cname = format!("{}-{}", spec.name, id);
    let cid = state
        .docker
        .create(&ContainerSpec {
            name: cname.clone(),
            image: input.image_ref.clone(),
            env: input.env.clone(),
            labels,
            port: spec.port,
            cmd: spec.command.clone(),
            entrypoint: spec.entrypoint.clone(),
            user: spec.user.clone(),
            binds,
            aliases,
            network: network.clone(),
            ports: spec.host_ports(),
        })
        .await
        .map_err(|e| match e {
            DockerError::Unavailable(_) => docker_err(e),
            other => ErrorBody::new(
                code::START_FAILED,
                format!("could not create the container: {other}"),
            ),
        })?;
    *container = Some(cid.clone());
    if !spec.files.is_empty() {
        state
            .docker
            .put_files(&cid, &spec.files)
            .await
            .map_err(|e| match e {
                DockerError::Unavailable(_) => docker_err(e),
                other => ErrorBody::new(
                    code::START_FAILED,
                    format!("could not place the app's files in the container: {other}"),
                ),
            })?;
    }
    state.docker.start(&cid).await.map_err(|e| match e {
        DockerError::Unavailable(_) => docker_err(e),
        other => ErrorBody::new(
            code::START_FAILED,
            format!("could not start the container: {other}"),
        ),
    })?;
    emit(tx, Event::new("start", "ok"));

    // 3. wait until it answers the health check (2 consecutive 2xx), or give up
    let health_secs = health_deadline(state, spec);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(health_secs);
    let interval = Duration::from_millis(state.cfg.health_interval_ms);
    let mut ok_in_a_row = 0u32;
    // `health = "running"` has nothing to ask the service: it passes when the container has
    // stayed up for about three seconds (a service that only speaks UDP, ADR 0027).
    let running_for = Duration::from_secs(3);
    let mut up_since: Option<tokio::time::Instant> = None;
    let mut attempts = 0u32;
    let mut last_reason = String::from("no answer yet");
    let addr: SocketAddr = loop {
        let info = state
            .docker
            .inspect(&cid, &network)
            .await
            .map_err(docker_err)?;
        let Some(info) = info else {
            return Err(unhealthy(
                state,
                &cid,
                "the container disappeared while starting",
                spec,
            )
            .await);
        };
        // The restart policy would bring a crashing app back again and again; for a new deploy
        // a single crash is already a rejection, so we do not wait for the deadline.
        if !info.running || info.restarting || info.restart_count > 0 {
            let why = format!(
                "the container exited with code {} before it was healthy",
                info.exit_code
            );
            return Err(unhealthy(state, &cid, &why, spec).await);
        }
        if let Some(ip) = &info.ip {
            attempts += 1;
            let addr: SocketAddr = format!("{ip}:{}", spec.port).parse().map_err(|_| {
                ErrorBody::new(code::INTERNAL, format!("bad container address {ip}"))
            })?;
            let probed = if spec.health == "running" {
                let since = *up_since.get_or_insert_with(tokio::time::Instant::now);
                if since.elapsed() >= running_for {
                    Ok(())
                } else {
                    Err("still starting".to_owned())
                }
            } else {
                probe_mode(addr, &spec.health, Duration::from_secs(5)).await
            };
            match probed {
                Ok(()) => {
                    ok_in_a_row += 1;
                    if ok_in_a_row >= 2 {
                        break addr;
                    }
                }
                Err(e) => {
                    ok_in_a_row = 0;
                    last_reason = e;
                }
            }
            emit(tx, Event::new("health", "waiting").attempt(attempts));
        }
        if tokio::time::Instant::now() >= deadline {
            let why = format!(
                "the new version never became healthy ({}) within {}s (last: {last_reason})",
                if spec.health == "tcp" {
                    "tcp connect".to_string()
                } else if spec.health == "running" {
                    "staying up".to_string()
                } else {
                    format!("2xx on {}", spec.health)
                },
                health_secs
            );
            return Err(unhealthy(state, &cid, &why, spec).await);
        }
        tokio::time::sleep(interval).await;
    };
    emit(tx, Event::new("health", "ok"));
    state
        .store
        .set_deploy_container(id, &cname, &addr.to_string())
        .map_err(store_err)?;

    // 4. the switch: traffic moves in one atomic step, then we record it, then the old drains.
    // One atomic step per host: the route of this service changes, the host's other routes
    // (other services behind the same domain) keep serving. `addr` is the container's IP; a
    // route that names another port uses it.
    let mut old_targets = Vec::new();
    // a preview's hosts need a sign-in from its very first request (ADR 0043)
    crate::preview_gate::protect(state, spec);
    for c in spec.claims() {
        let route_addr = SocketAddr::new(addr.ip(), c.port);
        let route = crabploy_proxy::router::RouteSpec {
            prefix: c.prefix.clone(),
            strip_prefix: c.strip_prefix,
            addr: route_addr,
        };
        match state.router.set_route(&c.host, &route) {
            Ok(old) => old_targets.extend(old),
            Err(m) => return Err(ErrorBody::new(code::BAD_REQUEST, m)),
        }
    }
    emit(tx, Event::new("swap", "ok"));
    let previous = state.store.mark_live(id).map_err(store_err)?;
    let old_container = previous
        .as_ref()
        .and_then(|p| state.store.get_deploy(p).ok().flatten())
        .and_then(|d| d.container);

    if !old_targets.is_empty() {
        let mut abandoned = 0;
        for old in &old_targets {
            abandoned += old.drain(Duration::from_secs(state.cfg.drain_secs)).await;
        }
        if abandoned == 0 {
            emit(tx, Event::new("drain", "ok"));
        } else {
            emit(
                tx,
                Event::new("drain", "timeout")
                    .message(format!("{abandoned} request(s) were cut off")),
            );
        }
    }
    if let Some(old) = old_container {
        let _ = state.docker.stop(&old, 10).await;
        let _ = state.docker.remove(&old).await;
    }

    Ok(DeployOk {
        ok: true,
        app: spec.name.clone(),
        app_id: spec.id.clone(),
        deploy_id: id.to_owned(),
        image: input.image_ref.clone(),
        url: spec.public_host().map(|h| state.url_for(&h)),
        previous,
        ports: spec.ports.clone(),
        network: spec.network,
        dns_hint: crate::wildcard_dns::dns_hint(spec, state.cfg.public_ip),
    })
}

async fn unhealthy(state: &Arc<State>, cid: &str, why: &str, spec: &AppSpec) -> ErrorBody {
    let logs = state.docker.logs_tail(cid, 20).await.unwrap_or_default();
    ErrorBody::new(
        code::HEALTH_CHECK_FAILED,
        if spec.holds_host_ports() {
            // The caller starts the previous version again and says so.
            why.to_owned() + "."
        } else if spec.strategy == Strategy::Recreate {
            format!("{why}. The previous version was stopped first (strategy recreate), so the app is down until a version is healthy.")
        } else {
            format!("{why}. The previous version is still serving.")
        },
    )
    .hint(format!(
        "Check `crabploy logs {}` and that the app listens on port {}.",
        spec.name, spec.port
    ))
    .logs(logs)
}

/// The deploy a rollback goes to: the one named, or the previous one.
pub fn rollback_target(
    state: &State,
    app: &str,
    to: Option<String>,
) -> Result<DeployRow, ErrorBody> {
    Ok(match to {
        Some(id) => {
            let d = state
                .store
                .get_deploy(&id)
                .map_err(store_err)?
                .filter(|d| d.app == app)
                .ok_or_else(|| {
                    ErrorBody::new(code::NOT_FOUND, format!("app {app} has no deploy {id}"))
                })?;
            if d.live_since.is_none() {
                return Err(ErrorBody::new(
                    code::BAD_REQUEST,
                    format!("deploy {id} never went live, so it is not a rollback target"),
                ));
            }
            d
        }
        None => state
            .store
            .previous_deploy(app)
            .map_err(store_err)?
            .ok_or_else(|| {
                ErrorBody::new(
                    code::NO_PREVIOUS,
                    format!("{app} has no earlier version to go back to"),
                )
            })?,
    })
}

/// Roll back: run the same health-checked swap with an older deploy's image, config and env.
pub async fn run_rollback(
    state: &Arc<State>,
    app: &str,
    to: Option<String>,
    registry: Option<RegistryAuth>,
    tx: &Events,
) -> Result<DeployOk, ErrorBody> {
    let row = state
        .store
        .get_app(app)
        .map_err(store_err)?
        .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, format!("no app named {app}")))?;
    let target = rollback_target(state, app, to)?;
    if row.live_deploy.as_deref() == Some(target.id.as_str()) {
        return Err(ErrorBody::new(
            code::BAD_REQUEST,
            format!("deploy {} is already the live version", target.id),
        ));
    }
    emit(
        tx,
        Event::new("rollback", "started").message(format!("to {} ({})", target.id, target.image)),
    );
    let mut spec = target.spec.clone();
    spec.protected = row.spec.protected; // protection is a property of the app, not of an old deploy
    run_deploy(
        state,
        DeployInput {
            spec,
            image_ref: target.image,
            env: target.env,
            sent_env: target.sent_env,
            runtime_rev: target.runtime_rev,
            build_rev: target.build_rev,
            server_build_env: BTreeMap::new(),
            registry,
            pull: PullMode::IfMissing,
            build: None,
            cancel: None,
        },
        tx,
    )
    .await
}

/// Start the same image again with the current server envs: a new deploy, through the same
/// health-checked swap, so rollback can still go back. The image is not rebuilt, so the build
/// revision stays what the running version was built with.
pub async fn run_restart(
    state: &Arc<State>,
    app: &str,
    tx: &Events,
) -> Result<DeployOk, ErrorBody> {
    restart_with(state, app, tx, false).await
}

/// `POST /v1/apps/{app}/redeploy` (the dashboard's Redeploy, ADR 0035): run the running version's
/// definition again, pulling its image tag afresh so a moved tag such as `latest` is picked up.
/// An image built on this server or uploaded to it cannot be pulled, so it is reused as is.
pub async fn run_redeploy(
    state: &Arc<State>,
    app: &str,
    tx: &Events,
) -> Result<DeployOk, ErrorBody> {
    restart_with(state, app, tx, true).await
}

async fn restart_with(
    state: &Arc<State>,
    app: &str,
    tx: &Events,
    redeploy: bool,
) -> Result<DeployOk, ErrorBody> {
    let row = state
        .store
        .get_app(app)
        .map_err(store_err)?
        .ok_or_else(|| ErrorBody::new(code::NOT_FOUND, format!("no app named {app}")))?;
    let live = row
        .live_deploy
        .as_ref()
        .and_then(|id| state.store.get_deploy(id).ok().flatten())
        .ok_or_else(|| {
            ErrorBody::new(
                code::NO_PREVIOUS,
                format!("{app} has no running version to restart"),
            )
            .hint("Deploy it first with `crabploy deploy`.")
        })?;
    let merged = merge_envs(state, &live.spec, live.sent_env.clone())?;
    let pullable = redeploy && !live.image.starts_with("crabploy-build/");
    emit(
        tx,
        if redeploy {
            Event::new("redeploy", "started").message(if pullable {
                "the same definition, pulling the image again"
            } else {
                "the same definition and image (built on this server)"
            })
        } else {
            Event::new("restart", "started").message("the same image, with the current server envs")
        },
    );
    let mut spec = live.spec.clone();
    spec.protected = row.spec.protected;
    run_deploy(
        state,
        DeployInput {
            spec,
            image_ref: live.image.clone(),
            env: merged.env,
            sent_env: merged.sent_env,
            runtime_rev: merged.runtime_rev,
            build_rev: live.build_rev,
            server_build_env: BTreeMap::new(),
            registry: None,
            pull: if pullable {
                PullMode::Always
            } else {
                PullMode::IfMissing
            },
            build: None,
            cancel: None,
        },
        tx,
    )
    .await
}

/// Called once at start (task S1.9): clean up after a crash and put the proxy back in order.
pub async fn restore_on_start(state: &Arc<State>) -> Vec<String> {
    let mut notes = Vec::new();

    // Deploys that were mid-flight never switched traffic: mark them and remove their containers.
    if let Ok(rows) = state.store.deploys_with_status("deploying") {
        for d in rows {
            if let Some(c) = &d.container {
                let _ = state.docker.remove(c).await;
            }
            let _ = state.store.mark_interrupted(&d.id);
            notes.push(format!(
                "deploy {} of {} was interrupted and has been cleaned up",
                d.id, d.app
            ));
        }
    }

    let apps = state.store.list_apps().unwrap_or_default();
    let live: Vec<(String, String)> = apps
        .iter()
        .filter_map(|a| {
            let id = a.live_deploy.as_ref()?;
            let d = state.store.get_deploy(id).ok().flatten()?;
            Some((id.clone(), d.container?))
        })
        .collect();

    // Orphans: our containers that no live deploy owns (left by an interrupted deploy). With a
    // server id, "ours" means made by this daemon: another daemon's containers on the same
    // Docker host are not touched.
    let ours = if state.cfg.server_id.is_empty() {
        state.docker.list_by_label(LABEL_KIND, Some("app")).await
    } else {
        state
            .docker
            .list_by_label(LABEL_SERVER, Some(&state.cfg.server_id))
            .await
            .map(|cs| {
                cs.into_iter()
                    .filter(|c| c.labels.get(LABEL_KIND).map(String::as_str) == Some("app"))
                    .collect()
            })
    };
    if let Ok(all) = ours {
        for c in all {
            let is_live = live.iter().any(|(_, name)| *name == c.name);
            if !is_live {
                let _ = state.docker.remove(&c.id).await;
                notes.push(format!("removed orphaned container {}", c.name));
            }
        }
    }

    // Put every live app back behind the proxy.
    for app in apps {
        restore_one(state, &app, &mut notes).await;
    }
    notes
}

/// Put one live app's container back behind the proxy at startup: start it if it stopped, find
/// its address, restore its routes (the route table is empty when the daemon starts).
async fn restore_one(state: &Arc<State>, app: &AppRow, notes: &mut Vec<String>) {
    refresh_one(state, app, Refresh::Startup, notes).await;
}

#[derive(Clone, Copy, PartialEq)]
enum Refresh {
    /// Daemon start: the route table is empty; start stopped containers; put every route back.
    Startup,
    /// The daemon is running and Docker (re)started a container: only follow its address.
    Running,
}

/// Find the live container's address now and make the store and the proxy agree with it.
/// Docker can give a restarted container a different IP (crash and restart policy, a Docker
/// restart, a host reboot), so a remembered address is never trusted on its own.
async fn refresh_one(state: &Arc<State>, app: &AppRow, mode: Refresh, notes: &mut Vec<String>) {
    let Some(id) = &app.live_deploy else { return };
    let Ok(Some(d)) = state.store.get_deploy(id) else {
        return;
    };
    let Some(name) = &d.container else { return };
    let net = app_network_name(&app.spec);
    let mut info = match state.docker.inspect(name, &net).await {
        Ok(Some(i)) => i,
        Ok(None) => {
            if mode == Refresh::Startup {
                notes.push(format!(
                    "app {}: its container {name} is gone; redeploy it",
                    app.spec.name
                ));
            }
            return;
        }
        Err(_) => return,
    };
    if mode == Refresh::Startup && !info.running && !info.restarting {
        let _ = state.docker.start(name).await;
        if let Ok(Some(i)) = state.docker.inspect(name, &net).await {
            info = i;
        }
    }
    let old: Option<SocketAddr> = d.upstream.as_deref().and_then(|u| u.parse().ok());
    if mode == Refresh::Running && !info.running {
        // Stopped and not back (a missed stop event, or still restarting): its address may go
        // to another container any moment, so nothing is sent there until it is confirmed back.
        if let Some(old) = old {
            if mark_app(state, app, old.ip(), true) > 0 {
                notes.push(format!(
                    "app {}: its container is not running; visitors get a restarting page",
                    app.spec.name
                ));
            }
        }
        return;
    }
    let Some(addr) = info
        .ip
        .and_then(|ip| format!("{ip}:{}", app.spec.port).parse::<SocketAddr>().ok())
    else {
        if mode == Refresh::Startup {
            notes.push(format!(
                "app {} has a container but no address yet",
                app.spec.name
            ));
            // Its routes exist but answer "restarting" until the container is back (the
            // follower brings them up), instead of "no app is configured for this host".
            if let (Some(old), false) = (old, app.spec.is_internal()) {
                for c in app.spec.claims() {
                    let route = crabploy_proxy::router::RouteSpec {
                        prefix: c.prefix.clone(),
                        strip_prefix: c.strip_prefix,
                        addr: SocketAddr::new(old.ip(), c.port),
                    };
                    let _ = state.router.restore_route(&c.host, &route);
                    state.router.set_down(&c.host, route.addr, true);
                }
            }
        }
        return;
    };
    if mode == Refresh::Running && old == Some(addr) {
        // Same address. If it was marked down (it stopped and came back), check it answers,
        // then let traffic in again.
        if app.spec.claims().iter().any(|c| {
            state
                .router
                .is_down(&c.host, SocketAddr::new(addr.ip(), c.port))
        }) {
            confirm_up(state, app, name, addr);
        }
        return;
    }
    let _ = state.store.set_deploy_upstream(id, &addr.to_string());
    if app.spec.is_internal() {
        if mode == Refresh::Startup {
            notes.push(format!("restored internal app {} at {addr}", app.spec.name));
        }
        return;
    }
    for c in app.spec.claims() {
        match (mode, old) {
            // While running, only routes that still point at the old address move; a deploy that
            // has already switched the host to its new container is never undone.
            (Refresh::Running, Some(old)) => {
                if state.router.retarget(&c.host, old.ip(), addr.ip()) > 0 {
                    // held back until it answers its health check (it may still be booting)
                    state
                        .router
                        .set_down(&c.host, SocketAddr::new(addr.ip(), c.port), true);
                    notes.push(format!(
                        "{}{}: container moved {} -> {}",
                        c.host,
                        c.prefix,
                        old.ip(),
                        addr.ip()
                    ));
                }
            }
            _ => {
                let route = crabploy_proxy::router::RouteSpec {
                    prefix: c.prefix.clone(),
                    strip_prefix: c.strip_prefix,
                    addr: SocketAddr::new(addr.ip(), c.port),
                };
                let _ = state.router.restore_route(&c.host, &route);
                // held back until it answers its health check (it may still be booting)
                state.router.set_down(&c.host, route.addr, true);
                notes.push(format!("restored {}{} -> {addr}", c.host, c.prefix));
            }
        }
    }
    confirm_up(state, app, name, addr);
}

/// Mark every route of `app` that sends to `ip` down (or up). Returns how many routes changed.
fn mark_app(state: &State, app: &AppRow, ip: std::net::IpAddr, down: bool) -> usize {
    app.spec
        .claims()
        .iter()
        .map(|c| {
            state
                .router
                .set_down(&c.host, SocketAddr::new(ip, c.port), down)
        })
        .sum()
}

/// How long a service may take to become healthy: the server's default, or the service's own
/// `health_timeout` when that is longer.
fn health_deadline(state: &State, spec: &AppSpec) -> u64 {
    // never past the ceiling, whatever an older store or a restored backup holds: the deadline
    // is added to a clock
    spec.health_timeout
        .map_or(state.cfg.health_deadline_secs, |t| {
            t.max(state.cfg.health_deadline_secs)
        })
        .min(crabploy_types::MAX_HEALTH_TIMEOUT_SECS.max(state.cfg.health_deadline_secs))
}

/// In the background: wait until the container answers its health check at `addr`, make sure
/// it still is the same running container with the same address, then send traffic to it again.
/// Until then its routes answer "restarting". Gives up (routes stay down) after the health
/// deadline; the next check (an event or the periodic one) tries again.
fn confirm_up(state: &Arc<State>, app: &AppRow, container: &str, addr: SocketAddr) {
    let (state, app, container) = (state.clone(), app.clone(), container.to_owned());
    tokio::spawn(async move {
        let net = app_network_name(&app.spec);
        let deadline =
            tokio::time::Instant::now() + Duration::from_secs(health_deadline(&state, &app.spec));
        loop {
            let healthy = match app.spec.health.as_str() {
                // a service that only says "I am running" (UDP): running is the check
                "running" => true,
                h => crabploy_proxy::health::probe_mode(addr, h, Duration::from_secs(2))
                    .await
                    .is_ok(),
            };
            if healthy {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                return;
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        // the address answered: is it still ours?
        let still_ours = match state.docker.inspect(&container, &net).await {
            Ok(Some(i)) => i.running && i.ip.as_deref() == Some(addr.ip().to_string().as_str()),
            _ => false,
        };
        if still_ours {
            mark_app(&state, &app, addr.ip(), false);
        }
    });
}

/// Follow containers while the daemon runs. Docker reports every container start and stop; when
/// one of ours stops, its routes answer "restarting" at once (its address may be handed to
/// another container); when it starts, its address is checked again and traffic goes back once
/// its health check passes. When the event stream breaks (Docker restarted) every app is checked
/// once the stream is back, and every 15 seconds as a safety net. Cheap: one idle connection to
/// Docker, and one inspect per app every 15 seconds.
pub async fn follow_container_addresses(state: Arc<State>) {
    let mut backoff = Duration::from_secs(1);
    loop {
        // Subscribe first, then check everything: a start that happens in between is not lost.
        match state.docker.container_events(LABEL_KIND, "app").await {
            Ok(mut events) => {
                backoff = Duration::from_secs(1);
                refresh_all_running(&state).await;
                let mut tick = tokio::time::interval(Duration::from_secs(15));
                tick.tick().await;
                loop {
                    tokio::select! {
                        ev = events.recv() => match ev {
                            Some((container, ContainerEvent::Started)) => {
                                refresh_container(&state, &container).await
                            }
                            Some((container, ContainerEvent::Stopped)) => {
                                container_stopped(&state, &container)
                            }
                            None => break,
                        },
                        _ = tick.tick() => refresh_all_running(&state).await,
                    }
                }
            }
            Err(_) => {
                // Docker is not reachable (it may be restarting): wait a little longer each time.
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
        }
    }
}

async fn refresh_all_running(state: &Arc<State>) {
    let mut notes = Vec::new();
    for app in state.store.list_apps().unwrap_or_default() {
        refresh_one(state, &app, Refresh::Running, &mut notes).await;
    }
    for n in notes {
        eprintln!("crabployd: {n}");
    }
}

/// The live container of an app stopped (died, was killed or stopped, ran out of memory):
/// its routes answer "restarting" at once. Docker may hand its address to another container
/// before it is back, and visitors must never reach that one.
fn container_stopped(state: &Arc<State>, container: &str) {
    for app in state.store.list_apps().unwrap_or_default() {
        let Some(d) = app
            .live_deploy
            .as_ref()
            .and_then(|id| state.store.get_deploy(id).ok().flatten())
        else {
            continue;
        };
        if d.container.as_deref() != Some(container) {
            continue;
        }
        if let Some(ip) = d
            .upstream
            .as_deref()
            .and_then(|u| u.parse::<SocketAddr>().ok())
            .map(|a| a.ip())
        {
            if mark_app(state, &app, ip, true) > 0 {
                eprintln!(
                    "crabployd: app {}: its container stopped; visitors get a restarting page until it is back",
                    app.spec.name
                );
            }
        }
    }
}

/// `container` is the name Docker reported starting.
async fn refresh_container(state: &Arc<State>, container: &str) {
    let mut notes = Vec::new();
    for app in state.store.list_apps().unwrap_or_default() {
        let owns = app
            .live_deploy
            .as_ref()
            .and_then(|id| state.store.get_deploy(id).ok().flatten())
            .and_then(|d| d.container)
            .is_some_and(|c| c == container);
        if owns {
            refresh_one(state, &app, Refresh::Running, &mut notes).await;
        }
    }
    for n in notes {
        eprintln!("crabployd: {n}");
    }
}

/// Is this failed pull the one Docker gives for an image that is in no registry at all: a plain
/// name (no registry host, so Docker Hub is implied) that Docker Hub says does not exist? Only
/// then may a copy already on the machine be used. A private image whose credentials failed is
/// never one of these, so a stale copy is never deployed in its place.
pub fn local_only_image(image_ref: &str, detail: &str) -> bool {
    let first = image_ref.split('/').next().unwrap_or("");
    let has_registry_host = image_ref.contains('/')
        && (first.contains('.') || first.contains(':') || first == "localhost");
    !has_registry_host
        && detail
            .to_ascii_lowercase()
            .contains("repository does not exist")
}

/// What a failed pull says. A registry that refused access gets the way to give the server
/// credentials (the server pulls with CRABPLOY_REGISTRY_USER / _PASSWORD sent by the deploy).
pub fn pull_failure(image_ref: &str, detail: &str, had_credentials: bool) -> (String, String) {
    let d = detail.to_ascii_lowercase();
    let refused = [
        "unauthorized",
        "denied",
        "authentication required",
        "forbidden",
        "no basic auth",
    ]
    .iter()
    .any(|w| d.contains(w));
    if refused {
        let hint = if had_credentials {
            "The credentials sent with this deploy were refused: check CRABPLOY_REGISTRY_USER and CRABPLOY_REGISTRY_PASSWORD (for ghcr.io, a token with read:packages). The previous version is still serving."
        } else {
            "Set registry credentials with CRABPLOY_REGISTRY_USER and CRABPLOY_REGISTRY_PASSWORD where you run `crabploy deploy` (for ghcr.io, a token with read:packages), or make the image public. The previous version is still serving."
        };
        (
            format!(
                "the server could not pull {image_ref}: the registry refused access ({detail})"
            ),
            hint.into(),
        )
    } else {
        (
            format!("could not pull {image_ref}: {detail}"),
            "Check the image name and tag, and registry access (CRABPLOY_REGISTRY_USER / _PASSWORD). The previous version is still serving.".into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{local_only_image, pull_failure};

    #[test]
    fn only_an_image_in_no_registry_may_fall_back_to_the_local_copy() {
        let missing = "pull access denied for shop-app, repository does not exist or may require 'docker login': denied: requested access to the resource is denied";
        assert!(local_only_image("shop-app:latest", missing));
        assert!(local_only_image("you/shop:latest", missing));
        // a registry host: credentials or a typo, never a reason to deploy what is lying around
        assert!(!local_only_image("ghcr.io/you/shop:latest", missing));
        assert!(!local_only_image("registry.local:5000/shop:1", missing));
        assert!(!local_only_image("localhost/shop:1", missing));
        assert!(!local_only_image(
            "shop-app:latest",
            "unauthorized: authentication required"
        ));
        assert!(!local_only_image(
            "shop-app:latest",
            "manifest for shop-app:v2 not found"
        ));
    }

    #[test]
    fn a_refused_pull_says_how_to_give_the_server_credentials() {
        let (msg, hint) = pull_failure(
            "ghcr.io/you/app:main-abc1234",
            "unauthorized: authentication required",
            false,
        );
        assert!(
            msg.starts_with("the server could not pull ghcr.io/you/app:main-abc1234"),
            "{msg}"
        );
        assert!(
            hint.contains("CRABPLOY_REGISTRY_USER") && hint.contains("CRABPLOY_REGISTRY_PASSWORD"),
            "{hint}"
        );
        let (_, hint) = pull_failure("ghcr.io/you/app:x", "denied: permission_denied", true);
        assert!(
            hint.contains("were refused"),
            "sent credentials that failed: {hint}"
        );
        let (msg, hint) = pull_failure("you/app:x", "manifest unknown", false);
        assert!(msg.starts_with("could not pull"), "{msg}");
        assert!(hint.contains("image name and tag"), "{hint}");
    }
}
