//! `crabploy ls`: one line per app, on the current server or on every server you are logged in to.
//!
//! It reads what `status` reads (`GET /v1/status`), so any role may list, and nothing secret is in
//! the answer. The rows are built by pure functions (`build_rows`, `render_table`) so the output
//! and the JSON shape are tested without a server.

use std::io::IsTerminal;
use std::time::Duration;

use crabploy_types::{exit, AppStatus, Health, StatusResponse};
use hyper::Method;
use serde_json::{json, Value};

use crate::cfg::{Store, TokenError};
use crate::cli::{api_failure, Cli, LsArgs};
use crate::http::Api;
use crate::output::{color_off, Out};

// ---- time --------------------------------------------------------------------------------------

/// `2026-12-17T10:02:11Z` to unix seconds (the form the server writes).
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' {
        return None;
    }
    let n = |a: usize, z: usize| s.get(a..z)?.parse::<i64>().ok();
    let (y, m, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let (h, mi, se) = (n(11, 13)?, n(14, 16)?, n(17, 19)?);
    // days from civil (Howard Hinnant)
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + se)
}

/// `just now`, `5m ago`, `3h ago`, `2d ago`, `6w ago`.
pub fn ago(secs: i64) -> String {
    let s = secs.max(0);
    match s {
        0..=44 => "just now".into(),
        45..=3_599 => format!("{}m ago", (s + 30) / 60),
        3_600..=86_399 => format!("{}h ago", s / 3600),
        86_400..=1_209_599 => format!("{}d ago", s / 86_400),
        _ => format!("{}w ago", s / 604_800),
    }
}

/// `6d`, `3h`, `12m` until a moment; `expired` when it has passed.
pub fn until(secs: i64) -> String {
    if secs <= 0 {
        return "expired".into();
    }
    match secs {
        1..=3_599 => format!("{}m", (secs + 59) / 60),
        3_600..=86_399 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

// ---- rows ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    NoVersion,
    Running,
    Unknown,
    RestartNeeded,
    RebuildNeeded,
    Queued,
    Building,
    Stopped,
    Failed,
}

impl State {
    /// The stable word used by `--json` and `--state`.
    pub fn key(self) -> &'static str {
        match self {
            State::NoVersion => "no-version",
            State::Running => "running",
            State::Unknown => "unknown",
            State::RestartNeeded => "restart-needed",
            State::RebuildNeeded => "rebuild-needed",
            State::Queued => "queued",
            State::Building => "building",
            State::Stopped => "stopped",
            State::Failed => "failed",
        }
    }
    pub fn text(self) -> &'static str {
        match self {
            State::NoVersion => "no version",
            State::RestartNeeded => "restart needed",
            State::RebuildNeeded => "rebuild needed",
            other => other.key(),
        }
    }
    fn parse(s: &str) -> Option<State> {
        let k = s.trim().to_ascii_lowercase().replace([' ', '_'], "-");
        [
            State::NoVersion,
            State::Running,
            State::Unknown,
            State::RestartNeeded,
            State::RebuildNeeded,
            State::Queued,
            State::Building,
            State::Stopped,
            State::Failed,
        ]
        .into_iter()
        .find(|st| st.key() == k)
    }
}

/// What one service is doing. A newest deploy that failed while nothing is live is `Failed`; when
/// something is live it stays what it is (and `last_deploy_failed` says the latest was rejected).
fn state_of(a: &AppStatus) -> State {
    match a.build.as_str() {
        "building" => return State::Building,
        "queued" => return State::Queued,
        _ => {}
    }
    if a.deploy_id.is_empty() {
        return if a.latest == "failed" {
            State::Failed
        } else {
            State::NoVersion
        };
    }
    match a.health {
        Health::Unhealthy => State::Stopped,
        _ if a.needs == "rebuild" => State::RebuildNeeded,
        _ if a.needs == "restart" => State::RestartNeeded,
        Health::Healthy => State::Running,
        Health::Unknown => State::Unknown,
    }
}

/// One line of the list: an app, or a multi-service app as one project, or a preview.
#[derive(Debug, Clone)]
pub struct Row {
    pub server: Option<String>,
    pub name: String,
    pub state: State,
    pub services: usize,
    pub service_names: Vec<String>,
    pub hosts: Vec<String>,
    pub ports: Vec<String>,
    /// RFC 3339: when the version that runs now went live (else when the newest deploy was made).
    pub deployed_at: Option<String>,
    pub deployed_by: String,
    pub image: String,
    pub deploy_id: String,
    /// The short commit the running version was built from, for a GitHub deploy.
    pub commit: Option<String>,
    pub kind: String,
    pub last_deploy_failed: bool,
    /// The preview label, for a preview.
    pub preview: Option<String>,
    /// The app a preview copies.
    pub parent: Option<String>,
    pub expires_at: Option<String>,
    /// For a preview: `sign-in` or `public` (ADR 0043).
    pub access: Option<String>,
    /// Set for a server that could not be asked (`--all-servers`).
    pub error: Option<String>,
}

