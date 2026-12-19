//! Failure alerts (ADR 0042): when something breaks, the Owner and Admins hear about it once,
//! and once more when it is fixed. Never about success.
//!
//! - Every problem has a key (`deploy:shop`, `disk`, `cert:shop.example.com`). The first time it
//!   is seen it is opened (table `alerts`) and the people are told; while it stays open, seeing
//!   it again tells nobody. When it recovers it is closed, and the people who were told get one
//!   "recovered" message.
//! - The problems: a deploy that failed (CLI or GitHub push; the previous version kept serving),
//!   an app that is down or keeps restarting, a backup that failed or is overdue, a disk almost
//!   full, an HTTPS certificate that does not renew, and an upgrade that was rolled back.
//! - One internal list of events, and one list of senders. Email is the first sender; Slack or
//!   Discord can be added next to it without touching the places that raise problems.
//! - At most [`HOURLY_BUDGET`] messages an hour. A problem that could not be told yet stays open
//!   and un-notified, and the watcher tells it later (also when email is set up after it began).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use crate::state::State;

/// Messages per hour, all problems together.
pub const HOURLY_BUDGET: u32 = 20;
/// How often the watcher looks at apps, the disk, backups and certificates.
pub const WATCH_EVERY: Duration = Duration::from_secs(60);
/// The disk is "almost full" at this share used, and fine again below the second.
const DISK_FULL: f64 = 0.90;
const DISK_OK: f64 = 0.85;

/// What kind of problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    DeployFailed,
    AppDown,
    AppRestarting,
    BackupFailed,
    BackupOverdue,
    DiskFull,
    CertFailed,
    UpgradeRolledBack,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::DeployFailed => "deploy-failed",
            Kind::AppDown => "app-down",
            Kind::AppRestarting => "app-restarting",
            Kind::BackupFailed => "backup-failed",
            Kind::BackupOverdue => "backup-overdue",
            Kind::DiskFull => "disk-full",
            Kind::CertFailed => "cert-failed",
            Kind::UpgradeRolledBack => "upgrade-rolled-back",
        }
    }
}

/// One thing to tell people.
#[derive(Debug, Clone)]
pub struct Event {
    pub kind: String,
    pub subject: String,
    pub detail: String,
    /// The problem is over.
    pub recovered: bool,
}

/// Where events go. Email first; more senders sit next to it.
type Sender = fn(&Arc<State>, &Event) -> bool;
const SENDERS: &[Sender] = &[email_sender];

/// Tell every sender. True when at least one delivered (or queued) it.
fn deliver(state: &Arc<State>, ev: &Event) -> bool {
    let mut any = false;
    for s in SENDERS {
        any |= s(state, ev);
    }
    any
}

/// The people who get alerts: Owners and Admins who did not turn them off.
pub fn recipients(state: &State) -> Vec<String> {
    state
        .store
        .list_users()
        .unwrap_or_default()
        .into_iter()
        .filter(|u| {
            matches!(
                u.role,
                crabploy_types::Role::Owner | crabploy_types::Role::Admin
            ) && !u.alerts_off
        })
        .map(|u| u.username)
        .collect()
}

fn email_sender(state: &Arc<State>, ev: &Event) -> bool {
    if !crate::notify::email_on(state) {
        return false;
    }
    let to = recipients(state);
    if to.is_empty() {
        return false;
    }
    let host = &state.cfg.host;
    let dashboard = crate::oidc::base_for(&state.cfg);
    for addr in &to {
        let mut paragraphs = vec![ev.detail.clone()];
        if !ev.recovered {
            paragraphs.push("You get one email per problem, and one when it is over.".into());
        }
        let msg = crate::mail::compose(
            addr,
            &format!("[{host}] {}", ev.subject),
            &ev.subject,
            &paragraphs,
            Some(crate::mail::Action {
                label: "Open the dashboard",
                url: &dashboard,
            }),
            &format!(
                "Alert from your Crabploy server{}. Turn alerts off for yourself under Your account.",
                crate::notify::at_host(host)
            ),
        );
        crate::notify::send(state, msg, "alert");
    }
    true
}

