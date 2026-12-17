//! `crabploy backup ...` and `crabploy restore`: off-server encrypted backups (ADR 0026).
//!
//! The key pair is made here, on your machine: the server only ever gets the public key. The
//! secret identity file is yours to keep; commands that need it read it from the file you name and
//! send it to the server for the length of one job only.

use std::path::Path;
use std::time::Duration;

use age::secrecy::ExposeSecret;
use crabploy_types::{
    exit, BackupConfig, BackupList, BackupRunRequest, BackupVerifyRequest, Done, JobStarted,
    JobStatus, RestoreRequest,
};
use hyper::Method;

use crate::cfg::{self, Store};
use crate::cli::{BackupAction, BackupInitArgs, Cli, RestoreArgs};
use crate::http::{Api, ApiError};
use crate::output::{exit_code_for, Out};

fn api_failure(out: &Out, e: ApiError) -> i32 {
    match e {
        ApiError::Unreachable(m) => out.fail(
            "unreachable",
            format!("cannot reach the server: {m}"),
            Some("Check the server URL (`crabploy profiles`) and your network."),
        ),
        ApiError::Server { error, .. } => {
            out.error(&error);
            exit_code_for(&error.code)
        }
        ApiError::Other(m) => out.fail(crabploy_types::code::INTERNAL, m, None),
    }
}

fn target(cli: &Cli, out: &Out, store: &Store) -> Result<(cfg::Target, Api), i32> {
    match cfg::resolve(store, &cli.selection(None)) {
        Ok(t) => {
            let api = Api::new(&t.server, &t.token);
            Ok((t, api))
        }
        Err(cfg::ResolveError::Other(m)) => Err(out.fail("usage", m, None)),
        Err(e) => Err(out.fail(crabploy_types::code::UNAUTHORIZED, e.to_string(), None)),
    }
}

fn fmt_time(secs: i64) -> String {
    // 2026-12-18T03:00:00Z
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{mo:02}-{d:02} {:02}:{:02} UTC",
        rem / 3600,
        (rem % 3600) / 60
    )
}

