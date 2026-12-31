//! Freeing disk space (ADR 0047): old images, build cache and stopped containers.
//!
//! What may go is decided in one place, [`plan`], from facts read from Docker and the store.
//! A run makes the plan again, removes only what is both in it and asked for, and never forces:
//! Docker itself refuses an image or container something uses. There is no code here that
//! removes a volume, a network or a running container.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crabploy_types::{
    code, CleanAutoRequest, CleanItem, CleanPlan, CleanPlanResponse, CleanProgress, CleanRequest,
    CleanRun, CleanStatus, ErrorBody, BUILD_IMAGE_REPO,
};
use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode};

use crate::accounts::{Identity, PeerIp};
use crate::api::{error_for, json, read_json, ApiBody};
use crate::docker::{
    split_image_ref, AnyContainer, CacheRecord, DockerError, ImageInfo, LABEL_APP, LABEL_HELPER,
    LABEL_SERVER,
};
use crate::state::State;
use crate::util::rfc3339;

const META_AUTO: &str = "clean.auto";
const META_LAST: &str = "clean.last";
/// The daily run keeps build cache that was used in this time, so everyday builds stay fast.
const CACHE_KEEP_HOURS: u64 = 7 * 24;
/// The daily run's hour, in the server's own time zone.
const DAILY_HOUR: i32 = 4;
/// A daily run that meets a deploy or a backup tries again, and gives up until the next day
/// after [`RETRIES`].
const RETRY: Duration = Duration::from_secs(600);
const RETRIES: usize = 12;
const MAX_NAMES: usize = 50;

// ---- what may go ----------------------------------------------------------------------------

/// Everything [`plan`] decides from.
#[derive(Default)]
pub struct Facts {
    pub images: Vec<ImageInfo>,
    pub containers: Vec<AnyContainer>,
    pub cache: Vec<CacheRecord>,
    /// Ids of the images some container was made from, or a deploy we still keep names (the live
    /// one and every one a rollback can go back to).
    pub needed: HashSet<String>,
    /// The image names (without tags) the apps here use.
    pub app_repos: HashSet<String>,
}

pub fn plan(f: &Facts, now: i64) -> CleanPlan {
    let mut out = CleanPlan::default();
    for i in &f.images {
        if i.id.is_empty() || f.needed.contains(&i.id) {
            continue;
        }
        let names = if i.tags.is_empty() {
            &i.digests
        } else {
            &i.tags
        };
        // `all`: an image that also carries a name of someone else's is not only the app's
        let ours = names.iter().all(|n| f.app_repos.contains(&repo(n)));
        let item = CleanItem {
            id: i.id.clone(),
            name: match names.as_slice() {
                [] => "untagged".into(),
                [one] => one.clone(),
                [first, rest @ ..] => format!("{first} +{}", rest.len()),
            },
            detail: format!("built {}", age(now - i.created)),
            bytes: i.own_bytes,
        };
        if ours {
            out.app_images.push(item);
        } else {
            out.other_images.push(item);
        }
    }
    for c in &f.containers {
        let mine = [LABEL_SERVER, LABEL_APP, LABEL_HELPER]
            .iter()
            .any(|l| c.labels.contains_key(*l));
        if mine || !matches!(c.state.as_str(), "exited" | "dead" | "created") {
            continue;
        }
        out.containers.push(CleanItem {
            id: c.id.clone(),
            name: c.name.clone(),
            detail: c.status.clone(),
            bytes: c.bytes,
        });
    }
    let old = rfc3339(now - CACHE_KEEP_HOURS as i64 * 3600);
    for r in f.cache.iter().filter(|r| !r.in_use && !r.shared) {
        out.build_cache += r.bytes;
        let used = if r.last_used.is_empty() {
            &r.created
        } else {
            &r.last_used
        };
        if !used.is_empty() && used.as_str() < old.as_str() {
            out.build_cache_old += r.bytes;
        }
    }
    for list in [
        &mut out.app_images,
        &mut out.other_images,
        &mut out.containers,
    ] {
        list.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.name.cmp(&b.name)));
    }
    out
}

/// An image's name without its tag or digest, the way Docker shortens it: `docker.io/library/x:1`
/// and `x` are the same image.
fn repo(image_ref: &str) -> String {
    let bare = image_ref.split('@').next().unwrap_or(image_ref);
    let (name, _) = split_image_ref(bare);
    let name = name
        .strip_prefix("docker.io/")
        .or_else(|| name.strip_prefix("index.docker.io/"))
        .unwrap_or(&name);
    name.strip_prefix("library/").unwrap_or(name).to_owned()
}

