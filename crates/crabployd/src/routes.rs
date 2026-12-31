//! Authenticated route handlers (spec 1.8).

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use crabploy_proxy::health::probe_mode;
use crabploy_types::{
    app_network_name, code, AppStatus, DeployInfo, DeployOk, DeployRequest, DeploysResponse,
    ErrorBody, ErrorResponse, ExtendRequest, ExtendResponse, Health, RollbackRequest,
    StatusResponse, StreamLine, PREVIEW_MAX_TTL_SECS, PREVIEW_MIN_TTL_SECS,
};
use http_body_util::BodyExt;
use hyper::body::{Body, Frame, Incoming};
use hyper::header::CONTENT_TYPE;
use hyper::{Request, Response, StatusCode};
use tokio::sync::mpsc;

use crate::api::{error, error_for, json, read_json, ApiBody, Route};
use crate::engine::{self, image_ref, DeployInput, PullMode};
use crate::state::State;
use crate::util::rfc3339;

/// A response body fed by a channel: how deploys and logs stream to the client line by line.
struct ChannelBody {
    rx: mpsc::UnboundedReceiver<Bytes>,
}

impl Body for ChannelBody {
    type Data = Bytes;
    type Error = Infallible;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.rx.poll_recv(cx).map(|o| o.map(|b| Ok(Frame::data(b))))
    }
}

fn stream_response(
    rx: mpsc::UnboundedReceiver<Bytes>,
    content_type: &'static str,
) -> Response<ApiBody> {
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, content_type)
        .body(ChannelBody { rx }.boxed())
        .expect("response")
}

fn line(v: &impl serde::Serialize) -> Bytes {
    let mut s = serde_json::to_string(v).expect("serializable");
    s.push('\n');
    Bytes::from(s)
}

/// Run `work` in its own task (so it finishes even if the client leaves) and stream the
/// progress lines plus a final result line.
fn stream_job<F, Fut>(state: Arc<State>, work: F) -> Response<ApiBody>
where
    F: FnOnce(Arc<State>, engine::Events) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<DeployOk, ErrorBody>> + Send + 'static,
{
    stream_job_cancel(state, move |state, tx, _left| work(state, tx))
}

/// Like [`stream_job`], and the work also gets a flag that flips to true when the client
/// leaves: a build in progress stops then (Ctrl-C on the laptop cancels the build). A deploy
/// that is past its build ignores it and finishes.
fn stream_job_cancel<F, Fut>(state: Arc<State>, work: F) -> Response<ApiBody>
where
    F: FnOnce(Arc<State>, engine::Events, tokio::sync::watch::Receiver<bool>) -> Fut
        + Send
        + 'static,
    Fut: std::future::Future<Output = Result<DeployOk, ErrorBody>> + Send + 'static,
{
    let (out_tx, out_rx) = mpsc::unbounded_channel::<Bytes>();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<StreamLine>();
    let (left_tx, left_rx) = tokio::sync::watch::channel(false);
    let forward = out_tx.clone();
    let watcher_tx = out_tx.clone();
    tokio::spawn(async move {
        // The forwarder ends when the job drops its event sender, so by the time we have
        // awaited it every progress line is queued ahead of the final result line.
        let fwd = tokio::spawn(async move {
            while let Some(l) = ev_rx.recv().await {
                let _ = forward.send(line(&l));
            }
        });
        let watcher = tokio::spawn(async move {
            watcher_tx.closed().await;
            let _ = left_tx.send(true);
        });
        let result = work(state, ev_tx, left_rx).await;
        let _ = fwd.await;
        watcher.abort();
        let last = match result {
            Ok(ok) => line(&ok),
            Err(e) => line(&ErrorResponse::new(e)),
        };
        let _ = out_tx.send(last);
    });
    stream_response(out_rx, "application/x-ndjson")
}