fn strip_preview(name: &str, label: &str) -> String {
    name.strip_suffix(&format!("--{label}"))
        .unwrap_or(name)
        .to_owned()
}

/// Group the services of the status answer into one row per app, with previews as their own rows.
pub fn build_rows(apps: &[AppStatus], server: Option<&str>) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut done: Vec<String> = Vec::new();
    for a in apps {
        let key = if a.group.is_empty() {
            &a.name
        } else {
            &a.group
        };
        if done.contains(key) {
            continue;
        }
        done.push(key.clone());
        let members: Vec<&AppStatus> = apps
            .iter()
            .filter(|m| {
                (if m.group.is_empty() {
                    &m.name
                } else {
                    &m.group
                }) == key
            })
            .collect();
        let state = members
            .iter()
            .map(|m| state_of(m))
            .max()
            .unwrap_or(State::NoVersion);
        let mut hosts: Vec<String> = Vec::new();
        let mut ports: Vec<String> = Vec::new();
        for m in &members {
            let mut hs = m.hosts.clone();
            if hs.is_empty() && !m.domain.is_empty() {
                hs.push(m.domain.clone());
            }
            for h in hs {
                if !hosts.contains(&h) {
                    hosts.push(h);
                }
            }
            for p in &m.ports {
                if !ports.contains(p) {
                    ports.push(p.clone());
                }
            }
        }
        // newest time and the person who made that deploy
        let newest = members
            .iter()
            .filter(|m| !m.since.is_empty() || !m.latest_at.is_empty())
            .max_by_key(|m| {
                parse_rfc3339(if m.since.is_empty() {
                    &m.latest_at
                } else {
                    &m.since
                })
                .unwrap_or(0)
            });
        let deployed_at = newest.map(|m| {
            if m.since.is_empty() {
                m.latest_at.clone()
            } else {
                m.since.clone()
            }
        });
        let single = members.len() == 1;
        let first = members[0];
        let preview = (!first.preview.is_empty()).then(|| first.preview.clone());
        let parent = preview.as_ref().map(|l| strip_preview(key, l));
        rows.push(Row {
            server: server.map(str::to_owned),
            name: key.clone(),
            state,
            services: members.len(),
            service_names: members
                .iter()
                .filter(|m| !m.service.is_empty())
                .map(|m| m.service.clone())
                .collect(),
            hosts,
            ports,
            deployed_at,
            deployed_by: newest.map(|m| m.deployed_by.clone()).unwrap_or_default(),
            image: if single {
                first.image.clone()
            } else {
                String::new()
            },
            commit: if single {
                first.commit.as_ref().map(|c| c.short_sha().to_owned())
            } else {
                None
            },
            deploy_id: if single {
                first.deploy_id.clone()
            } else {
                String::new()
            },
            kind: first.kind.clone(),
            last_deploy_failed: members
                .iter()
                .any(|m| m.latest == "failed" && !m.deploy_id.is_empty()),
            preview,
            parent,
            expires_at: members
                .iter()
                .find(|m| !m.expires_at.is_empty())
                .map(|m| m.expires_at.clone()),
            access: members
                .iter()
                .find(|m| !m.access.is_empty())
                .map(|m| m.access.clone()),
            error: None,
        });
    }
    rows
}

/// The image column: the tag of a pulled image, or `build <id>` for one the server built.
pub fn image_label(image: &str, deploy_id: &str) -> String {
    if image.is_empty() {
        return String::new();
    }
    if image.starts_with("crabploy-build/") {
        let tail: String = deploy_id
            .chars()
            .rev()
            .take(6)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        return format!("build {tail}");
    }
    if let Some((_, digest)) = image.split_once('@') {
        return digest.chars().take(14).collect();
    }
    match image.rsplit_once(':') {
        Some((_, tag)) if !tag.contains('/') => tag.to_owned(),
        _ => "latest".to_owned(),
    }
}

/// The URL column: the first host, `+N` for more, or the raw ports when there is no host.
fn url_label(r: &Row) -> String {
    match r.hosts.split_first() {
        Some((first, [])) => first.clone(),
        Some((first, rest)) => format!("{first} +{}", rest.len()),
        None if !r.ports.is_empty() => "(ports only)".into(),
        None => "-".into(),
    }
}

fn ports_label(r: &Row) -> String {
    match r.ports.split_first() {
        None => String::new(),
        Some((first, [])) => first.clone(),
        Some((first, rest)) => format!("{first} +{}", rest.len()),
    }
}