fn human_size(n: u64) -> String {
    const U: [&str; 4] = ["B", "KB", "MB", "GB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

/// Poll a job until it ends, printing its progress lines as they appear.
async fn wait_job(out: &Out, api: &Api, id: &str) -> Result<JobStatus, ApiError> {
    let mut seen = 0usize;
    loop {
        let st: JobStatus = api
            .json::<JobStatus>(Method::GET, &format!("/v1/jobs/{id}"), None::<&()>)
            .await?;
        for l in st.progress.iter().skip(seen) {
            if !out.json {
                eprintln!("-> {l}");
            }
        }
        seen = st.progress.len();
        if !st.running {
            return Ok(st);
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn run_and_wait(
    out: &Out,
    api: &Api,
    path: &str,
    body: &impl serde::Serialize,
) -> Result<JobStatus, ApiError> {
    let started: JobStarted = api.json(Method::POST, path, Some(body)).await?;
    wait_job(out, api, &started.job).await
}

fn read_identity(path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read the identity file {}: {e}", path.display()))?;
    if !text.contains("AGE-SECRET-KEY-") {
        return Err(format!(
            "{} is not an age identity file (it has no AGE-SECRET-KEY-1... line)",
            path.display()
        ));
    }
    Ok(text)
}

fn host_of(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    rest.split(['/', ':']).next().unwrap_or("server").to_owned()
}

fn new_identity(path: &Path) -> Result<String, String> {
    if path.exists() {
        return Err(format!(
            "{} already exists. Use --identity-file to name a different file, or --reuse-identity to use that key.",
            path.display()
        ));
    }
    #[allow(deprecated)]
    let id = age::x25519::Identity::generate();
    let public = id.to_public().to_string();
    let text = format!(
        "# crabploy backup identity: keep this file safe, you need it to restore.\n# It also works with the standard `age` tool: age -d -i <this file> <backup>\n# public key: {public}\n{}\n",
        id.to_string().expose_secret()
    );
    // 0600 from the moment the file exists: no window in which another user could read it
    {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o
            .open(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        f.write_all(text.as_bytes())
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(public)
}

fn public_from_identity(text: &str) -> Result<String, String> {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("AGE-SECRET-KEY-"))
        .ok_or("no AGE-SECRET-KEY-1... line")?;
    #[allow(deprecated)]
    let id: age::x25519::Identity = line
        .parse()
        .map_err(|e: &str| format!("cannot read the identity: {e}"))?;
    Ok(id.to_public().to_string())
}

pub async fn backup(cli: &Cli, out: &Out, store: &Store, action: &BackupAction) -> i32 {
    let (t, api) = match target(cli, out, store) {
        Ok(x) => x,
        Err(c) => return c,
    };
    match action {
        BackupAction::Init(a) => init(out, &api, &t, a).await,
        BackupAction::Now {
            state_only,
            data_only,
            app,
        } => {
            let scope = match (state_only, data_only) {
                (true, true) => {
                    return out.fail(
                        "usage",
                        "use only one of --state-only and --data-only",
                        None,
                    )
                }
                (true, false) => "state",
                (false, true) => "data",
                _ => "all",
            };
            let req = BackupRunRequest {
                scope: scope.into(),
                app: app.clone(),
            };
            match run_and_wait(out, &api, "/v1/backups/run", &req).await {
                Ok(st) => report_run(out, &st),
                Err(e) => api_failure(out, e),
            }
        }
        BackupAction::Ls => match api
            .json::<BackupList>(Method::GET, "/v1/backups", None::<&()>)
            .await
        {
            Ok(l) => {
                if out.json {
                    out.json_value(&l);
                    return exit::OK;
                }
                if !l.configured {
                    println!("Backups are not set up. Run `crabploy backup init` (see the recovery guide).");
                    return exit::OK;
                }
                if let Some(c) = &l.config {
                    println!(
                        "storage: {} bucket {} prefix {:?}, every {} h, keeping {} daily and {} weekly",
                        c.endpoint, c.bucket, c.norm_prefix(), c.interval_hours, c.keep_daily, c.keep_weekly
                    );
                }
                match l.last_ok {
                    Some(t) => println!("last successful run: {}", fmt_time(t)),
                    None => println!("no successful run yet"),
                }
                if let Some(e) = &l.last_error {
                    println!("last problem: {e}");
                }
                if let Some(n) = l.next_at {
                    println!("next run: {}", fmt_time(n));
                }
                println!();
                println!(
                    "{:<20} {:<7} {:<24} {:>10}  OBJECT",
                    "WHEN", "KIND", "WHAT", "SIZE"
                );
                for o in &l.objects {
                    let what = if o.kind == "state" {
                        "server state".to_owned()
                    } else {
                        format!("{} ({})", o.app, o.engine)
                    };
                    println!(
                        "{:<20} {:<7} {:<24} {:>10}  {}",
                        fmt_time(o.at),
                        o.kind,
                        what,
                        human_size(o.size),
                        o.key
                    );
                }
                exit::OK
            }
            Err(e) => api_failure(out, e),
        },
        BackupAction::Verify { identity } => {
            let text = match read_identity(identity) {
                Ok(t) => t,
                Err(m) => return out.fail("usage", m, None),
            };
            let req = BackupVerifyRequest { identity: text };
            match run_and_wait(out, &api, "/v1/backups/verify", &req).await {
                Ok(st) => {
                    if out.json {
                        out.json_value(&st);
                    } else if let Some(v) = &st.verify {
                        for i in &v.items {
                            println!(
                                "{} {}: {}",
                                if i.ok { "ok    " } else { "FAILED" },
                                i.key,
                                i.detail
                            );
                        }
                    }
                    if let Some(e) = &st.error {
                        return out.fail("internal", e.clone(), None);
                    }
                    if st.ok == Some(true) {
                        out.info("All the newest backups decrypt and have the right shape.");
                        exit::OK
                    } else {
                        exit::UNEXPECTED
                    }
                }
                Err(e) => api_failure(out, e),
            }
        }
    }
}

fn report_run(out: &Out, st: &JobStatus) -> i32 {
    if out.json {
        out.json_value(st);
    }
    if let Some(e) = &st.error {
        return out.fail("internal", e.clone(), None);
    }
    let Some(r) = &st.backup else {
        return exit::UNEXPECTED;
    };
    if !out.json {
        for o in &r.made {
            println!(
                "backed up {} ({})",
                if o.kind == "state" {
                    "the server state".to_owned()
                } else {
                    o.app.clone()
                },
                human_size(o.size)
            );
        }
        if r.pruned > 0 {
            println!("retention removed {} old backups", r.pruned);
        }
        for f in &r.failures {
            eprintln!("problem: {f}");
        }
    }
    if r.ok {
        exit::OK
    } else {
        exit::UNEXPECTED
    }
}

async fn init(out: &Out, api: &Api, t: &cfg::Target, a: &BackupInitArgs) -> i32 {
    let access_key = match &a.access_key {
        Some(k) => k.clone(),
        None => {
            return out.fail(
                "usage",
                "--access-key (or CRABPLOY_BACKUP_ACCESS_KEY) is required",
                None,
            )
        }
    };
    let secret_key = match &a.secret_key {
        Some(k) => k.clone(),
        None => {
            return out.fail(
                "usage",
                "--secret-key (or CRABPLOY_BACKUP_SECRET_KEY) is required",
                None,
            )
        }
    };
    let mut recipients = a.recipient.clone();
    let mut made_identity = None;
    if a.reuse_identity {
        match read_identity(&a.identity_file).and_then(|t| public_from_identity(&t)) {
            Ok(p) => recipients.push(p),
            Err(m) => return out.fail("usage", m, None),
        }
    } else if recipients.is_empty() {
        match new_identity(&a.identity_file) {
            Ok(p) => {
                made_identity = Some(a.identity_file.clone());
                recipients.push(p);
            }
            Err(m) => return out.fail("usage", m, None),
        }
    }
    let prefix = a
        .prefix
        .clone()
        .unwrap_or_else(|| format!("crabploy/{}", host_of(&t.server)));
    let cfg = BackupConfig {
        endpoint: a.endpoint.clone(),
        region: a.region.clone(),
        bucket: a.bucket.clone(),
        prefix,
        access_key,
        secret_key,
        recipients,
        path_style: !a.virtual_host,
        interval_hours: a.interval_hours,
        keep_daily: a.keep_daily,
        keep_weekly: a.keep_weekly,
    };
    if let Err(m) = cfg.validate() {
        return out.fail("usage", m, None);
    }
    if let Err(e) = api
        .json::<Done>(Method::PUT, "/v1/backups/config", Some(&cfg))
        .await
    {
        // the key file was only worth making if the settings were accepted
        if let Some(p) = &made_identity {
            let _ = std::fs::remove_file(p);
        }
        return api_failure(out, e);
    }
    if !out.json {
        println!(
            "Backups are set up: {} bucket {}, prefix {}.",
            cfg.endpoint,
            cfg.bucket,
            cfg.norm_prefix()
        );
        if let Some(p) = &made_identity {
            println!();
            println!("KEEP THIS FILE SAFE: {}", p.display());
            println!("It holds the only key that can read your backups. Copy it to a password manager or another safe place now.");
            println!("The server holds only the public half and cannot read its own backups.");
            println!("To rebuild a lost server you need three things: this file, the storage keys, and the prefix {:?}.", cfg.norm_prefix());
        }
    }
    if a.no_run {
        if out.json {
            out.json_value(&Done { ok: true });
        }
        return exit::OK;
    }
    out.info("Running the first backup...");
    match run_and_wait(out, api, "/v1/backups/run", &BackupRunRequest::default()).await {
        Ok(st) => report_run(out, &st),
        Err(e) => api_failure(out, e),
    }
}

pub async fn restore(cli: &Cli, out: &Out, store: &Store, a: &RestoreArgs) -> i32 {
    let (_, api) = match target(cli, out, store) {
        Ok(x) => x,
        Err(c) => return c,
    };
    if a.all == a.app.is_some() {
        return out.fail(
            "usage",
            "give an app to restore, or --all for a whole server",
            None,
        );
    }
    if a.key.is_some() && a.all {
        return out.fail(
            "usage",
            "--key picks one backup, so it needs an app, not --all",
            None,
        );
    }
    let identity = match read_identity(&a.identity) {
        Ok(t) => t,
        Err(m) => return out.fail("usage", m, None),
    };
    if !cli.yes {
        // restoring replaces the data of a running service: ask unless told not to
        if std::io::IsTerminal::is_terminal(&std::io::stdin()) && !out.json {
            eprint!(
                "This replaces the data of {} with the backup. Continue? [y/N] ",
                a.app
                    .as_deref()
                    .unwrap_or("every service that has a backup")
            );
            let mut s = String::new();
            let _ = std::io::stdin().read_line(&mut s);
            if !matches!(s.trim(), "y" | "Y" | "yes") {
                return out.fail("usage", "cancelled", None);
            }
        } else {
            return out.fail(
                "usage",
                "restoring replaces data: pass --yes to confirm",
                None,
            );
        }
    }
    let req = RestoreRequest {
        identity,
        app: a.app.clone(),
        all: a.all,
        key: a.key.clone(),
    };
    match run_and_wait(out, &api, "/v1/restore", &req).await {
        Ok(st) => {
            if out.json {
                out.json_value(&st);
            }
            if let Some(e) = &st.error {
                return out.fail("internal", e.clone(), None);
            }
            let Some(r) = &st.restore else {
                return exit::UNEXPECTED;
            };
            if !out.json {
                for i in &r.items {
                    println!(
                        "{} {}: {}",
                        if i.ok { "ok    " } else { "FAILED" },
                        i.app,
                        i.detail
                    );
                }
            }
            if r.ok {
                exit::OK
            } else {
                exit::UNEXPECTED
            }
        }
        Err(e) => api_failure(out, e),
    }
}