fn age(secs: i64) -> String {
    match secs / 86_400 {
        ..=0 => "today".into(),
        1 => "yesterday".into(),
        d if d < 60 => format!("{d} days ago"),
        d if d < 730 => format!("{} months ago", d / 30),
        d => format!("{} years ago", d / 365),
    }
}

/// Read the facts. Any doubt (Docker or the store does not answer) is an error, never a shorter
/// list of what is needed.
async fn facts(state: &State) -> Result<Facts, DockerError> {
    let store = |e: crate::store::StoreError| DockerError::Other(format!("store: {e}"));
    // the images first: what appears after this list was read is not in it
    let images = state.docker.list_images().await?;
    let containers = state.docker.list_all(true).await?;
    let mut needed: HashSet<String> = containers.iter().map(|c| c.image_id.clone()).collect();
    let mut refs: HashSet<String> = containers.iter().map(|c| c.image.clone()).collect();
    let mut app_repos = HashSet::new();
    for app in state.store.list_apps().map_err(store)? {
        app_repos.insert(repo(&app.spec.image));
        app_repos.insert(format!("{BUILD_IMAGE_REPO}/{}", app.spec.name));
        for d in state.store.list_deploys(&app.spec.name).map_err(store)? {
            app_repos.insert(repo(&d.image));
            // what a rollback can go back to is what was live once (`engine::run_rollback`); the
            // images of deploys that failed on the way are nobody's and pile up
            if d.live_since.is_some() || d.status == "deploying" {
                refs.insert(d.image);
            }
        }
    }
    app_repos.remove("");
    // Docker says which image each name means: names are written in more than one way
    for r in refs.iter().filter(|r| !r.is_empty()) {
        if let Some(id) = state.docker.image_id(r).await? {
            needed.insert(id);
        }
    }
    let cache = state.docker.build_cache().await?;
    Ok(Facts {
        images,
        containers,
        cache,
        needed,
        app_repos,
    })
}

// ---- one run --------------------------------------------------------------------------------

/// What a run may take: what a person picked from the plan, or the daily run's share of it.
enum Pick {
    Chosen(CleanRequest),
    Daily,
}

/// Held for a whole run: no deploy, build or backup works meanwhile.
struct Alone {
    _progress: Progress,
    _gate: tokio::sync::OwnedRwLockWriteGuard<()>,
    _backup: tokio::sync::OwnedMutexGuard<()>,
}

/// While it lives, the run says where it is; gone with the run, however that ends.
struct Progress(Arc<State>);

impl Drop for Progress {
    fn drop(&mut self) {
        *self.0.clean_progress.lock().unwrap() = None;
    }
}

/// The run is now at number `at` of `step`.
fn at(state: &State, step: &str, at: usize) {
    if let Some((p, since)) = state.clean_progress.lock().unwrap().as_mut() {
        if p.step != step {
            p.step = step.to_owned();
            *since = Instant::now();
        }
        p.at = at;
    }
}

fn alone(state: &Arc<State>) -> Result<Alone, ErrorBody> {
    let busy = |what: &str| {
        ErrorBody::new(code::CONFLICT, format!("{what} is running"))
            .hint("Nothing was removed. Try again when it is done.")
    };
    if crate::upgrade::in_progress(&state.cfg.data_dir) {
        return Err(busy("an upgrade"));
    }
    let backup = state
        .backup_lock
        .clone()
        .try_lock_owned()
        .map_err(|_| busy("a backup or another clean-up"))?;
    let gate = state
        .clean_gate
        .clone()
        .try_write_owned()
        .map_err(|_| busy("a deploy"))?;
    // a build that waits for its turn, or a deploy that is about to ask for the gate
    if state.busy() > 0 {
        return Err(busy("a deploy"));
    }
    let first = CleanProgress {
        step: "checking".into(),
        ..Default::default()
    };
    *state.clean_progress.lock().unwrap() = Some((first, Instant::now()));
    Ok(Alone {
        _progress: Progress(state.clone()),
        _gate: gate,
        _backup: backup,
    })
}

async fn run(state: &Arc<State>, pick: &Pick, by: &str, _alone: Alone) -> CleanRun {
    let mut done = CleanRun {
        at: state.now(),
        by: by.to_owned(),
        ..Default::default()
    };
    if let Err(e) = remove(state, pick, &mut done).await {
        done.error = e.to_string();
    }
    done.removed.truncate(MAX_NAMES);
    if let Ok(text) = serde_json::to_string(&done) {
        let _ = state.store.meta_set(META_LAST, &text);
    }
    done
}