fn deployed_label(r: &Row, now: i64) -> String {
    r.deployed_at
        .as_deref()
        .and_then(parse_rfc3339)
        .map(|t| ago(now - t))
        .unwrap_or_else(|| "-".into())
}

// ---- table ------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Good,
    Warn,
    Bad,
    Dim,
}

pub struct Cell {
    pub text: String,
    pub tone: Tone,
}

pub struct Col {
    pub header: &'static str,
    /// The narrowest it may be squeezed to.
    pub min: usize,
    pub max: usize,
    /// Higher is dropped first when the line is too long.
    pub drop_order: u8,
}

fn truncate(s: &str, width: usize) -> String {
    let n = s.chars().count();
    if n <= width {
        return s.to_owned();
    }
    if width <= 1 {
        return "…".chars().take(width).collect();
    }
    let mut out: String = s.chars().take(width - 1).collect();
    out.push('…');
    out
}

/// Lay the table out in `width` columns: squeeze the long columns with `…`, and drop the least
/// important columns when even that is not enough. Returns the lines (header first).
pub fn render_table(cols: &[Col], rows: &[Vec<Cell>], width: usize, color: bool) -> Vec<String> {
    let mut keep: Vec<usize> = (0..cols.len()).collect();
    let natural = |i: usize| {
        rows.iter()
            .map(|r| r[i].text.chars().count())
            .chain(std::iter::once(cols[i].header.chars().count()))
            .max()
            .unwrap_or(0)
            .min(cols[i].max)
    };
    let gap = 2;
    loop {
        let mut w: Vec<usize> = keep.iter().map(|&i| natural(i)).collect();
        let total = |w: &[usize]| w.iter().sum::<usize>() + gap * w.len().saturating_sub(1);
        // squeeze the column with the most room above its minimum, one character at a time
        while total(&w) > width {
            let pick = keep
                .iter()
                .enumerate()
                .filter(|(k, &i)| {
                    w[*k]
                        > cols[i]
                            .min
                            .max(cols[i].header.chars().count().min(cols[i].min))
                })
                .max_by_key(|(k, &i)| w[*k] - cols[i].min);
            match pick {
                Some((k, _)) => w[k] -= 1,
                None => break,
            }
        }
        if total(&w) <= width || keep.len() == 1 {
            let mut lines = Vec::new();
            let head: Vec<String> = keep
                .iter()
                .enumerate()
                .map(|(k, &i)| format!("{:<w$}", truncate(cols[i].header, w[k]), w = w[k]))
                .collect();
            lines.push(head.join("  ").trim_end().to_owned());
            for r in rows {
                let cells: Vec<String> = keep
                    .iter()
                    .enumerate()
                    .map(|(k, &i)| {
                        let t = truncate(&r[i].text, w[k]);
                        let pad = " ".repeat(w[k].saturating_sub(t.chars().count()));
                        format!("{}{pad}", paint(&t, r[i].tone, color))
                    })
                    .collect();
                lines.push(cells.join("  ").trim_end().to_owned());
            }
            return lines;
        }
        // still too wide: drop the least important column that is left
        let drop = keep
            .iter()
            .copied()
            .max_by_key(|&i| cols[i].drop_order)
            .expect("a column");
        if cols[drop].drop_order == 0 {
            // nothing may be dropped: let it be as narrow as the minimums allow
            keep.retain(|&i| cols[i].drop_order == 0);
            let w: Vec<usize> = keep.iter().map(|&i| cols[i].min).collect();
            let head = keep
                .iter()
                .enumerate()
                .map(|(k, &i)| format!("{:<w$}", truncate(cols[i].header, w[k]), w = w[k]))
                .collect::<Vec<_>>()
                .join("  ");
            return vec![head.trim_end().to_owned()];
        }
        keep.retain(|&i| i != drop);
    }
}

fn paint(text: &str, tone: Tone, color: bool) -> String {
    if !color || tone == Tone::Plain {
        return text.to_owned();
    }
    let code = match tone {
        Tone::Good => "32",
        Tone::Warn => "33",
        Tone::Bad => "31",
        Tone::Dim => "2",
        Tone::Plain => return text.to_owned(),
    };
    format!("\x1b[{code}m{text}\x1b[0m")
}

fn state_tone(s: State) -> Tone {
    match s {
        State::Running => Tone::Good,
        State::Failed | State::Stopped => Tone::Bad,
        State::Building
        | State::Queued
        | State::RestartNeeded
        | State::RebuildNeeded
        | State::Unknown => Tone::Warn,
        State::NoVersion => Tone::Dim,
    }
}