fn valid_env_name(n: &str) -> bool {
    let mut c = n.chars();
    matches!(c.next(), Some(f) if f.is_ascii_alphabetic() || f == '_')
        && c.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn query_flag(query: Option<&str>, name: &str) -> bool {
    query
        .unwrap_or("")
        .split('&')
        .any(|kv| kv == name || kv == format!("{name}=1") || kv == format!("{name}=true"))
}

fn query_num(query: Option<&str>, name: &str) -> Option<usize> {
    query?
        .split('&')
        .find_map(|kv| kv.strip_prefix(&format!("{name}="))?.parse().ok())
}

pub async fn dispatch(
    state: Arc<State>,
    route: Route,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    match route {
        Route::Status => status(&state).await,
        Route::Deploys { app } => deploys(&state, &app),
        Route::PreviewDns { app } => preview_dns(&state, &app).await,
        Route::Deploy { app } => deploy(state, &app, req).await,
        Route::Rollback { app } => rollback(state, &app, req).await,
        Route::Restart { app } => restart(state, &app, &req).await,
        Route::Redeploy { app } => redeploy(state, &app, &req).await,
        Route::Context { app, id } => {
            let q = req.uri().query().map(str::to_owned);
            crate::build::upload_part(&state, &app, &id, q.as_deref(), req).await
        }
        Route::BuildPlatform => match state.docker.platform().await {
            Ok(platform) => json(
                StatusCode::OK,
                &crabploy_types::PlatformResponse { platform },
            ),
            Err(e) => error_for(
                ErrorBody::new(
                    code::DOCKER_UNAVAILABLE,
                    format!("cannot ask Docker which platform this server is: {e}"),
                )
                .hint("Docker must be running on the server."),
            ),
        },
        Route::Logs { app } => logs(&state, &app, req.uri().query()).await,
        Route::Destroy { app } => destroy(&state, &app, req.uri().query()).await,
        Route::Cleanup => cleanup(&state, req.uri().query()).await,
        Route::Extend { app } => extend(&state, &app, req).await,
        Route::PreviewBypass { app } => preview_bypass(&state, &app, req),
        // handled in api.rs, or not a route
        _ => error(
            StatusCode::NOT_FOUND,
            ErrorBody::new(code::NOT_FOUND, "no such route"),
        ),
    }
}

fn internal(e: impl std::fmt::Display) -> Response<ApiBody> {
    error_for(ErrorBody::new(code::INTERNAL, e.to_string()))
}

fn not_found(app: &str) -> Response<ApiBody> {
    error_for(
        ErrorBody::new(code::NOT_FOUND, format!("no app named {app}"))
            .hint("`crabploy status` lists the apps on this server."),
    )
}

/// Whether what answers at `addr` is this app's container. Docker gives a stopped container's
/// address to the next one that starts, so an answer there can come from another app. When Docker
/// cannot say, the answer counts.
async fn still_at(
    state: &State,
    container: Option<&str>,
    network: &str,
    addr: std::net::SocketAddr,
) -> bool {
    let Some(container) = container else {
        return true;
    };
    match state.docker.inspect(container, network).await {
        Ok(Some(i)) => i.running && i.ip.as_deref() == Some(addr.ip().to_string().as_str()),
        Ok(None) => false,
        Err(_) => true,
    }
}

async fn status(state: &Arc<State>) -> Response<ApiBody> {
    let apps = match state.store.list_apps() {
        Ok(a) => a,
        Err(e) => return internal(e),
    };
    let mut set = tokio::task::JoinSet::new();
    for (i, app) in apps.iter().enumerate() {
        let deploy = app
            .live_deploy
            .as_ref()
            .and_then(|id| state.store.get_deploy(id).ok().flatten());
        let health_path = app.spec.health.clone();
        let (state, network) = (state.clone(), app_network_name(&app.spec));
        set.spawn(async move {
            let health = match deploy.as_ref().and_then(|d| d.upstream.as_ref()) {
                Some(up) => match up.parse() {
                    Ok(addr) => {
                        let container = deploy.as_ref().and_then(|d| d.container.as_deref());
                        match probe_mode(addr, &health_path, Duration::from_secs(2)).await {
                            Ok(()) if still_at(&state, container, &network, addr).await => {
                                Health::Healthy
                            }
                            _ => Health::Unhealthy,
                        }
                    }
                    Err(_) => Health::Unknown,
                },
                None => Health::Unknown,
            };
            (i, deploy, health)
        });
    }
    let mut results = Vec::new();
    while let Some(Ok(r)) = set.join_next().await {
        results.push(r);
    }
    results.sort_by_key(|r| r.0);
    let building = state.build_state.lock().expect("lock").clone();
    let out = results
        .into_iter()
        .map(|(i, deploy, health)| {
            let app = &apps[i];
            let needs = deploy
                .as_ref()
                .map(|d| crate::envs::needs(state, d).to_owned())
                .unwrap_or_default();
            let newest = state.store.newest_deploy_of(&app.spec.name).ok().flatten();
            let deployed_by = deploy
                .as_ref()
                .map(|d| d.created_by.clone())
                .unwrap_or_default();
            let commit = deploy
                .as_ref()
                .and_then(|d| state.store.deploy_commit(&d.id).ok().flatten());
            // the running version's: the app's own definition may be one that failed
            let running = deploy.as_ref().map_or(&app.spec, |d| &d.spec);
            let (ports, network) = (running.ports.clone(), running.network);
            let mut hosts: Vec<String> = Vec::new();
            for c in app.spec.claims() {
                if !hosts.contains(&c.host) {
                    hosts.push(c.host);
                }
            }
            AppStatus {
                name: app.spec.name.clone(),
                kind: app.kind.clone(),
                protected: app.spec.protected,
                domain: app.spec.public_host().unwrap_or_default(),
                deploy_id: deploy.as_ref().map(|d| d.id.clone()).unwrap_or_default(),
                image: deploy.as_ref().map(|d| d.image.clone()).unwrap_or_default(),
                health,
                group: app.spec.group.clone(),
                service: app.spec.service.clone(),
                since: deploy
                    .and_then(|d| d.live_since)
                    .map(rfc3339)
                    .unwrap_or_default(),
                preview: app.spec.preview.clone(),
                expires_at: app.preview_expiry().map(rfc3339).unwrap_or_default(),
                ports,
                network,
                needs,
                hosts,
                latest: newest.as_ref().map(|n| n.0.clone()).unwrap_or_default(),
                latest_at: newest.map(|n| rfc3339(n.1)).unwrap_or_default(),
                deployed_by,
                commit,
                env_from: if app.spec.preview.is_empty() {
                    String::new()
                } else {
                    crabploy_types::env_display_name(&app.spec)
                },
                access: crate::preview_gate::access_label(state, &app.spec).to_owned(),
                build: building
                    .get(&app.spec.name)
                    .map(|s| (*s).to_owned())
                    .unwrap_or_default(),
                dns_hint: crate::wildcard_dns::dns_hint(&app.spec, state.cfg.public_ip),
            }
        })
        .collect();
    json(StatusCode::OK, &StatusResponse { apps: out })
}

/// Where the app's previews are served, read live from DNS (ADR 0041). Nothing is stored, so
/// "Check again" in the dashboard is just another request.
async fn preview_dns(state: &Arc<State>, app: &str) -> Response<ApiBody> {
    let row = match state.store.get_app(app) {
        Ok(Some(r)) => r,
        Ok(None) => return not_found(app),
        Err(e) => return internal(e),
    };
    let domain = row.spec.public_host().unwrap_or_default();
    let mut out = crate::wildcard_dns::preview_dns(&domain, state.cfg.public_ip).await;
    // who can open a preview, from server.toml now: shown on the Previews tab even with none live
    out.access = if state.router.gate().is_some_and(|g| g.enabled()) {
        "sign-in"
    } else {
        "public"
    }
    .into();
    json(StatusCode::OK, &out)
}

fn deploys(state: &Arc<State>, app: &str) -> Response<ApiBody> {
    match state.store.get_app(app) {
        Ok(Some(_)) => {}
        Ok(None) => return not_found(app),
        Err(e) => return internal(e),
    }
    match state.store.list_deploys(app) {
        Ok(rows) => json(
            StatusCode::OK,
            &DeploysResponse {
                deploys: rows
                    .into_iter()
                    .map(|d| DeployInfo {
                        last_logs: if d.status == "failed" {
                            state.store.last_logs(&d.id).unwrap_or_default()
                        } else {
                            Vec::new()
                        },
                        commit: state.store.deploy_commit(&d.id).ok().flatten(),
                        deploy_id: d.id,
                        image: d.image,
                        status: d.status,
                        created_at: rfc3339(d.created_at),
                        created_by: d.created_by,
                        live_since: d.live_since.map(rfc3339).unwrap_or_default(),
                        error: d.error.unwrap_or_default(),
                    })
                    .collect(),
            },
        ),
        Err(e) => internal(e),
    }
}

/// An app gets onto the server's network only through an Admin (ADR 0048).
fn may_enter_host_network(
    state: &State,
    spec: &crabploy_types::AppSpec,
    who: Option<&crate::accounts::Identity>,
    ip: &crate::accounts::PeerIp,
    audit_name: &str,
) -> Result<(), Response<ApiBody>> {
    let action = crabploy_types::Action::HostNetwork;
    match who {
        Some(w)
            if !crabploy_types::can(w.role, action) && engine::enters_host_network(state, spec) =>
        {
            Err(crate::api::refuse(
                state, w, ip, audit_name, &spec.name, action,
            ))
        }
        _ => Ok(()),
    }
}

async fn deploy(state: Arc<State>, app: &str, req: Request<Incoming>) -> Response<ApiBody> {
    let who = req.extensions().get::<crate::accounts::Identity>().cloned();
    let ip = req
        .extensions()
        .get::<crate::accounts::PeerIp>()
        .cloned()
        .unwrap_or_default();
    let body: DeployRequest = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if body.app.name != app {
        return error_for(ErrorBody::new(
            code::BAD_REQUEST,
            "the app name in the URL and in the body differ",
        ));
    }
    if let Some(bad) = body.env.keys().find(|k| !valid_env_name(k)) {
        return error_for(ErrorBody::new(
            code::BAD_REQUEST,
            format!("invalid environment variable name {bad:?}"),
        ));
    }
    if body.tag.is_empty() || body.tag.contains(char::is_whitespace) {
        return error_for(ErrorBody::new(code::BAD_REQUEST, "invalid tag"));
    }
    // An app that builds needs its uploaded context and valid build arguments; one that pulls
    // must not come with either.
    match (&body.app.build, &body.build) {
        (Some(_), Some(b)) => {
            if let Err(m) = crabploy_types::validate_context_id(&b.context) {
                return error_for(ErrorBody::new(code::BAD_REQUEST, m));
            }
            if let Some(Err(m)) = b.image.as_ref().map(|i| i.validate(app)) {
                return error_for(ErrorBody::new(code::BAD_REQUEST, m));
            }
            if let Some(m) = b
                .args
                .keys()
                .find_map(|k| crabploy_types::validate_build_arg_name(k).err())
            {
                return error_for(ErrorBody::new(code::BAD_REQUEST, m));
            }
            if !crate::build::context_file(&state, app, &b.context).is_file() {
                return error_for(
                    ErrorBody::new(
                        code::BAD_REQUEST,
                        "the build context was not uploaded, or it expired",
                    )
                    .hint("Run the deploy again: `crabploy deploy` uploads it first."),
                );
            }
        }
        (Some(_), None) => {
            return error_for(ErrorBody::new(
                code::BAD_REQUEST,
                "this app builds on the server, but no build context came with the deploy",
            ))
        }
        (None, Some(_)) => {
            return error_for(ErrorBody::new(
                code::BAD_REQUEST,
                "a build context came with an app that has no `build`",
            ))
        }
        (None, None) => {}
    }
    // Validate and refuse a concurrent deploy before streaming starts, so these are plain
    // HTTP errors instead of a 200 stream that ends in an error line.
    if let Err(m) = body.app.validate() {
        return error_for(ErrorBody::new(code::BAD_REQUEST, m));
    }
    if let Err(r) = may_enter_host_network(&state, &body.app, who.as_ref(), &ip, "deploy") {
        return r;
    }
    // A name belongs either to a preview or to an ordinary app, never both: deploying with a
    // preview label over a production app (or the reverse) would turn one into the other, and
    // only previews expire.
    if let Ok(Some(existing)) = state.store.get_app(app) {
        if existing.spec.preview != body.app.preview {
            return error_for(ErrorBody::new(
                code::CONFLICT,
                if body.app.preview.is_empty() {
                    format!(
                        "{app} is a preview; deploy it with --preview {}",
                        existing.spec.preview
                    )
                } else {
                    format!("{app} is not a preview, so a preview cannot reuse its name")
                },
            ));
        }
    }
    let preview_ttl = (!body.app.preview.is_empty()).then_some(if body.app.preview_ttl_secs == 0 {
        crabploy_types::PREVIEW_DEFAULT_TTL_SECS
    } else {
        body.app.preview_ttl_secs
    });
    let name = body.app.name.clone();
    let build_args: Vec<String> = body
        .build
        .as_ref()
        .map(|b| b.args.keys().cloned().collect())
        .unwrap_or_default();
    let builds = body.build.is_some();
    let uploaded_image = body.build.as_ref().and_then(|b| b.image.clone());
    let merged = match engine::merge_envs(&state, &body.app, body.env) {
        Ok(m) => m,
        Err(e) => return error_for(e),
    };
    let input = DeployInput {
        image_ref: image_ref(&body.app.image, &body.tag),
        spec: body.app,
        env: merged.env,
        sent_env: merged.sent_env,
        runtime_rev: merged.runtime_rev,
        build_rev: merged.build_rev,
        server_build_env: merged.server_build_env,
        registry: body.registry,
        pull: PullMode::Always,
        build: body.build,
        cancel: None,
    };
    stream_job_cancel(state, move |state, tx, left| async move {
        let mut input = input;
        input.cancel = Some(left);
        let result = engine::run_deploy(&state, input, &tx).await;
        if let (Ok(ok), Some(w)) = (&result, who.as_ref()) {
            let _ = state.store.set_deploy_by(&ok.deploy_id, &w.username);
        }
        // The audit log says that a build ran and which argument NAMES it had: never a value.
        if builds {
            let detail = match &uploaded_image {
                // the size and the image's own tag, never a build argument (there are none here)
                Some(i) => format!(
                    "image built elsewhere and uploaded; {} MB{}",
                    i.bytes.div_ceil(1024 * 1024),
                    result
                        .as_ref()
                        .map(|ok| format!(", deploy {}", ok.deploy_id))
                        .unwrap_or_default()
                ),
                None if build_args.is_empty() => "built on the server".to_owned(),
                None => format!("built on the server; build args: {}", build_args.join(", ")),
            };
            crate::accounts::record(
                &state,
                who.as_ref(),
                &ip,
                "build",
                &name,
                if result.is_ok() { "ok" } else { "failed" },
                &detail,
            );
        }
        // Every deploy of a preview, even a failed one, moves its expiry: a failed first deploy
        // leaves a record behind and it must still go away on time.
        if let Some(ttl) = preview_ttl {
            let at = crate::util::now_secs() + ttl as i64;
            if state.store.set_preview_expiry(&name, at).unwrap_or(false) {
                state.preview_wake.notify_one();
            }
        }
        result
    })
}

/// `POST /v1/apps/{app}/restart`: a new version of the same image with the current server envs,
/// through the usual health-checked swap.
async fn restart(state: Arc<State>, app: &str, req: &Request<Incoming>) -> Response<ApiBody> {
    let who = req.extensions().get::<crate::accounts::Identity>().cloned();
    match state.store.get_app(app) {
        Ok(Some(_)) => {}
        Ok(None) => return not_found(app),
        Err(e) => return internal(e),
    }
    let app = app.to_owned();
    stream_job(state, move |state, tx| async move {
        let result = engine::run_restart(&state, &app, &tx).await;
        if let (Ok(ok), Some(w)) = (&result, who.as_ref()) {
            let _ = state.store.set_deploy_by(&ok.deploy_id, &w.username);
        }
        result
    })
}

async fn redeploy(state: Arc<State>, app: &str, req: &Request<Incoming>) -> Response<ApiBody> {
    let who = req.extensions().get::<crate::accounts::Identity>().cloned();
    match state.store.get_app(app) {
        Ok(Some(_)) => {}
        Ok(None) => return not_found(app),
        Err(e) => return internal(e),
    }
    let app = app.to_owned();
    stream_job(state, move |state, tx| async move {
        let result = engine::run_redeploy(&state, &app, &tx).await;
        if let (Ok(ok), Some(w)) = (&result, who.as_ref()) {
            let _ = state.store.set_deploy_by(&ok.deploy_id, &w.username);
        }
        result
    })
}

async fn rollback(state: Arc<State>, app: &str, req: Request<Incoming>) -> Response<ApiBody> {
    let who = req.extensions().get::<crate::accounts::Identity>().cloned();
    let ip = req
        .extensions()
        .get::<crate::accounts::PeerIp>()
        .cloned()
        .unwrap_or_default();
    let body: RollbackRequest = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    match state.store.get_app(app) {
        Ok(Some(_)) => {}
        Ok(None) => return not_found(app),
        Err(e) => return internal(e),
    }
    if let Ok(target) = engine::rollback_target(&state, app, body.to.clone()) {
        if let Err(r) = may_enter_host_network(&state, &target.spec, who.as_ref(), &ip, "rollback")
        {
            return r;
        }
    }
    let app = app.to_owned();
    stream_job(state, move |state, tx| async move {
        let result = engine::run_rollback(&state, &app, body.to, body.registry, &tx).await;
        if let (Ok(ok), Some(w)) = (&result, who.as_ref()) {
            let _ = state.store.set_deploy_by(&ok.deploy_id, &w.username);
        }
        result
    })
}

async fn logs(state: &Arc<State>, app: &str, query: Option<&str>) -> Response<ApiBody> {
    let row = match state.store.get_app(app) {
        Ok(Some(r)) => r,
        Ok(None) => return not_found(app),
        Err(e) => return internal(e),
    };
    // `?build=1`: the log of the last build of this app instead of the running container.
    if query_flag(query, "build") {
        return match tokio::fs::read(crate::build::log_file(state, app)).await {
            Ok(bytes) => Response::builder()
                .status(StatusCode::OK)
                .header(CONTENT_TYPE, "text/plain; charset=utf-8")
                .body(http_body_util::Full::new(Bytes::from(bytes)).boxed())
                .expect("response"),
            Err(_) => error_for(
                ErrorBody::new(code::NOT_FOUND, format!("{app} has no build log"))
                    .hint("The server keeps the log of the last build of each app that builds on the server."),
            ),
        };
    }
    let container = row
        .live_deploy
        .as_ref()
        .and_then(|id| state.store.get_deploy(id).ok().flatten())
        .and_then(|d| d.container);
    let Some(container) = container else {
        return error_for(ErrorBody::new(
            code::NOT_FOUND,
            format!("{app} has no running version"),
        ));
    };
    let lines = query_num(query, "lines").unwrap_or(100).min(10_000);
    let follow = query_flag(query, "follow");
    // `?format=ndjson`: one JSON object per line with Docker's timestamp and the stream, for the
    // dashboard's log view (ADR 0035). The plain-text form below is unchanged for the CLI.
    if query.is_some_and(|q| q.split('&').any(|kv| kv == "format=ndjson")) {
        return match state
            .docker
            .logs_stream_tagged(&container, lines, follow)
            .await
        {
            Ok(mut rx) => {
                let (tx, out) = mpsc::unbounded_channel::<Bytes>();
                tokio::spawn(async move {
                    while let Some((stream, raw)) = rx.recv().await {
                        if tx.send(line(&log_line(stream, &raw))).is_err() {
                            break;
                        }
                    }
                });
                stream_response(out, "application/x-ndjson")
            }
            Err(e) => error_for(ErrorBody::new(code::DOCKER_UNAVAILABLE, e.to_string())),
        };
    }
    match state.docker.logs_stream(&container, lines, follow).await {
        Ok(mut rx) => {
            let (tx, out) = mpsc::unbounded_channel::<Bytes>();
            tokio::spawn(async move {
                while let Some(l) = rx.recv().await {
                    if tx.send(Bytes::from(format!("{l}\n"))).is_err() {
                        break;
                    }
                }
            });
            stream_response(out, "text/plain; charset=utf-8")
        }
        Err(e) => error_for(ErrorBody::new(code::DOCKER_UNAVAILABLE, e.to_string())),
    }
}

/// One log line for the dashboard: Docker's timestamp split off the text.
#[derive(serde::Serialize, Debug, PartialEq, Eq)]
struct LogLine<'a> {
    /// RFC 3339 with nanoseconds, as Docker writes it. Empty if the line had none.
    ts: &'a str,
    /// `stdout` or `stderr`.
    stream: &'static str,
    line: &'a str,
}

