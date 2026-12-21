//! Previews: the code that deletes an app (shared by `destroy` and `cleanup`), the cleanup that
//! removes expired previews, and the scheduler that runs it when the earliest one is due.
//!
//! `cleanup` is one function that takes the current time as an argument. The scheduler, the
//! `POST /v1/cleanup` route and the tests all call it, so a dry run reports exactly what the
//! timer deletes and tests never need to sleep.

use std::sync::Arc;
use std::time::Duration;

use crabploy_types::{app_network_name, parse_volume, volume_name, CleanupItem, CleanupResponse};

use crate::state::State;
use crate::store::{due_previews, AppRow};
use crate::util::{now_secs, rfc3339};

/// Remove one app: its route and certificate, its containers, its volumes, its records, and the
/// private network when it was the last service of a multi-service app. The caller holds the
/// per-app lock and has already decided that removal is allowed.
pub async fn destroy_app(state: &Arc<State>, row: &AppRow) -> Result<(), String> {
    let app = row.spec.name.as_str();
    for c in row.spec.claims() {
        state.router.unset_route(&c.host, &c.prefix);
        // The certificate goes with the host, once no other service still answers on it.
        if !state.router.is_known_host(&c.host) {
            state.certs.remove(&c.host);
        }
    }
    let mut containers: Vec<String> = Vec::new();
    for (label, value) in [
        (crate::docker::LABEL_APP_ID, row.id.as_str()),
        (crate::docker::LABEL_APP, row.storage_key.as_str()),
    ] {
        if let Ok(list) = state.docker.list_by_label(label, Some(value)).await {
            for c in list {
                if !containers.contains(&c.id) {
                    containers.push(c.id);
                }
            }
        }
    }
    for c in containers {
        let _ = state.docker.stop(&c, 5).await;
        let _ = state.docker.remove(&c).await;
    }
    // an app's own server envs go with it (keyed by the root id); a preview only borrowed its parent's
    if row.spec.preview.is_empty() {
        let _ = state.store.env_delete_app(&row.spec.id);
    }
    // the images the server built for it, and the log of its last build
    crate::build::remove_all(state, app).await;
    // volumes go with the app: this and `cleanup` are the only places that remove them
    for v in &row.spec.volumes {
        if let Ok((name, _, _)) = parse_volume(v) {
            let _ = state
                .docker
                .remove_volume(&volume_name(&row.storage_key, &name))
                .await;
        }
    }
    let deleted = state.store.delete_app(app).map_err(|e| e.to_string());
    crate::preview_gate::sync(state);
    // the last service of a multi-service app takes its private network with it
    if !row.spec.group.is_empty()
        && state
            .store
            .list_group(&row.spec.group)
            .map(|l| l.is_empty())
            .unwrap_or(false)
    {
        let _ = state
            .docker
            .remove_network(&app_network_name(&row.spec))
            .await;
    }
    deleted.map(|_| ())
}

/// Remove every preview that is due at `now`, or with `dry_run` only report them. Anything that
/// is not labeled as a preview is never touched. A preview that is being deployed right now is
/// skipped (and not reported as removed); the next run gets it.
pub async fn cleanup(
    state: &Arc<State>,
    now: i64,
    dry_run: bool,
) -> Result<CleanupResponse, String> {
    let rows = state.store.list_previews().map_err(|e| e.to_string())?;
    let mut previews = Vec::new();
    for row in due_previews(&rows, now) {
        let item = CleanupItem {
            name: row.spec.name.clone(),
            group: row.spec.group.clone(),
            preview: row.spec.preview.clone(),
            expired_at: rfc3339(row.preview_expiry().unwrap_or(now)),
        };
        if dry_run {
            previews.push(item);
            continue;
        }
        let Some(_guard) = state.try_lock_app(&row.spec.name) else {
            continue;
        };
        if destroy_app(state, row).await.is_ok() {
            previews.push(item);
        }
    }
    Ok(CleanupResponse { dry_run, previews })
}

/// The earliest moment a preview expires, if there are any.
pub fn next_expiry(state: &State) -> Option<i64> {
    state
        .store
        .list_previews()
        .ok()?
        .iter()
        .filter_map(|r| r.preview_expiry())
        .min()
}

/// Sleep until the earliest preview is due, delete what is due, and sleep again. A deploy of a
/// preview calls `State::preview_wake` so a new or moved expiry re-arms the timer. There is no
/// polling: with no previews it waits for a wake-up and uses no CPU.
pub async fn scheduler(state: Arc<State>) {
    loop {
        match next_expiry(&state) {
            Some(at) => {
                let wait = (at - now_secs()).max(0) as u64;
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(wait)) => {
                        if let Ok(done) = cleanup(&state, now_secs(), false).await {
                            for p in &done.previews {
                                eprintln!("preview {} expired and was removed", p.name);
                            }
                        }
                        // do not spin if something due could not be removed this time
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                    _ = state.preview_wake.notified() => {}
                }
            }
            None => state.preview_wake.notified().await,
        }
    }
}
