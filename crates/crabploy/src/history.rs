//! `crabploy history <app>`: the deploys the server remembers, newest first, with the id that
//! `crabploy rollback --to` takes and the reason a failed one never got traffic.

use crabploy_types::{exit, DeployInfo, DeploysResponse};
use hyper::Method;
use serde_json::json;

use crate::cli::{api_failure, fetch_status, group_members};
use crate::http::{Api, ApiError};
use crate::ls::{ago, image_label, now_secs, parse_rfc3339};
use crate::output::Out;

/// What a person reads for a deploy's status: a version that was replaced is not a problem.
fn word(status: &str) -> &str {
    match status {
        "superseded" => "earlier",
        other => other,
    }
}

/// `git 1a2b3c4 Fix the login` for a deploy GitHub started, else the image's tag or build.
fn version(d: &DeployInfo) -> String {
    match &d.commit {
        Some(c) => {
            let sha: String = c.sha.chars().take(7).collect();
            let title: String = c.message.chars().take(40).collect();
            format!("git {sha} {title}").trim_end().to_owned()
        }
        None => image_label(&d.image, &d.deploy_id),
    }
}

/// The table, one line per deploy. A deploy id is never cut short: it is there to be copied.
/// Under a failed one, why; under the newest one, if it failed, the app's last output too.
fn lines(deploys: &[DeployInfo], now: i64) -> Vec<String> {
    let mut rows = vec![["DEPLOY ID", "STATUS", "WHEN", "BY", "VERSION"].map(str::to_owned)];
    for d in deploys {
        rows.push([
            d.deploy_id.clone(),
            word(&d.status).to_owned(),
            parse_rfc3339(&d.created_at).map_or_else(|| d.created_at.clone(), |t| ago(now - t)),
            if d.created_by.is_empty() {
                "-".to_owned()
            } else {
                d.created_by.clone()
            },
            version(d),
        ]);
    }
    let width = |i: usize| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0);
    let widths: Vec<usize> = (0..5).map(width).collect();
    let mut out = Vec::new();
    for (n, row) in rows.iter().enumerate() {
        let cells: Vec<String> = row
            .iter()
            .zip(&widths)
            .map(|(cell, &w)| format!("{cell:<w$}"))
            .collect();
        out.push(cells.join("  ").trim_end().to_owned());
        // row 0 is the header
        let Some(d) = n.checked_sub(1).map(|i| &deploys[i]) else {
            continue;
        };
        if !d.error.is_empty() {
            out.push(format!("  {}", d.error));
        }
        if n == 1 {
            out.extend(d.last_logs.iter().map(|l| format!("  | {l}")));
        }
    }
    out
}

pub async fn run(out: &Out, api: &Api, app: &str, service: Option<&str>, limit: u32) -> i32 {
    // a multi-service app: every service keeps its own deploys
    let members = match fetch_status(api).await {
        Ok(st) => group_members(&st, app),
        // the next call would only wait for the same server again
        Err(e @ ApiError::Unreachable(_)) => return api_failure(out, e),
        Err(_) => Vec::new(),
    };
    let targets: Vec<(String, String)> = if members.is_empty() {
        if service.is_some() {
            return out.fail("usage", format!("{app} is not a multi-service app"), None);
        }
        vec![(app.to_owned(), String::new())]
    } else {
        let picked: Vec<_> = members
            .iter()
            .filter(|m| service.is_none_or(|s| m.service == s))
            .map(|m| (m.name.clone(), m.service.clone()))
            .collect();
        if picked.is_empty() {
            let names: Vec<_> = members.iter().map(|m| m.service.as_str()).collect();
            return out.fail(
                "usage",
                format!("{app} has no service {:?}", service.unwrap_or("")),
                Some(&format!("Its services: {}", names.join(", "))),
            );
        }
        picked
    };
    for (n, (name, label)) in targets.iter().enumerate() {
        let r: DeploysResponse = match api
            .json(
                Method::GET,
                &format!("/v1/apps/{name}/deploys"),
                None::<&()>,
            )
            .await
        {
            Ok(r) => r,
            Err(e) => return api_failure(out, e),
        };
        let total = r.deploys.len();
        let shown = &r.deploys[..total.min(limit as usize)];
        if out.json {
            out.json_value(&json!({
                "app": name,
                "service": if label.is_empty() { None } else { Some(label) },
                "total": total,
                "deploys": shown,
            }));
            continue;
        }
        if n > 0 {
            println!();
        }
        if !label.is_empty() {
            println!("service {label}");
        }
        if shown.is_empty() {
            println!("{name} has no deploys yet.");
            continue;
        }
        for l in lines(shown, now_secs()) {
            println!("{l}");
        }
        if total > shown.len() {
            println!("({} older: --limit {total})", total - shown.len());
        }
        if shown.iter().any(|d| d.status == "superseded") {
            println!("Go back to one: crabploy rollback {name} --to <deploy id>");
        }
    }
    exit::OK
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deploy(id: &str, status: &str, at: &str) -> DeployInfo {
        DeployInfo {
            deploy_id: id.into(),
            image: "ghcr.io/x/myapp:1.4.2".into(),
            status: status.into(),
            created_at: at.into(),
            created_by: "ana@example.com".into(),
            live_since: String::new(),
            error: String::new(),
            last_logs: Vec::new(),
            commit: None,
        }
    }

    #[test]
    fn a_failed_deploy_says_why_and_only_the_newest_shows_the_apps_output() {
        let now = parse_rfc3339("2026-12-20T12:00:00Z").unwrap();
        let mut newest = deploy("d_3", "failed", "2026-12-20T11:00:00Z");
        newest.error = "the container exited with code 1".into();
        newest.last_logs = vec!["DATABASE_URL is not set".into()];
        let mut old = deploy("d_1", "failed", "2026-12-18T12:00:00Z");
        old.error = "no answer on /up".into();
        old.last_logs = vec!["old output".into()];
        let live = deploy("d_2", "live", "2026-12-19T12:00:00Z");
        assert_eq!(
            lines(&[newest, live, old], now),
            [
                "DEPLOY ID  STATUS  WHEN    BY               VERSION",
                "d_3        failed  1h ago  ana@example.com  1.4.2",
                "  the container exited with code 1",
                "  | DATABASE_URL is not set",
                "d_2        live    1d ago  ana@example.com  1.4.2",
                "d_1        failed  2d ago  ana@example.com  1.4.2",
                "  no answer on /up",
            ]
        );
    }

    #[test]
    fn a_deploy_from_github_shows_its_commit() {
        let mut d = deploy("d_1", "live", "2026-12-18T12:00:00Z");
        d.commit = Some(crabploy_types::CommitInfo {
            sha: "1a2b3c4d5e6f".into(),
            repo: "ana/myapp".into(),
            message: "Fix the login".into(),
            author: "ana".into(),
            trigger: "push".into(),
            pr: None,
        });
        assert_eq!(version(&d), "git 1a2b3c4 Fix the login");
    }
}