/// Take one message from this hour's budget.
fn spend(state: &State) -> bool {
    let hour = state.now() / 3600;
    let mut b = state.alert_budget.lock().expect("alert budget");
    if b.0 != hour {
        *b = (hour, 0);
    }
    if b.1 >= HOURLY_BUDGET {
        return false;
    }
    b.1 += 1;
    true
}

fn shorten(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}

/// A problem is happening. The people hear about it the first time only.
pub fn problem(state: &Arc<State>, key: &str, kind: Kind, subject: &str, detail: &str) {
    let detail = shorten(detail, 800);
    let now = state.now();
    let new = match state
        .store
        .alert_open(key, kind.name(), subject, &detail, now)
    {
        Ok(n) => n,
        Err(e) => {
            eprintln!("crabployd: could not record the problem {key}: {e}");
            return;
        }
    };
    if new {
        let _ = state.store.add_audit(
            "crabployd",
            None,
            "alert",
            key,
            "failed",
            &format!("{subject}: {detail}"),
            None,
        );
        tell(state, key, kind.name(), subject, &detail);
    }
}

fn tell(state: &Arc<State>, key: &str, kind: &str, subject: &str, detail: &str) {
    if !crate::notify::email_on(state) || recipients(state).is_empty() || !spend(state) {
        return;
    }
    let ev = Event {
        kind: kind.to_owned(),
        subject: subject.to_owned(),
        detail: detail.to_owned(),
        recovered: false,
    };
    if deliver(state, &ev) {
        let _ = state.store.alert_notified(key, state.now());
    }
}

/// The problem is over. Whoever heard about it hears that too.
pub fn recovered(state: &Arc<State>, key: &str, subject: &str, detail: &str) {
    let Ok(Some(row)) = state.store.alert_close(key) else {
        return;
    };
    let _ = state
        .store
        .add_audit("crabployd", None, "alert", key, "ok", subject, None);
    if row.notified_at.is_none() || !spend(state) {
        return;
    }
    deliver(
        state,
        &Event {
            kind: row.kind,
            subject: subject.to_owned(),
            detail: detail.to_owned(),
            recovered: true,
        },
    );
}

/// Something that happened once and is already over (an upgrade that was rolled back): one
/// message, nothing left open.
pub fn once(state: &Arc<State>, key: &str, kind: Kind, subject: &str, detail: &str) {
    problem(state, key, kind, subject, detail);
    let _ = state.store.alert_close(key);
}

// ---------------------------------------------------------------------------------------------
// The places that raise problems call these
// ---------------------------------------------------------------------------------------------

/// After a deploy of a real app (previews report on their pull request instead).
pub fn deploy_result(state: &Arc<State>, app: &str, preview: bool, failed: Option<&str>) {
    if preview {
        return;
    }
    let key = format!("deploy:{app}");
    match failed {
        Some(why) => problem(
            state,
            &key,
            Kind::DeployFailed,
            &format!("Deploy of {app} failed"),
            &format!(
                "{}{} Nothing was switched: the version that was running keeps serving.",
                why.trim_end(),
                if why.trim_end().ends_with(['.', '!', '?']) {
                    ""
                } else {
                    "."
                }
            ),
        ),
        None => recovered(
            state,
            &key,
            &format!("{app} deploys again"),
            &format!("The latest deploy of {app} is live."),
        ),
    }
}

