//! The deploy engine (spec 1.9): pull, start the new version next to the old one, wait until it
//! is healthy, move traffic in one atomic step, drain the old version, then remove it.
//! Anything that goes wrong before the switch leaves the old version serving, untouched.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use crabploy_proxy::health::probe_mode;
use crabploy_types::{
    code, network_name, parse_volume, volume_name, AppSpec, DeployOk, ErrorBody, Event,
    RegistryAuth, Strategy, StreamLine,
};
use tokio::sync::mpsc::UnboundedSender;

use crate::docker::{ContainerSpec, DockerError, LABEL_APP, LABEL_DEPLOY, LABEL_GROUP, LABEL_KIND};
use crate::state::State;
use crate::store::{DeployRow, StoreError};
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
    pub env: BTreeMap<String, String>,
    pub registry: Option<RegistryAuth>,
    pub pull: PullMode,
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
        other => ErrorBody::new(code::INTERNAL, other.to_string()),
    }
}

pub fn image_ref(image: &str, tag: &str) -> String {
    if let Some(digest) = tag.strip_prefix('@') {
        return format!("{image}@{digest}");
    }
    format!("{image}:{tag}")
}

/// Run a deploy. On success the new version is live; on any error the old one still serves.
pub async fn run_deploy(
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
    let spec = &input.spec;
    spec.validate()
        .map_err(|m| ErrorBody::new(code::BAD_REQUEST, m))?;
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
    state.docker.ping().await.map_err(docker_err)?;
    state
        .docker
        .ensure_network(&network_name(&spec.group))
        .await
        .map_err(docker_err)?;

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

    state.store.upsert_app(spec).map_err(store_err)?;
    let id = new_deploy_id();
    state
        .store
        .create_deploy(&id, spec, &input.image_ref, &input.env)
        .map_err(store_err)?;

    let mut container: Option<String> = None;
    match attempt(state, &input, &id, tx, &mut container).await {
        Ok(ok) => Ok(ok),
        Err(err) => {
            // Nothing was switched: take the new container away and record why.
            if let Some(c) = &container {
                let _ = state.docker.remove(c).await;
            }
            let _ = state.store.mark_failed(&id, &err.message);
            Err(err)
        }
    }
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
        .inspect(container, &network_name(&spec.group))
        .await
        .ok()
        .flatten()
        .is_some_and(|i| i.running && !i.restarting);
    (running && live.spec == *spec && live.image == input.image_ref && live.env == input.env).then(
        || DeployOk {
            ok: true,
            app: spec.name.clone(),
            deploy_id: live.id.clone(),
            image: live.image.clone(),
            url: None,
            previous: None,
        },
    )
}

async fn attempt(
    state: &Arc<State>,
    input: &DeployInput,
    id: &str,
    tx: &Events,
    container: &mut Option<String>,
) -> Result<DeployOk, ErrorBody> {
    let spec = &input.spec;

    // 1. pull
    let need_pull = match input.pull {
        PullMode::Always => true,
        PullMode::IfMissing => !state
            .docker
            .image_exists(&input.image_ref)
            .await
            .unwrap_or(false),
    };
    if need_pull {
        emit(tx, Event::new("pull", "started").message(&input.image_ref));
        state.docker.pull(&input.image_ref, input.registry.as_ref()).await.map_err(|e| match e {
            DockerError::Unavailable(_) => docker_err(e),
            other => ErrorBody::new(code::PULL_FAILED, format!("could not pull {}: {other}", input.image_ref))
                .hint("Check the image name and tag, and registry access (CRABPLOY_REGISTRY_USER / _PASSWORD). The previous version is still serving."),
        })?;
        emit(tx, Event::new("pull", "ok"));
    } else {
        emit(
            tx,
            Event::new("pull", "skipped").message("image already on the server"),
        );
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
            let _ = state.docker.remove(&old).await;
            emit(tx, Event::new("stop", "ok"));
        }
    }

    // 2. start the new version (next to the old one, unless the strategy is recreate)
    let binds: Vec<String> = spec
        .volumes
        .iter()
        .filter_map(|v| parse_volume(v).ok())
        .map(|(name, path, ro)| {
            format!(
                "{}:{}{}",
                volume_name(&spec.name, &name),
                path,
                if ro { ":ro" } else { "" }
            )
        })
        .collect();
    let mut labels = BTreeMap::new();
    labels.insert(LABEL_APP.to_owned(), spec.name.clone());
    labels.insert(LABEL_DEPLOY.to_owned(), id.to_owned());
    labels.insert(LABEL_KIND.to_owned(), "app".to_owned());
    if !spec.group.is_empty() {
        labels.insert(LABEL_GROUP.to_owned(), spec.group.clone());
    }
    let network = network_name(&spec.group);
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
            binds,
            aliases,
            network: network.clone(),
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
    let deadline =
        tokio::time::Instant::now() + Duration::from_secs(state.cfg.health_deadline_secs);
    let interval = Duration::from_millis(state.cfg.health_interval_ms);
    let mut ok_in_a_row = 0u32;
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
            match probe_mode(addr, &spec.health, Duration::from_secs(5)).await {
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
                } else {
                    format!("2xx on {}", spec.health)
                },
                state.cfg.health_deadline_secs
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
        deploy_id: id.to_owned(),
        image: input.image_ref.clone(),
        url: spec.public_host().map(|h| state.url_for(&h)),
        previous,
    })
}

async fn unhealthy(state: &Arc<State>, cid: &str, why: &str, spec: &AppSpec) -> ErrorBody {
    let logs = state.docker.logs_tail(cid, 20).await.unwrap_or_default();
    ErrorBody::new(
        code::HEALTH_CHECK_FAILED,
        if spec.strategy == Strategy::Recreate {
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
    let target: DeployRow = match to {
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
    };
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
            registry,
            pull: PullMode::IfMissing,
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

    // Orphans: our containers that no live deploy owns (left by an interrupted deploy).
    if let Ok(all) = state.docker.list_by_label(LABEL_KIND, Some("app")).await {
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
        let Some(id) = &app.live_deploy else { continue };
        let Ok(Some(d)) = state.store.get_deploy(id) else {
            continue;
        };
        let Some(name) = &d.container else { continue };
        let net = network_name(&app.spec.group);
        match state.docker.inspect(name, &net).await {
            Ok(Some(mut info)) => {
                if !info.running && !info.restarting {
                    let _ = state.docker.start(name).await;
                    if let Ok(Some(i)) = state.docker.inspect(name, &net).await {
                        info = i;
                    }
                }
                match info
                    .ip
                    .and_then(|ip| format!("{ip}:{}", app.spec.port).parse::<SocketAddr>().ok())
                {
                    Some(addr) => {
                        let _ = state.store.set_deploy_upstream(id, &addr.to_string());
                        if app.spec.is_internal() {
                            notes
                                .push(format!("restored internal app {} at {addr}", app.spec.name));
                        } else {
                            for c in app.spec.claims() {
                                let route = crabploy_proxy::router::RouteSpec {
                                    prefix: c.prefix.clone(),
                                    strip_prefix: c.strip_prefix,
                                    addr: SocketAddr::new(addr.ip(), c.port),
                                };
                                let _ = state.router.restore_route(&c.host, &route);
                                notes.push(format!("restored {}{} -> {addr}", c.host, c.prefix));
                            }
                        }
                    }
                    None => notes.push(format!(
                        "app {} has a container but no address yet",
                        app.spec.name
                    )),
                }
            }
            _ => notes.push(format!(
                "app {}: its container {name} is gone; redeploy it",
                app.spec.name
            )),
        }
    }
    notes
}