async fn remove(state: &State, pick: &Pick, done: &mut CleanRun) -> Result<(), DockerError> {
    let f = facts(state).await?;
    let p = plan(&f, state.now());
    let cache_bytes = match pick {
        Pick::Daily => p.build_cache_old,
        Pick::Chosen(_) => p.build_cache,
    };
    let (images, containers, cache, unused_hours) = match pick {
        Pick::Daily => (p.app_images, vec![], true, Some(CACHE_KEEP_HOURS)),
        Pick::Chosen(want) => {
            let mut all = p.app_images;
            all.extend(p.other_images);
            all.retain(|i| want.images.contains(&i.id));
            let mut stopped = p.containers;
            stopped.retain(|c| want.containers.contains(&c.id));
            done.kept = (want.images.len() + want.containers.len())
                .saturating_sub(all.len() + stopped.len());
            (all, stopped, want.build_cache, None)
        }
    };

    if let Some((p, _)) = state.clean_progress.lock().unwrap().as_mut() {
        (p.containers, p.images, p.build_cache) = (containers.len(), images.len(), cache);
    }

    for (n, c) in containers.iter().enumerate() {
        at(state, "containers", n + 1);
        if state.docker.remove_stopped(&c.id).await? {
            done.containers += 1;
            done.freed += c.bytes;
            done.removed.push(c.name.clone());
        } else {
            done.kept += 1;
        }
    }

    let before = if images.is_empty() {
        None
    } else {
        state.docker.images_bytes().await.ok()
    };
    let mut own = 0;
    for (n, i) in images.iter().enumerate() {
        at(state, "images", n + 1);
        let tags = f
            .images
            .iter()
            .find(|x| x.id == i.id)
            .map(|x| x.tags.as_slice())
            .unwrap_or_default();
        // by its names; the last one takes the image with it
        let mut gone = true;
        for name in tags {
            gone &= state.docker.remove_image(name).await?;
        }
        if tags.is_empty() {
            gone = state.docker.remove_image(&i.id).await?;
        }
        if gone {
            done.images += 1;
            own += i.bytes;
            done.removed.push(i.name.clone());
        } else {
            done.kept += 1;
        }
    }
    // layers shared only among the removed images count too, which no single image says
    done.freed += match (before, state.docker.images_bytes().await.ok()) {
        (Some(b), Some(a)) => b.saturating_sub(a),
        _ => own,
    };

    if cache {
        at(state, "build_cache", 0);
        // Docker also counts what the cache shares with images that stay, which frees nothing
        let said = state.docker.prune_build_cache(unused_hours).await?;
        done.build_cache = said.min(cache_bytes);
        done.freed += done.build_cache;
    }
    Ok(())
}

// ---- the daily run --------------------------------------------------------------------------

/// Off until someone turns it on: an upgrade never starts to delete things by itself.
fn auto_on(state: &State) -> bool {
    matches!(state.store.meta_get(META_AUTO), Ok(Some(v)) if v == "1")
}

/// The next 04:00 on the server's own clock after `now`.
fn next_daily(now: i64) -> i64 {
    // SAFETY: both calls only read and write the values passed here.
    unsafe {
        let t = now as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return now + 86_400;
        }
        (tm.tm_hour, tm.tm_min, tm.tm_sec) = (DAILY_HOUR, 0, 0);
        // let the system work out summer time for that day
        tm.tm_isdst = -1;
        let mut day = tm;
        let today = libc::mktime(&mut day) as i64;
        if today > now {
            return today;
        }
        tm.tm_mday += 1;
        libc::mktime(&mut tm) as i64
    }
}

pub async fn scheduler(state: Arc<State>) {
    loop {
        if !auto_on(&state) {
            state.clean_wake.notified().await;
            continue;
        }
        let now = state.now();
        let wait = Duration::from_secs((next_daily(now) - now).max(1) as u64);
        tokio::select! {
            _ = tokio::time::sleep(wait) => daily(&state).await,
            _ = state.clean_wake.notified() => {}
        }
    }
}

/// One daily run; it waits for a deploy or a backup to be over.
pub async fn daily(state: &Arc<State>) {
    for _ in 0..RETRIES {
        if !auto_on(state) {
            return;
        }
        if let Ok(alone) = alone(state) {
            let done = run(state, &Pick::Daily, "", alone).await;
            // a day with nothing to do is not news
            if done.freed > 0 || !done.removed.is_empty() || !done.error.is_empty() {
                record(state, None, &PeerIp(None), &done);
            }
            return;
        }
        tokio::time::sleep(RETRY).await;
    }
}