fn log_line(stream: u8, raw: &str) -> LogLine<'_> {
    let (ts, text) = match raw.split_once(' ') {
        Some((ts, rest)) if ts.len() >= 20 && ts.ends_with('Z') && ts.as_bytes()[4] == b'-' => {
            (ts, rest)
        }
        _ => ("", raw),
    };
    LogLine {
        ts,
        stream: if stream == 2 { "stderr" } else { "stdout" },
        line: text,
    }
}

async fn destroy(state: &Arc<State>, app: &str, query: Option<&str>) -> Response<ApiBody> {
    let row = match state.store.get_app(app) {
        Ok(Some(r)) => r,
        Ok(None) => return not_found(app),
        Err(e) => return internal(e),
    };
    if row.spec.protected && !query_flag(query, "force_protected") {
        return error_for(
            ErrorBody::new(
                code::PROTECTED,
                format!("{app} is protected and will not be destroyed"),
            )
            .hint("If you really mean it, run the command again with --force-protected."),
        );
    }
    let Some(_guard) = state.try_lock_app(app) else {
        return error_for(ErrorBody::new(
            code::CONFLICT,
            format!("a deploy of {app} is running; try again when it is done"),
        ));
    };
    match crate::previews::destroy_app(state, &row).await {
        Ok(()) => json(StatusCode::OK, &serde_json::json!({"ok": true, "app": app})),
        Err(e) => internal(e),
    }
}

