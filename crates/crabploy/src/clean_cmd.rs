//! `crabploy server usage` (where the server's memory and disk go) and `crabploy server clean`
//! (ADR 0047).

use std::io::{IsTerminal, Write};
use std::time::Duration;

use crabploy_types::{
    exit, CleanAutoRequest, CleanItem, CleanPlanResponse, CleanProgress, CleanRequest, CleanRun,
    CleanStatus,
};
use hyper::Method;
use serde_json::Value;

use crate::backup_cmd::human_size;
use crate::cli::{api_failure, CleanArgs};
use crate::http::{Api, ApiError};
use crate::input;
use crate::output::Out;

/// How often a running clean-up is asked whether it is done.
const POLL: Duration = Duration::from_millis(500);
/// A server that restarts is back within seconds: how many polls may go unanswered.
const LOST: usize = 20;

fn row(indent: usize, name: &str, bytes: u64) {
    let width = 34 - indent;
    println!("{:indent$}{name:<width$} {:>9}", "", human_size(bytes));
}

pub async fn usage(out: &Out, api: &Api, server: &str) -> i32 {
    let v: Value = match api
        .json(Method::GET, "/v1/metrics?apps=now", None::<&()>)
        .await
    {
        Ok(v) => v,
        Err(e) => return api_failure(out, e),
    };
    if out.json {
        out.json_value(&v);
        return exit::OK;
    }
    let h = &v["host"];
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    let (Some(used), Some(total)) = (h["mem_used"].as_u64(), h["mem_total"].as_u64()) else {
        println!("{server} has no numbers yet: it reads them once a minute.");
        return exit::OK;
    };
    println!("Memory: {} of {}", human_size(used), human_size(total));
    let mut apps: Vec<(&str, u64)> = v["apps"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, a)| Some((name.as_str(), a["mem_now"].as_u64()?)))
        .collect();
    apps.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let mut counted = n(&h["daemon_rss"]);
    for (name, mem) in &apps {
        row(2, name, *mem);
        counted += mem;
    }
    let d = &h["docker"];
    let others: Vec<(&str, u64)> = d["others"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| (o["name"].as_str().unwrap_or("a container"), n(&o["mem"])))
        .collect();
    let in_docker = n(&d["engine"])
        + n(&d["ports"])
        + n(&d["builds"])
        + others.iter().map(|o| o.1).sum::<u64>();
    counted += in_docker;
    if in_docker > 0 {
        row(2, "Docker, besides your apps", in_docker);
        for (name, mem) in &others {
            row(4, name, *mem);
        }
        let ports = format!("Port helpers ({})", n(&d["port_helpers"]));
        for (name, key) in [
            (ports.as_str(), "ports"),
            ("Builds", "builds"),
            ("Docker itself", "engine"),
        ] {
            if n(&d[key]) > 0 {
                row(4, name, n(&d[key]));
            }
        }
    }
    row(2, "crabployd", n(&h["daemon_rss"]));
    row(2, "Linux and other", used.saturating_sub(counted));
    row(2, "Free", total.saturating_sub(used));
    if n(&h["cache"]) > 0 {
        row(4, "of it, disk cache", n(&h["cache"]));
    }
    if let (Some(u), Some(t)) = (h["disk_used"].as_u64(), h["disk_total"].as_u64()) {
        println!("Disk: {} of {}", human_size(u), human_size(t));
    }
    if !others.is_empty() {
        println!(
            "\nCrabploy did not make the {} container(s) under Docker and never stops them.",
            others.len()
        );
    }
    exit::OK
}

fn bytes(items: &[CleanItem]) -> u64 {
    items.iter().map(|i| i.bytes).sum()
}

fn group(name: &str, items: &[CleanItem]) {
    if items.is_empty() {
        return;
    }
    row(2, &format!("{name} ({})", items.len()), bytes(items));
    for i in items {
        println!("    {}  {}  {}", i.name, human_size(i.bytes), i.detail);
    }
}

fn daily_line(s: &CleanStatus) -> &'static str {
    if s.auto {
        "Daily clean-up: on, at 04:00 server time."
    } else {
        "Daily clean-up: off. `crabploy server clean --daily on` turns it on."
    }
}

fn result_line(r: &CleanRun) -> String {
    let mut s = format!(
        "Freed {}: {} image(s), {} container(s), {} of build cache.",
        human_size(r.freed),
        r.images,
        r.containers,
        human_size(r.build_cache)
    );
    if r.kept > 0 {
        s.push_str(&format!(" {} stayed: something uses them now.", r.kept));
    }
    s
}

/// What the run does now. `live` is for a line that is written over again and again.
fn step_line(p: &CleanProgress, live: bool) -> String {
    let count = |what: &str, all: usize| match live {
        true => format!("removing {what} {} of {all}", p.at),
        false => format!("removing {what}: {all}"),
    };
    match p.step.as_str() {
        "checking" => "checking what can go".into(),
        "containers" => count("containers", p.containers),
        "images" => count("images", p.images),
        "build_cache" if live => format!(
            "clearing the build cache, {}:{:02} (can take a few minutes)",
            p.secs / 60,
            p.secs % 60
        ),
        "build_cache" => "clearing the build cache (can take a few minutes)".into(),
        _ => "cleaning up".into(),
    }
}