fn record(state: &State, who: Option<&Identity>, ip: &PeerIp, done: &CleanRun) {
    let detail = if done.error.is_empty() {
        format!(
            "freed {} MB: {} images, {} containers, {} MB of build cache",
            done.freed >> 20,
            done.images,
            done.containers,
            done.build_cache >> 20
        )
    } else {
        done.error.clone()
    };
    let result = if done.error.is_empty() {
        "ok"
    } else {
        "failed"
    };
    crate::accounts::record(state, who, ip, "server.clean", "server", result, &detail);
}

// ---- the API --------------------------------------------------------------------------------

pub fn status(state: &State) -> CleanStatus {
    let auto = auto_on(state);
    CleanStatus {
        auto,
        next_at: auto.then(|| next_daily(state.now())),
        running: state.clean_gate.try_read().is_err(),
        progress: state
            .clean_progress
            .lock()
            .unwrap()
            .as_ref()
            .map(|(p, since)| CleanProgress {
                secs: since.elapsed().as_secs(),
                ..p.clone()
            }),
        last: state
            .store
            .meta_get(META_LAST)
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str(&t).ok()),
    }
}

fn docker_error(e: DockerError) -> Response<ApiBody> {
    let c = match e {
        DockerError::Unavailable(_) => code::DOCKER_UNAVAILABLE,
        _ => code::INTERNAL,
    };
    error_for(ErrorBody::new(c, e.to_string()))
}

/// `GET /v1/server/clean/plan`: what can go right now. Changes nothing.
pub async fn plan_response(state: &State) -> Response<ApiBody> {
    match facts(state).await {
        Ok(f) => json(
            StatusCode::OK,
            &CleanPlanResponse {
                plan: plan(&f, state.now()),
                status: status(state),
            },
        ),
        Err(e) => docker_error(e),
    }
}

/// `PUT /v1/server/clean`: the daily run on or off.
pub async fn set_auto(
    state: &State,
    who: &Identity,
    ip: &PeerIp,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    let body = match read_json::<CleanAutoRequest>(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if let Err(e) = state
        .store
        .meta_set(META_AUTO, if body.auto { "1" } else { "0" })
    {
        return error_for(ErrorBody::new(code::INTERNAL, e.to_string()));
    }
    state.clean_wake.notify_one();
    let detail = if body.auto { "on" } else { "off" };
    crate::accounts::record(
        state,
        Some(who),
        ip,
        "server.clean-daily",
        "server",
        "ok",
        detail,
    );
    json(StatusCode::OK, &status(state))
}

/// `POST /v1/server/clean`: start a run and answer at once (202); `GET` says when it is over.
pub async fn start(
    state: &Arc<State>,
    who: &Identity,
    ip: &PeerIp,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    let body = match read_json::<CleanRequest>(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if body == CleanRequest::default() {
        return error_for(ErrorBody::new(code::BAD_REQUEST, "nothing was picked"));
    }
    let alone = match alone(state) {
        Ok(a) => a,
        Err(e) => return error_for(e),
    };
    let answer = status(state);
    let (state, who, ip) = (state.clone(), who.clone(), ip.clone());
    tokio::spawn(async move {
        let done = run(&state, &Pick::Chosen(body), &who.username, alone).await;
        record(&state, Some(&who), &ip, &done);
    });
    json(StatusCode::ACCEPTED, &answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_daily_run_is_at_four_on_the_servers_clock_and_always_ahead() {
        // whole days apart (an hour more or less when summer time changes)
        let mut t = next_daily(1_800_000_000);
        for _ in 0..400 {
            let n = next_daily(t);
            assert!((82_800..=90_000).contains(&(n - t)), "{t} -> {n}");
            assert_eq!(next_daily(n - 1), n);
            t = n;
        }
    }

    #[test]
    fn an_images_name_is_the_same_however_it_is_written() {
        for r in [
            "postgres",
            "postgres:16",
            "docker.io/library/postgres:16",
            "docker.io/postgres@sha256:abc",
            "postgres:16@sha256:abc",
        ] {
            assert_eq!(repo(r), "postgres", "{r}");
        }
        assert_eq!(repo("localhost:5000/x/shop:1"), "localhost:5000/x/shop");
    }
}