/// The table of rows: previews under their app (indented) when asked for.
pub fn table_lines(
    rows: &[Row],
    now: i64,
    width: usize,
    color: bool,
    all_servers: bool,
) -> Vec<String> {
    let any_ports = rows.iter().any(|r| !r.ports.is_empty());
    let mut cols: Vec<Col> = Vec::new();
    let mut idx = |c: Col| cols.push(c);
    if all_servers {
        idx(Col {
            header: "SERVER",
            min: 6,
            max: 16,
            drop_order: 0,
        });
    }
    idx(Col {
        header: "NAME",
        min: 8,
        max: 30,
        drop_order: 0,
    });
    idx(Col {
        header: "STATE",
        min: 7,
        max: 14,
        drop_order: 0,
    });
    idx(Col {
        header: "SVC",
        min: 3,
        max: 3,
        drop_order: 5,
    });
    idx(Col {
        header: "URL",
        min: 12,
        max: 40,
        drop_order: 0,
    });
    if any_ports {
        idx(Col {
            header: "PORTS",
            min: 8,
            max: 18,
            drop_order: 3,
        });
    }
    idx(Col {
        header: "DEPLOYED",
        min: 8,
        max: 9,
        drop_order: 0,
    });
    idx(Col {
        header: "BY",
        min: 4,
        max: 12,
        drop_order: 4,
    });
    idx(Col {
        header: "IMAGE",
        min: 8,
        max: 18,
        drop_order: 6,
    });
    let mut cells: Vec<Vec<Cell>> = Vec::new();
    for r in rows {
        let name = match (&r.preview, &r.parent) {
            (Some(label), _) => format!("  └ {label}"),
            _ => r.name.clone(),
        };
        let state = if let Some(e) = &r.error {
            let _ = e;
            "unreachable".to_owned()
        } else {
            r.state.text().to_owned()
        };
        let tone = if r.error.is_some() {
            Tone::Bad
        } else {
            state_tone(r.state)
        };
        let url = if let Some(e) = &r.error {
            e.clone()
        } else if r.preview.is_some() {
            // a preview says when it goes away, where the production URL would be
            let left = r
                .expires_at
                .as_deref()
                .and_then(parse_rfc3339)
                .map(|t| format!("expires in {}", until(t - now)))
                .unwrap_or_default();
            // who can open it (ADR 0043)
            let left = match r.access.as_deref() {
                Some(a @ ("sign-in" | "public")) if !left.is_empty() => format!("{left}, {a}"),
                Some(a @ ("sign-in" | "public")) => a.to_owned(),
                _ => left,
            };
            if r.hosts.is_empty() {
                left
            } else {
                format!("{} ({left})", url_label(r))
            }
        } else {
            url_label(r)
        };
        let mut row = Vec::new();
        if all_servers {
            row.push(Cell {
                text: r.server.clone().unwrap_or_default(),
                tone: Tone::Plain,
            });
        }
        row.push(Cell {
            text: name,
            tone: if r.preview.is_some() {
                Tone::Dim
            } else {
                Tone::Plain
            },
        });
        row.push(Cell { text: state, tone });
        row.push(Cell {
            text: if r.error.is_some() {
                String::new()
            } else {
                r.services.to_string()
            },
            tone: Tone::Plain,
        });
        row.push(Cell {
            text: url,
            tone: if r.error.is_some() {
                Tone::Dim
            } else {
                Tone::Plain
            },
        });
        if any_ports {
            row.push(Cell {
                text: ports_label(r),
                tone: Tone::Plain,
            });
        }
        row.push(Cell {
            text: deployed_label(r, now),
            tone: Tone::Plain,
        });
        row.push(Cell {
            text: r.deployed_by.clone(),
            tone: Tone::Dim,
        });
        row.push(Cell {
            text: match &r.commit {
                Some(sha) => format!("git {sha}"),
                None => image_label(&r.image, &r.deploy_id),
            },
            tone: Tone::Dim,
        });
        cells.push(row);
    }
    render_table(&cols, &cells, width, color)
}

// ---- JSON ---------------------------------------------------------------------------------------

/// One object per row: the same fields every time, raw timestamps included.
pub fn row_json(r: &Row) -> Value {
    let mut v = json!({
        "name": r.name,
        "state": if r.error.is_some() { "unreachable" } else { r.state.key() },
        "services": r.services,
        "service_names": r.service_names,
        "kind": r.kind,
        "url": r.hosts.first(),
        "urls": r.hosts,
        "ports": r.ports,
        "deployed_at": r.deployed_at,
        "deployed_by": if r.deployed_by.is_empty() { Value::Null } else { json!(r.deployed_by) },
        "image": if r.image.is_empty() { Value::Null } else { json!(r.image) },
        "deploy_id": if r.deploy_id.is_empty() { Value::Null } else { json!(r.deploy_id) },
        "last_deploy_failed": r.last_deploy_failed,
        "preview": r.preview,
        "parent": r.parent,
        "expires_at": r.expires_at,
        "access": r.access,
    });
    if let Some(s) = &r.server {
        v["server"] = json!(s);
    }
    if let Some(e) = &r.error {
        v["error"] = json!(e);
    }
    v
}

