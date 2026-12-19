//! The HTTP side of backups (admin only): settings, listing, and the three long operations
//! (a backup run, a verify, a restore), which run as jobs the client polls.

use std::future::Future;
use std::sync::Arc;

use crabploy_types::{
    code, BackupConfig, BackupRunRequest, BackupVerifyRequest, ErrorBody, JobStarted, JobStatus,
    RestoreRequest,
};
use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode};

use crate::accounts::{self, Identity, PeerIp};
use crate::api::{error, error_for, json, read_json, ApiBody};
use crate::backup::{self, Progress};
use crate::state::{JobState, State};
use crate::util::random_hex;

pub async fn list(state: &Arc<State>) -> Response<ApiBody> {
    json(StatusCode::OK, &backup::list(state).await)
}

/// Save the storage settings after proving they work (list, write, read back, delete).
pub async fn put_config(
    state: Arc<State>,
    who: &Identity,
    ip: &PeerIp,
    req: Request<Incoming>,
) -> Response<ApiBody> {
    let mut cfg: BackupConfig = match read_json(req).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    if let Err(m) = cfg
        .validate()
        .and_then(|_| crate::crypto::check_recipients(&cfg.recipients))
    {
        return error_for(ErrorBody::new(code::BAD_REQUEST, m));
    }
    // keep the stored secret when the client sends the redacted one back unchanged
    if let Some(old) = backup::load_config(&state.store) {
        if cfg.secret_key == old.redacted().secret_key {
            cfg.secret_key = old.secret_key;
        }
    }
    let notes = match backup::probe(&cfg).await {
        Ok(n) => n,
        Err(m) => {
            accounts::record(&state, Some(who), ip, "backup-config", "", "failed", &m);
            let hint = match region_hint(&m) {
                Some(r) => format!("The storage wants region {r}: run `crabploy backup init` again with --region {r}."),
                None => "Check the endpoint, bucket and keys. The key needs permission to list, write and delete objects in the bucket.".to_owned(),
            };
            return error_for(
                ErrorBody::new(
                    code::BAD_REQUEST,
                    format!("the storage settings do not work: {m}"),
                )
                .hint(hint),
            );
        }
    };
    if let Err(m) = backup::save_config(&state.store, &cfg) {
        return error_for(ErrorBody::new(code::INTERNAL, m));
    }
    state.backup_wake.notify_one();
    accounts::record(
        &state,
        Some(who),
        ip,
        "backup-config",
        &cfg.bucket,
        "ok",
        "",
    );
    json(
        StatusCode::OK,
        &crabploy_types::BackupConfigSaved { ok: true, notes },
    )
}

enum Outcome {
    Backup(crabploy_types::BackupRunResponse),
    Verify(crabploy_types::BackupVerifyResponse),
    Restore(crabploy_types::RestoreResponse),
}

/// Start `work` as the one running job, or say that another is still running.
fn start_job<F, Fut>(state: &Arc<State>, kind: &str, work: F) -> Response<ApiBody>
where
    F: FnOnce(Arc<State>, Progress) -> Fut + Send + 'static,
    Fut: Future<Output = Result<Outcome, String>> + Send + 'static,
{
    let id = format!("j_{}", random_hex(6));
    {
        let mut g = state.job.lock().expect("job lock");
        if g.as_ref().is_some_and(|j| j.running) {
            return error_for(
                ErrorBody::new(
                    code::CONFLICT,
                    "a backup, verify or restore is already running",
                )
                .hint("Wait for it to finish (`crabploy backup ls` shows the state)."),
            );
        }
        *g = Some(JobState {
            id: id.clone(),
            kind: kind.to_owned(),
            running: true,
            progress: vec![],
            error: None,
            backup: None,
            verify: None,
            restore: None,
        });
    }
    let st = state.clone();
    let job_id = id.clone();
    let progress = Progress(Box::new({
        let st = state.clone();
        let id = id.clone();
        move |line| {
            if let Ok(mut g) = st.job.lock() {
                if let Some(j) = g.as_mut().filter(|j| j.id == id) {
                    j.progress.push(line);
                }
            }
        }
    }));
    tokio::spawn(async move {
        let res = work(st.clone(), progress).await;
        if let Ok(mut g) = st.job.lock() {
            if let Some(j) = g.as_mut().filter(|j| j.id == job_id) {
                j.running = false;
                match res {
                    Ok(Outcome::Backup(r)) => j.backup = Some(r),
                    Ok(Outcome::Verify(r)) => j.verify = Some(r),
                    Ok(Outcome::Restore(r)) => j.restore = Some(r),
                    Err(e) => j.error = Some(e),
                }
            }
        }
    });
    json(StatusCode::ACCEPTED, &JobStarted { job: id })
}