/// `POST /v1/apps/{preview}/extend`: keep a preview until `secs` from now. Never shortens one:
/// asking for less than it already has answers `extended: false` and changes nothing.
async fn extend(state: &Arc<State>, app: &str, req: Request<Incoming>) -> Response<ApiBody> {
    let who = req.extensions().get::<crate::accounts::Identity>().cloned();
    let ip = req
        .extensions()
        .get::<crate::accounts::PeerIp>()
        .cloned()
        .unwrap_or_default();
    let body: ExtendRequest = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let row = match state.store.get_app(app) {
        Ok(Some(r)) => r,
        Ok(None) => return not_found(app),
        Err(e) => return internal(e),
    };
    let Some(current) = row.preview_expiry() else {
        return error_for(ErrorBody::new(
            code::BAD_REQUEST,
            format!("{app} is not a preview; only previews expire"),
        ));
    };
    if !(PREVIEW_MIN_TTL_SECS..=PREVIEW_MAX_TTL_SECS).contains(&body.secs) {
        return error_for(ErrorBody::new(
            code::BAD_REQUEST,
            "a preview can be kept between 5 seconds and 30 days from now",
        ));
    }
    let want = state.now() + body.secs as i64;
    let extended = want > current;
    if extended {
        if let Err(e) = state.store.set_preview_expiry(app, want) {
            return internal(e);
        }
        // the scheduler sleeps until the earliest expiry: let it look again
        state.preview_wake.notify_one();
        crate::accounts::record(
            state,
            who.as_ref(),
            &ip,
            "extend",
            app,
            "ok",
            &format!("until {}", rfc3339(want)),
        );
    }
    json(
        StatusCode::OK,
        &ExtendResponse {
            app: app.to_owned(),
            preview: row.spec.preview.clone(),
            expires_at: rfc3339(if extended { want } else { current }),
            extended,
        },
    )
}