// ---- filters and order --------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Name,
    Deployed,
}

/// Keep the rows that match the name prefix and the state, hide previews unless asked, and order
/// them. A preview always follows its app (or its own name when the app has no row).
pub fn select(
    mut rows: Vec<Row>,
    prefix: Option<&str>,
    state: Option<State>,
    previews: bool,
    sort: Sort,
) -> Vec<Row> {
    let wanted = prefix.map(str::to_ascii_lowercase);
    rows.retain(|r| {
        if r.error.is_some() {
            return true;
        }
        let base = r.parent.as_deref().unwrap_or(&r.name).to_ascii_lowercase();
        let name_ok = wanted.as_ref().is_none_or(|p| base.starts_with(p));
        (previews || r.preview.is_none()) && name_ok && state.is_none_or(|s| r.state == s)
    });
    let base = |r: &Row| {
        r.parent
            .clone()
            .unwrap_or_else(|| r.name.clone())
            .to_ascii_lowercase()
    };
    let time = |r: &Row| {
        r.deployed_at
            .as_deref()
            .and_then(parse_rfc3339)
            .unwrap_or(0)
    };
    // an app's time is the newest of its own row and its previews', so the group moves as one.
    // Deploy ids sort by time to the millisecond, so they order deploys made in the same second.
    let group_time: std::collections::BTreeMap<String, (i64, String)> =
        rows.iter().fold(Default::default(), |mut m, r| {
            let e = m.entry(base(r)).or_insert((0, String::new()));
            *e = (*e).clone().max((time(r), r.deploy_id.clone()));
            m
        });
    rows.sort_by(|a, b| {
        let key = |r: &Row| {
            let g = match sort {
                Sort::Name => std::cmp::Reverse((0, String::new())),
                Sort::Deployed => {
                    std::cmp::Reverse(group_time.get(&base(r)).cloned().unwrap_or_default())
                }
            };
            (
                r.server.clone().unwrap_or_default(),
                g,
                base(r),
                u8::from(r.preview.is_some()),
                r.name.clone(),
            )
        };
        key(a).cmp(&key(b))
    });
    rows
}

// ---- commands -----------------------------------------------------------------------------------