pub async fn start_run(state: &Arc<State>, req: Request<Incoming>) -> Response<ApiBody> {
    let body: BackupRunRequest = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if !matches!(body.scope.as_str(), "" | "all" | "state" | "data") {
        return error_for(ErrorBody::new(
            code::BAD_REQUEST,
            "scope must be all, state or data",
        ));
    }
    start_job(state, "backup", move |st, p| async move {
        backup::run_backup(&st, &body.scope, body.app.as_deref(), &p)
            .await
            .map(Outcome::Backup)
    })
}

pub async fn start_verify(state: &Arc<State>, req: Request<Incoming>) -> Response<ApiBody> {
    let body: BackupVerifyRequest = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if let Err(m) = crate::crypto::parse_identity(&body.identity) {
        return error_for(ErrorBody::new(code::BAD_REQUEST, m));
    }
    start_job(state, "verify", move |st, p| async move {
        backup::run_verify(&st, &body.identity, &p)
            .await
            .map(Outcome::Verify)
    })
}

pub async fn start_restore(state: &Arc<State>, req: Request<Incoming>) -> Response<ApiBody> {
    let body: RestoreRequest = match read_json(req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if let Err(m) = crate::crypto::parse_identity(&body.identity) {
        return error_for(ErrorBody::new(code::BAD_REQUEST, m));
    }
    if body.all == body.app.is_some() {
        return error_for(ErrorBody::new(
            code::BAD_REQUEST,
            "give either an app name or all, not both and not neither",
        ));
    }
    start_job(state, "restore", move |st, p| async move {
        backup::run_restore(&st, &body, &p)
            .await
            .map(Outcome::Restore)
    })
}

pub fn job(state: &State, id: &str) -> Response<ApiBody> {
    let g = state.job.lock().expect("job lock");
    match g.as_ref().filter(|j| j.id == id) {
        Some(j) => {
            let (ok, err) = if j.running {
                (None, None)
            } else if let Some(e) = &j.error {
                (Some(false), Some(e.clone()))
            } else {
                let ok = j
                    .backup
                    .as_ref()
                    .map(|b| b.ok)
                    .or_else(|| j.verify.as_ref().map(|v| v.ok))
                    .or_else(|| j.restore.as_ref().map(|r| r.ok))
                    .unwrap_or(false);
                (Some(ok), None)
            };
            json(
                StatusCode::OK,
                &JobStatus {
                    id: j.id.clone(),
                    kind: j.kind.clone(),
                    running: j.running,
                    progress: j.progress.clone(),
                    ok,
                    error: err,
                    backup: j.backup.clone(),
                    verify: j.verify.clone(),
                    restore: j.restore.clone(),
                },
            )
        }
        None => error(
            StatusCode::NOT_FOUND,
            ErrorBody::new(
                code::NOT_FOUND,
                "no such job (the daemon keeps only the latest one)",
            ),
        ),
    }
}

/// The region an S3 server asks for when the request was signed for another one, read from its
/// error ("... the region 'auto' is wrong; expecting 'us-east-1'"). Quotes may come HTML-escaped.
fn region_hint(message: &str) -> Option<String> {
    let m = message.replace("&#39;", "'").replace("&quot;", "\"");
    let lower = m.to_ascii_lowercase();
    if !lower.contains("region") {
        return None;
    }
    let at = lower.find("expecting")? + "expecting".len();
    let rest = m[at..].trim_start().trim_start_matches(['\'', '"']);
    let region: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    (!region.is_empty()).then_some(region)
}

#[cfg(test)]
mod region_hint_tests {
    use super::region_hint;

    #[test]
    fn reads_the_region_the_storage_expects() {
        let m = "list the bucket: storage answered 400 Bad Request AuthorizationQueryParametersError: Error parsing the X-Amz-Credential parameter; the region &#39;auto&#39; is wrong; expecting &#39;us-east-1&#39;";
        assert_eq!(region_hint(m).as_deref(), Some("us-east-1"));
        assert_eq!(
            region_hint("the region 'auto' is wrong; expecting 'eu-west-2'").as_deref(),
            Some("eu-west-2")
        );
        assert_eq!(
            region_hint("cannot reach the storage endpoint: client error (Connect)"),
            None
        );
    }
}