/// After a scheduled backup run.
pub fn backup_result(state: &Arc<State>, failed: Option<&str>) {
    match failed {
        Some(why) => problem(
            state,
            "backup",
            Kind::BackupFailed,
            "A backup failed",
            &format!("The scheduled backup did not finish: {why}. It is tried again in an hour."),
        ),
        None => {
            recovered(
                state,
                "backup",
                "Backups work again",
                "The latest scheduled backup finished.",
            );
            recovered(
                state,
                "backup-overdue",
                "Backups are on time again",
                "The latest scheduled backup finished.",
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The watcher: what nobody calls in about
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct Seen {
    /// Per app: checks in a row its container was not running.
    down: HashMap<String, u32>,
    /// Per app: Docker's restart count, and when it last went up.
    restarts: HashMap<String, (i64, i64)>,
    /// Per app: restarts counted inside the current window.
    restart_window: HashMap<String, (i64, u32)>,
}

/// Look every minute at the apps, the disk, backups and certificates.
pub async fn watch(state: Arc<State>) {
    let mut seen = Seen::default();
    let mut tick = tokio::time::interval(WATCH_EVERY);
    tick.tick().await;
    loop {
        tick.tick().await;
        check_once(&state, &mut seen).await;
    }
}

async fn check_once(state: &Arc<State>, seen: &mut Seen) {
    check_apps(state, seen).await;
    check_disk(state);
    check_backup_overdue(state);
    check_certs(state);
    // problems that could not be told yet (no email then, or over the hourly budget)
    if crate::notify::email_on(state) {
        for row in state.store.alerts_open().unwrap_or_default() {
            if row.notified_at.is_none() {
                tell(state, &row.key, &row.kind, &row.subject, &row.detail);
            }
        }
    }
}

/// An app is down after two checks in a row with its container stopped, and "keeps
/// restarting" after 3 restarts within 10 minutes. Both recover when it runs steadily again.
async fn check_apps(state: &Arc<State>, seen: &mut Seen) {
    let now = state.now();
    let apps = state.store.list_apps().unwrap_or_default();
    let names: std::collections::HashSet<String> =
        apps.iter().map(|a| a.spec.name.clone()).collect();
    seen.down.retain(|k, _| names.contains(k));
    seen.restarts.retain(|k, _| names.contains(k));
    seen.restart_window.retain(|k, _| names.contains(k));
    for app in apps {
        let name = app.spec.name.clone();
        if !app.spec.preview.is_empty() {
            continue;
        }
        let Some(d) = app
            .live_deploy
            .as_ref()
            .and_then(|id| state.store.get_deploy(id).ok().flatten())
        else {
            continue;
        };
        let Some(container) = d.container.as_deref() else {
            continue;
        };
        // a deploy or restart of this app in progress is not an outage
        if state.is_deploying(&name) {
            continue;
        }
        let network = crabploy_types::network_name(&app.spec.group);
        let Ok(info) = state.docker.inspect(container, &network).await else {
            // Docker itself is not answering: not this app's problem
            continue;
        };
        let running = info.as_ref().is_some_and(|i| i.running && !i.restarting);
        let down_key = format!("down:{name}");
        if running {
            seen.down.remove(&name);
            recovered(
                state,
                &down_key,
                &format!("{name} is up again"),
                &format!("{name} is running again."),
            );
        } else {
            let n = seen.down.entry(name.clone()).or_insert(0);
            *n += 1;
            if *n >= 2 {
                let why = match &info {
                    None => "Its container is gone.".to_owned(),
                    Some(i) => format!(
                        "Its container is {} (exit code {}).",
                        if i.status.is_empty() {
                            "stopped"
                        } else {
                            &i.status
                        },
                        i.exit_code
                    ),
                };
                problem(
                    state,
                    &down_key,
                    Kind::AppDown,
                    &format!("{name} is down"),
                    &format!("{name} is not running. {why} `crabploy logs {name}` shows why; `crabploy restart {name}` starts it again."),
                );
            }
        }
        if let Some(i) = &info {
            let restart_key = format!("restarts:{name}");
            let (last_count, last_up) =
                *seen.restarts.get(&name).unwrap_or(&(i.restart_count, now));
            if i.restart_count > last_count {
                let w = seen.restart_window.entry(name.clone()).or_insert((now, 0));
                if now - w.0 > 600 {
                    *w = (now, 0);
                }
                w.1 += (i.restart_count - last_count) as u32;
                seen.restarts.insert(name.clone(), (i.restart_count, now));
                if w.1 >= 3 {
                    problem(
                        state,
                        &restart_key,
                        Kind::AppRestarting,
                        &format!("{name} keeps restarting"),
                        &format!("{name} crashed and was restarted {} times in the last 10 minutes. `crabploy logs {name}` shows why.", w.1),
                    );
                }
            } else {
                seen.restarts
                    .insert(name.clone(), (i.restart_count, last_up));
                if running && now - last_up >= 600 {
                    seen.restart_window.remove(&name);
                    recovered(
                        state,
                        &restart_key,
                        &format!("{name} is steady again"),
                        &format!("{name} has run for 10 minutes without a restart."),
                    );
                }
            }
        }
    }
}

fn check_disk(state: &Arc<State>) {
    let Some((used, total)) = crate::metrics::disk_usage(&state.cfg.data_dir) else {
        return;
    };
    if total == 0 {
        return;
    }
    let share = used as f64 / total as f64;
    let gb = |b: u64| format!("{:.1} GB", b as f64 / 1e9);
    if share >= DISK_FULL {
        problem(
            state,
            "disk",
            Kind::DiskFull,
            "The disk is almost full",
            &format!(
                "{} of {} is used ({:.0}%). Deploys and backups fail when it is full. `crabploy cleanup` removes old previews; old images and build caches can go too.",
                gb(used),
                gb(total),
                share * 100.0
            ),
        );
    } else if share < DISK_OK {
        recovered(
            state,
            "disk",
            "The disk has room again",
            &format!(
                "{} of {} is used ({:.0}%).",
                gb(used),
                gb(total),
                share * 100.0
            ),
        );
    }
}

fn check_backup_overdue(state: &Arc<State>) {
    let Some(cfg) = crate::backup::load_config(&state.store) else {
        let _ = state.store.alert_close("backup-overdue");
        return;
    };
    let now = state.now();
    let last_ok = crate::backup::last_ok(&state.store);
    let interval = cfg.interval_hours.max(1) as i64 * 3600;
    // the first run of a new setup is due a minute after saving; give it a day like any other
    let Some(since) = last_ok.or_else(|| crate::backup::configured_at(&state.store)) else {
        return;
    };
    if now - since > 2 * interval + 3600 {
        let hours = (now - since) / 3600;
        problem(
            state,
            "backup-overdue",
            Kind::BackupOverdue,
            "Backups are overdue",
            &format!(
                "No backup has finished for {hours} hours (one is due every {} hours). `crabploy backup status` shows the last error.",
                cfg.interval_hours
            ),
        );
    }
}

/// A certificate this server already had and cannot renew, after a few tries. A new domain
/// whose DNS is not pointed here yet is not an alert: the deploy and `crabploy status` say so.
fn check_certs(state: &Arc<State>) {
    let Some(board) = state.cert_board.get() else {
        return;
    };
    let snap = board.snapshot();
    let mut failing = std::collections::HashSet::new();
    for h in &snap.hosts {
        if let crabploy_proxy::acme::CertState::Failing {
            failures, error, ..
        } = &h.state
        {
            if *failures >= 3 && state.certs.get(&h.host).is_some() {
                failing.insert(h.host.clone());
                problem(
                    state,
                    &format!("cert:{}", h.host),
                    Kind::CertFailed,
                    &format!("The HTTPS certificate of {} does not renew", h.host),
                    &format!(
                        "Renewing it failed {failures} times: {}. The current certificate keeps working until it expires. Check that the domain still points at this server.",
                        shorten(error, 300)
                    ),
                );
            }
        }
    }
    for row in state.store.alerts_open().unwrap_or_default() {
        if let Some(host) = row.key.strip_prefix("cert:") {
            if !failing.contains(host) {
                recovered(
                    state,
                    &row.key,
                    &format!("The certificate of {host} renewed"),
                    &format!("{host} has a fresh HTTPS certificate."),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_details_are_cut() {
        assert_eq!(shorten("  short ", 10), "short");
        assert_eq!(shorten("abcdef", 3), "abc…");
    }
}