fn width_now() -> usize {
    if let Some(w) = std::env::var("COLUMNS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
    {
        return w.max(40);
    }
    if std::io::stdout().is_terminal() {
        80
    } else {
        // a pipe or a file: nothing to wrap, so nothing is cut short
        10_000
    }
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn options(out: &Out, a: &LsArgs) -> Result<(Option<String>, Option<State>, Sort), i32> {
    let prefix = a.name.clone().or_else(|| a.filter.clone());
    let state = match &a.state {
        Some(s) => match State::parse(s) {
            Some(st) => Some(st),
            None => {
                return Err(out.fail(
                    "usage",
                    format!("--state {s:?} is not a state"),
                    Some("States: running, building, queued, failed, stopped, restart-needed, rebuild-needed, unknown, no-version."),
                ))
            }
        },
        None => None,
    };
    let sort = match a.sort.as_deref() {
        None | Some("name") => Sort::Name,
        Some("deployed") => Sort::Deployed,
        Some(o) => {
            return Err(out.fail("usage", format!("--sort {o:?}: use name or deployed"), None))
        }
    };
    Ok((prefix, state, sort))
}

fn print_rows(out: &Out, rows: &[Row], a: &LsArgs, empty_note: &str, all_servers: bool) {
    if out.json {
        let list: Vec<Value> = rows.iter().map(row_json).collect();
        out.json_value(&list);
        return;
    }
    if rows.is_empty() {
        println!("{empty_note}");
        return;
    }
    let color = !color_off(false) && std::io::stdout().is_terminal();
    for l in table_lines(rows, now_secs(), width_now(), color, all_servers) {
        println!("{l}");
    }
    let failed: Vec<&str> = rows
        .iter()
        .filter(|r| r.last_deploy_failed && r.error.is_none())
        .map(|r| r.name.as_str())
        .collect();
    if !failed.is_empty() {
        println!(
            "\nThe latest deploy was rejected for {} (the version that was running keeps serving). `crabploy status` and `crabploy logs <app>` say why.",
            failed.join(", ")
        );
    }
    if !a.previews && !all_servers {
        // nothing: previews are a flag
    }
}

/// `crabploy ls` on the current server.
pub async fn run(out: &Out, api: &Api, server_name: &str, a: &LsArgs) -> i32 {
    let (prefix, state, sort) = match options(out, a) {
        Ok(o) => o,
        Err(c) => return c,
    };
    let st: StatusResponse = match api.json(Method::GET, "/v1/status", None::<&()>).await {
        Ok(s) => s,
        Err(e) => return api_failure(out, e),
    };
    let _ = server_name;
    let all = build_rows(&st.apps, None);
    let empty_all = all.iter().all(|r| r.preview.is_some()) && st.apps.is_empty();
    let rows = select(all, prefix.as_deref(), state, a.previews, sort);
    let note = if empty_all {
        "No apps yet. Run `crabploy deploy` in a folder with a crabploy.toml."
    } else {
        "No apps match. (Preview deployments are listed with --previews.)"
    };
    print_rows(out, &rows, a, note, false);
    exit::OK
}

/// `crabploy ls --all-servers`: every saved login, asked at the same time with its own
/// credentials. A server that cannot be reached shows up as a row and does not fail the command;
/// only when none can be reached does it exit with the "unreachable" code.
pub async fn all_servers(cli: &Cli, out: &Out, store: &Store, a: &LsArgs) -> i32 {
    let _ = cli;
    let (prefix, state, sort) = match options(out, a) {
        Ok(o) => o,
        Err(c) => return c,
    };
    let config = match store.load() {
        Ok(c) => c,
        Err(m) => return out.fail("usage", m, None),
    };
    if config.profiles.is_empty() {
        if out.json {
            out.json_value(&Vec::<Value>::new());
        } else {
            println!("Not logged in to any server. Run `crabploy login <host>`.");
        }
        return exit::OK;
    }
    let mut tasks = Vec::new();
    for (name, p) in &config.profiles {
        let (name, server) = (name.clone(), p.server.clone());
        let token = store.token(&name).map_err(|e| match e {
            TokenError::Keychain(e) => {
                eprintln!(
                    "{name}: {e}. Log in again: `{}`",
                    crate::cfg::login_command(&server, &name)
                );
                "cannot read the login from the macOS Keychain".to_owned()
            }
            TokenError::File(m) => m,
        });
        tasks.push(tokio::spawn(async move {
            let token = match token {
                Ok(Some(t)) => t,
                Ok(None) => return (name, Err("no saved login: run `crabploy login`".to_owned())),
                Err(e) => return (name, Err(e)),
            };
            let api = Api::new(&crate::cfg::trim_url(&server), &token);
            let ask = api.json::<StatusResponse>(Method::GET, "/v1/status", None::<&()>);
            match tokio::time::timeout(Duration::from_secs(3), ask).await {
                Err(_) => (name, Err("no answer within 3 seconds".to_owned())),
                Ok(Err(e)) => (name, Err(short_error(&e))),
                Ok(Ok(st)) => (name, Ok(st)),
            }
        }));
    }
    let mut rows: Vec<Row> = Vec::new();
    let (mut answered, mut asked) = (0usize, 0usize);
    for t in tasks {
        let Ok((name, result)) = t.await else {
            continue;
        };
        asked += 1;
        match result {
            Ok(st) => {
                answered += 1;
                rows.extend(select(
                    build_rows(&st.apps, Some(&name)),
                    prefix.as_deref(),
                    state,
                    a.previews,
                    sort,
                ));
            }
            Err(why) => rows.push(Row {
                server: Some(name),
                name: "-".into(),
                state: State::Unknown,
                services: 0,
                service_names: vec![],
                hosts: vec![],
                ports: vec![],
                deployed_at: None,
                deployed_by: String::new(),
                image: String::new(),
                deploy_id: String::new(),
                commit: None,
                kind: String::new(),
                last_deploy_failed: false,
                preview: None,
                parent: None,
                expires_at: None,
                access: None,
                error: Some(why),
            }),
        }
    }
    // the logins were asked in name order and answered in that order: a server's rows stay together
    let ordered = rows;
    let note = "No apps on any server yet.";
    print_rows(out, &ordered, a, note, true);
    if answered == 0 && asked > 0 {
        if !out.json {
            eprintln!("No server answered.");
        }
        return exit::UNREACHABLE;
    }
    exit::OK
}

fn short_error(e: &crate::http::ApiError) -> String {
    let t = e.to_string();
    let t = t.lines().next().unwrap_or("").trim().to_owned();
    truncate(&t, 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(json: &str) -> AppStatus {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn time_is_read_and_said_in_short_words() {
        let t = parse_rfc3339("2026-12-17T10:02:11Z").unwrap();
        assert_eq!(parse_rfc3339("2026-12-17T10:02:12Z").unwrap() - t, 1);
        assert_eq!(parse_rfc3339("1970-01-02T00:00:00Z"), Some(86_400));
        assert_eq!(parse_rfc3339("junk"), None);
        assert_eq!(ago(10), "just now");
        assert_eq!(ago(300), "5m ago");
        assert_eq!(ago(3 * 3600 + 5), "3h ago");
        assert_eq!(ago(2 * 86_400), "2d ago");
        assert_eq!(ago(6 * 604_800), "6w ago");
        assert_eq!(until(6 * 86_400 + 100), "6d");
        assert_eq!(until(3 * 3600), "3h");
        assert_eq!(until(0), "expired");
    }

    #[test]
    fn image_labels_say_the_tag_or_the_build() {
        assert_eq!(image_label("ghcr.io/x/app:1.4.2", "d_1"), "1.4.2");
        assert_eq!(image_label("localhost:5000/app", "d_1"), "latest");
        assert_eq!(
            image_label("app@sha256:0123456789abcdef", "d_1"),
            "sha256:0123456"
        );
        assert_eq!(
            image_label("crabploy-build/shop:d_01abcdef", "d_01abcdef"),
            "build abcdef"
        );
        assert_eq!(image_label("", ""), "");
    }

    fn apps() -> Vec<AppStatus> {
        vec![
            app(
                r#"{"name":"shop","kind":"app","protected":false,"domain":"shop.example.com","deploy_id":"d_aa11","image":"crabploy-build/shop:d_aa11","health":"healthy","since":"2026-12-17T10:00:00Z","hosts":["shop.example.com","www.shop.example.com"],"latest":"live","latest_at":"2026-12-17T10:00:00Z","deployed_by":"carlo"}"#,
            ),
            app(
                r#"{"name":"shop--pr-4","kind":"app","protected":false,"domain":"pr-4.shop.example.com","deploy_id":"d_bb22","image":"i:2","health":"healthy","since":"2026-12-17T11:00:00Z","expires_at":"2026-12-24T11:00:00Z","preview":"pr-4","hosts":["pr-4.shop.example.com"]}"#,
            ),
            app(
                r#"{"name":"noray","kind":"app","protected":false,"domain":"","deploy_id":"d_cc33","image":"ghcr.io/x/noray:v1","health":"healthy","since":"2026-12-16T10:00:00Z","ports":["8890","8809/udp"],"deployed_by":"ada"}"#,
            ),
            app(
                r#"{"name":"cms-web","kind":"app","protected":false,"domain":"cms.example.com","deploy_id":"d_dd44","image":"x:1","health":"healthy","group":"cms","service":"web","since":"2026-12-17T09:00:00Z","hosts":["cms.example.com"]}"#,
            ),
            app(
                r#"{"name":"cms-db","kind":"database","protected":true,"domain":"","deploy_id":"d_ee55","image":"postgres:17","health":"unhealthy","group":"cms","service":"db","since":"2026-12-17T09:00:00Z"}"#,
            ),
            app(
                r#"{"name":"broken","kind":"app","protected":false,"domain":"b.example.com","deploy_id":"","image":"","health":"unknown","since":"","latest":"failed","latest_at":"2026-12-17T08:00:00Z"}"#,
            ),
            app(
                r#"{"name":"warm","kind":"app","protected":false,"domain":"w.example.com","deploy_id":"d_ff66","image":"w:1","health":"healthy","since":"2026-12-17T07:00:00Z","needs":"restart","latest":"failed","latest_at":"2026-12-17T10:30:00Z"}"#,
            ),
        ]
    }

    #[test]
    fn services_become_one_project_and_previews_are_rows_of_their_own() {
        let rows = build_rows(&apps(), None);
        let by = |n: &str| rows.iter().find(|r| r.name == n).unwrap();
        assert_eq!(rows.len(), 6, "cms is one row, not two");
        let cms = by("cms");
        assert_eq!(
            (cms.services, cms.state),
            (2, State::Stopped),
            "the worst state of its services"
        );
        assert_eq!(cms.hosts, ["cms.example.com"]);
        assert_eq!(cms.image, "", "a project has no single image");
        let pv = by("shop--pr-4");
        assert_eq!(
            (pv.preview.as_deref(), pv.parent.as_deref()),
            (Some("pr-4"), Some("shop"))
        );
        assert_eq!(by("shop").hosts.len(), 2);
        assert_eq!(by("noray").ports, ["8890", "8809/udp"]);
        assert_eq!(by("broken").state, State::Failed);
        assert_eq!(by("warm").state, State::RestartNeeded);
        assert!(
            by("warm").last_deploy_failed,
            "the newest deploy was rejected while an old one runs"
        );
        assert_eq!(by("shop").deployed_by, "carlo");
    }

    #[test]
    fn previews_are_hidden_unless_asked_and_follow_their_app() {
        let rows = build_rows(&apps(), None);
        let names = |v: &[Row]| v.iter().map(|r| r.name.clone()).collect::<Vec<_>>();
        let plain = select(rows.clone(), None, None, false, Sort::Name);
        assert_eq!(names(&plain), ["broken", "cms", "noray", "shop", "warm"]);
        let with = select(rows.clone(), None, None, true, Sort::Name);
        assert_eq!(
            names(&with),
            ["broken", "cms", "noray", "shop", "shop--pr-4", "warm"]
        );
        // a prefix finds the app and its previews
        let sh = select(rows.clone(), Some("SH"), None, true, Sort::Name);
        assert_eq!(names(&sh), ["shop", "shop--pr-4"]);
        let failed = select(
            rows.clone(),
            None,
            State::parse("failed"),
            false,
            Sort::Name,
        );
        assert_eq!(names(&failed), ["broken"]);
        assert_eq!(State::parse("restart needed"), Some(State::RestartNeeded));
        assert_eq!(State::parse("nope"), None);
        let recent = select(rows, None, None, false, Sort::Deployed);
        assert_eq!(recent[0].name, "shop", "newest first: {:?}", names(&recent));
    }

    #[test]
    fn the_table_is_aligned_and_never_wider_than_the_terminal() {
        let now = parse_rfc3339("2026-12-17T13:00:00Z").unwrap();
        let rows = select(build_rows(&apps(), None), None, None, true, Sort::Name);
        for width in [120, 100, 80, 60] {
            let lines = table_lines(&rows, now, width, false, false);
            assert!(lines.len() > rows.len());
            for l in &lines {
                assert!(l.chars().count() <= width, "{width}: {l:?}");
            }
            assert!(lines[0].starts_with("NAME"), "{}", lines[0]);
        }
        let wide = table_lines(&rows, now, 160, false, false);
        let text = wide.join("\n");
        for want in [
            "shop",
            "running",
            "shop.example.com +1",
            "3h ago",
            "carlo",
            "build d_aa11",
            "└ pr-4",
            "expires in 6d",
        ] {
            assert!(text.contains(want), "{want} in\n{text}");
        }
        assert!(text.contains("PORTS") && text.contains("8890 +1"), "{text}");
        // columns line up: every row starts its second column at the same place
        let col = wide[0].find("STATE").unwrap();
        for l in &wide[1..] {
            assert_eq!(l.chars().nth(col - 1), Some(' '), "{l:?}");
        }
        // at 80 columns the long ones are cut with an ellipsis, not wrapped
        let narrow = table_lines(&rows, now, 80, false, false).join("\n");
        assert!(
            narrow.contains('…') || !narrow.contains("IMAGE"),
            "{narrow}"
        );
        // colour only when asked
        assert!(!text.contains('\u{1b}'));
        assert!(table_lines(&rows, now, 120, true, false)
            .join("\n")
            .contains("\u{1b}[32mrunning"));
    }

    #[test]
    fn a_very_narrow_terminal_drops_columns_instead_of_wrapping() {
        let now = parse_rfc3339("2026-12-17T13:00:00Z").unwrap();
        let rows = build_rows(&apps()[..1], None);
        let lines = table_lines(&rows, now, 50, false, false);
        for l in &lines {
            assert!(l.chars().count() <= 50, "{l:?}");
        }
        assert!(!lines[0].contains("IMAGE"), "{}", lines[0]);
        assert!(
            lines[0].contains("NAME") && lines[0].contains("STATE") && lines[0].contains("URL")
        );
    }

    #[test]
    fn json_has_the_same_fields_for_every_row_and_nothing_secret() {
        let rows = build_rows(&apps(), Some("prod"));
        let keys = |v: &Value| {
            let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
            k.sort();
            k
        };
        let first = keys(&row_json(&rows[0]));
        for r in &rows {
            assert_eq!(keys(&row_json(r)), first);
        }
        for want in [
            "name",
            "state",
            "services",
            "url",
            "urls",
            "ports",
            "deployed_at",
            "deployed_by",
            "image",
            "preview",
            "parent",
            "expires_at",
            "server",
        ] {
            assert!(first.contains(&want.to_owned()), "{want}");
        }
        let shop = row_json(rows.iter().find(|r| r.name == "shop").unwrap());
        assert_eq!(shop["state"], "running");
        assert_eq!(shop["server"], "prod");
        assert_eq!(shop["deployed_at"], "2026-12-17T10:00:00Z");
        assert_eq!(shop["urls"].as_array().unwrap().len(), 2);
        let text = serde_json::to_string(&rows.iter().map(row_json).collect::<Vec<_>>()).unwrap();
        assert!(!text.contains("token") && !text.contains("password"));
    }
}