/// Follow the run that is going on. `before` is the last run from before it: when that is still
/// the last one afterwards, the server restarted halfway.
async fn follow(out: &Out, api: &Api, before: Option<CleanRun>) -> i32 {
    out.info("-> cleaning up (Ctrl+C stops waiting, not the clean-up)");
    // one line that changes in place for a person, one line a step for everything else
    let live = !out.json
        && std::io::stderr().is_terminal()
        && std::env::var_os("TERM").is_none_or(|t| t != "dumb");
    let mut shown = String::new();
    let mut lost = 0;
    let end = loop {
        match api
            .json::<CleanStatus>(Method::GET, "/v1/server/clean", None::<&()>)
            .await
        {
            Ok(s) if !s.running => break Ok(s.last),
            Ok(s) => {
                lost = 0;
                let line = s.progress.map(|p| step_line(&p, live)).unwrap_or_default();
                if !line.is_empty() && line != shown {
                    if live {
                        eprint!("\r\x1b[2K-> {line}");
                    } else {
                        out.info(format!("-> {line}"));
                    }
                    shown = line;
                }
            }
            Err(ApiError::Unreachable(_)) if lost < LOST => lost += 1,
            Err(e) => break Err(e),
        }
        tokio::time::sleep(POLL).await;
    };
    if live && !shown.is_empty() {
        eprint!("\r\x1b[2K");
    }
    let last = match end {
        Ok(last) if last == before => {
            return out.fail(
                crabploy_types::code::INTERNAL,
                "the server restarted before the clean-up was done",
                Some("What it removed is gone. Run it again for the rest."),
            )
        }
        Ok(last) => last.unwrap_or_default(),
        Err(e) => return api_failure(out, e),
    };
    if out.json {
        out.json_value(&last);
    } else if last.error.is_empty() {
        println!("{}", result_line(&last));
    }
    if last.error.is_empty() {
        exit::OK
    } else {
        out.fail(
            crabploy_types::code::INTERNAL,
            format!("the clean-up stopped: {}", last.error),
            None,
        )
    }
}

pub async fn clean(yes: bool, out: &Out, api: &Api, a: &CleanArgs) -> i32 {
    if let Some(daily) = a.daily {
        let body = CleanAutoRequest {
            auto: daily.is_on(),
        };
        return match api
            .json::<CleanStatus>(Method::PUT, "/v1/server/clean", Some(&body))
            .await
        {
            Ok(s) => {
                if out.json {
                    out.json_value(&s);
                } else {
                    println!("{}", daily_line(&s));
                }
                exit::OK
            }
            Err(e) => api_failure(out, e),
        };
    }
    let found: CleanPlanResponse = match api
        .json(Method::GET, "/v1/server/clean/plan", None::<&()>)
        .await
    {
        Ok(p) => p,
        Err(e) => return api_failure(out, e),
    };
    if found.status.running && !a.dry_run {
        out.info("A clean-up is already running.");
        return follow(out, api, found.status.last).await;
    }
    let p = &found.plan;
    let mut images: Vec<&CleanItem> = p.app_images.iter().collect();
    if a.unused_images {
        images.extend(&p.other_images);
    }
    let containers: &[CleanItem] = if a.containers { &p.containers } else { &[] };
    let total = images.iter().map(|i| i.bytes).sum::<u64>() + bytes(containers) + p.build_cache;
    let nothing = images.is_empty() && containers.is_empty() && p.build_cache == 0;
    if a.dry_run && out.json {
        out.json_value(&found);
        return exit::OK;
    }
    if !out.json {
        if nothing {
            println!("Nothing to clean up.");
        } else {
            println!("Can go: about {}", human_size(total));
            group("Old app images", &p.app_images);
            if p.build_cache > 0 {
                row(2, "Build cache", p.build_cache);
            }
            if a.unused_images {
                group("Other unused images", &p.other_images);
            }
            group("Stopped containers", containers);
        }
        for (skipped, items, what, flag) in [
            (
                !a.unused_images,
                &p.other_images,
                "other unused image(s)",
                "--unused-images",
            ),
            (
                !a.containers,
                &p.containers,
                "stopped container(s)",
                "--containers",
            ),
        ] {
            if skipped && !items.is_empty() {
                println!(
                    "Not included: {} {what}, {}. Add {flag}.",
                    items.len(),
                    human_size(bytes(items))
                );
            }
        }
        println!("This frees disk space, not memory. Volumes, running containers and images a rollback needs always stay.");
    }
    if a.dry_run || nothing {
        if out.json {
            out.json_value(&found.status);
        } else {
            println!("{}", daily_line(&found.status));
        }
        return exit::OK;
    }
    if !yes {
        if !input::at_terminal() {
            return out.fail(
                "usage",
                "this removes images and build cache: refusing without --yes in a non-interactive session",
                Some("`--dry-run` shows what would go."),
            );
        }
        eprint!("Clean up? [y/N] ");
        let _ = std::io::stderr().flush();
        let mut s = String::new();
        let _ = std::io::stdin().read_line(&mut s);
        if !matches!(s.trim(), "y" | "Y" | "yes") {
            return out.fail("usage", "not confirmed, nothing was removed", None);
        }
    }
    let body = CleanRequest {
        images: images.iter().map(|i| i.id.clone()).collect(),
        containers: containers.iter().map(|c| c.id.clone()).collect(),
        build_cache: p.build_cache > 0,
    };
    match api
        .json::<CleanStatus>(Method::POST, "/v1/server/clean", Some(&body))
        .await
    {
        Ok(started) => follow(out, api, started.last).await,
        Err(e) => api_failure(out, e),
    }
}