/// `POST /v1/apps/{app}/preview-bypass[?roll=1]`: the secret automation sends in
/// `x-crabploy-preview-bypass` to open the app's previews (ADR 0043). Made on first use; `roll`
/// replaces it, and the old one stops working at once.
fn preview_bypass(state: &Arc<State>, app: &str, req: Request<Incoming>) -> Response<ApiBody> {
    let who = req.extensions().get::<crate::accounts::Identity>().cloned();
    let ip = req
        .extensions()
        .get::<crate::accounts::PeerIp>()
        .cloned()
        .unwrap_or_default();
    let roll = query_flag(req.uri().query(), "roll");
    // an app by its name: a single-service app's row, or a multi-service app's group
    match state.store.get_app(app) {
        Ok(Some(row)) if !row.spec.preview.is_empty() => {
            return error_for(ErrorBody::new(
                code::BAD_REQUEST,
                format!(
                    "{app} is a preview; the bypass belongs to its app, {}",
                    crate::preview_gate::parent_app(&row.spec)
                ),
            ))
        }
        Ok(Some(_)) => {}
        Ok(None) => match state.store.list_group(app) {
            Ok(l) if !l.is_empty() => {}
            Ok(_) => return not_found(app),
            Err(e) => return internal(e),
        },
        Err(e) => return internal(e),
    }
    match crate::preview_gate::bypass(state, app, roll) {
        Ok((secret, created)) => {
            if created {
                crate::accounts::record(
                    state,
                    who.as_ref(),
                    &ip,
                    if roll {
                        "preview-bypass-roll"
                    } else {
                        "preview-bypass"
                    },
                    app,
                    "ok",
                    "",
                );
            }
            json(
                StatusCode::OK,
                &crabploy_types::PreviewBypassResponse {
                    app: app.to_owned(),
                    header: crabploy_proxy::gate::BYPASS_HEADER.to_owned(),
                    secret,
                    created,
                    protect: state.router.gate().is_some_and(|g| g.enabled()),
                },
            )
        }
        Err(e) => internal(e),
    }
}

/// `POST /v1/cleanup[?dry_run=1]`: remove the previews that are due, or list them.
async fn cleanup(state: &Arc<State>, query: Option<&str>) -> Response<ApiBody> {
    let dry_run = query_flag(query, "dry_run");
    match crate::previews::cleanup(state, crate::util::now_secs(), dry_run).await {
        Ok(r) => json(StatusCode::OK, &r),
        Err(e) => internal(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_lines_split_dockers_timestamp_from_the_text() {
        assert_eq!(
            log_line(2, "2026-12-18T01:02:03.456789012Z boom: it broke"),
            LogLine {
                ts: "2026-12-18T01:02:03.456789012Z",
                stream: "stderr",
                line: "boom: it broke",
            }
        );
        // a line without a timestamp (should not happen with timestamps=true) stays whole
        assert_eq!(
            log_line(1, "plain words here"),
            LogLine {
                ts: "",
                stream: "stdout",
                line: "plain words here",
            }
        );
    }
}
