//! A tiny metrics sampler for the dashboard's Server screen and sparklines (ADR 0035, v3).
//!
//! Once a minute: the machine's CPU use, its memory in use, the disk of the data folder, the
//! daemon's own memory, what Docker holds besides the apps (its `docker` and `containerd`
//! services, running builds, and the containers Crabploy did not make), and each app's CPU use
//! and memory. The minute samples go into fixed
//! in-memory rings of 24 hours (1,440 points each); nothing is written to disk, and a restart
//! starts them empty. `metrics = false` in `server.toml` (or `ui = false`) turns it off.
//!
//! Memory "in use" is what Linux cannot take back at once: the disk cache and the like, which it
//! drops when a program needs the room, is counted apart, everywhere the same way. Counting it as
//! used made a server that had just built an image look full.
//!
//! Cost: one read of a few small `/proc` and cgroup files per minute (Docker's stats API only
//! where cgroup files cannot be read), and 2 x 1,440 x 2 bytes = 5.6 KB per series pair.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::state::State;

/// One sample a minute, 24 hours of them.
pub const POINTS: usize = 1_440;
pub const EVERY_SECS: i64 = 60;
/// A gap: the daemon was not running, or the value could not be read.
const NONE: u16 = u16::MAX;

/// A fixed ring of minute samples, oldest first when read. Values are small integers (tenths of
/// a percent, or MiB) so a series is 2,880 bytes whatever happens.
#[derive(Debug, Clone)]
pub struct Ring {
    buf: Vec<u16>,
    /// Index of the slot the next sample goes in.
    head: usize,
    /// How many slots hold data or gaps (at most POINTS).
    len: usize,
    /// The minute (Unix seconds / 60) of the newest slot.
    last_minute: Option<i64>,
}

impl Default for Ring {
    fn default() -> Self {
        Ring {
            buf: vec![NONE; POINTS],
            head: 0,
            len: 0,
            last_minute: None,
        }
    }
}

impl Ring {
    /// Record `value` for the minute of `at` (Unix seconds). Missed minutes become gaps; a
    /// second sample in the same minute replaces the first; a sample older than the newest one
    /// is ignored.
    pub fn push(&mut self, at: i64, value: Option<u16>) {
        let minute = at.div_euclid(EVERY_SECS);
        let v = value.map(|v| v.min(NONE - 1)).unwrap_or(NONE);
        match self.last_minute {
            Some(last) if minute < last => return,
            Some(last) if minute == last => {
                let i = (self.head + POINTS - 1) % POINTS;
                self.buf[i] = v;
                return;
            }
            Some(last) => {
                let gaps = ((minute - last - 1) as usize).min(POINTS);
                for _ in 0..gaps {
                    self.put(NONE);
                }
            }
            None => {}
        }
        self.put(v);
        self.last_minute = Some(minute);
    }

    fn put(&mut self, v: u16) {
        self.buf[self.head] = v;
        self.head = (self.head + 1) % POINTS;
        self.len = (self.len + 1).min(POINTS);
    }

    /// The last 24 hours up to `now`, oldest first, one value per `step` minutes (the average of
    /// the values in each step; `None` where a whole step is a gap). Minutes since the newest
    /// sample count as gaps, so a stopped series does not look current.
    pub fn read(&self, now: i64, step: usize) -> Vec<Option<u16>> {
        let step = step.clamp(1, POINTS);
        let now_minute = now.div_euclid(EVERY_SECS);
        let behind = match self.last_minute {
            Some(last) => (now_minute - last).clamp(0, POINTS as i64) as usize,
            None => POINTS,
        };
        // the window: POINTS minutes ending at `now`, of which the last `behind` are empty
        let kept = self.len.min(POINTS - behind);
        let mut minutes = vec![NONE; POINTS - behind - kept];
        let start = (self.head + POINTS - kept) % POINTS;
        minutes.extend((0..kept).map(|i| self.buf[(start + i) % POINTS]));
        minutes.extend(std::iter::repeat_n(NONE, behind));
        // newest step ends at `now`; the oldest may be partial and is dropped
        let skip = minutes.len() % step;
        minutes[skip..]
            .chunks(step)
            .map(|c| {
                let vals: Vec<u32> = c
                    .iter()
                    .filter(|v| **v != NONE)
                    .map(|v| *v as u32)
                    .collect();
                (!vals.is_empty()).then(|| (vals.iter().sum::<u32>() / vals.len() as u32) as u16)
            })
            .collect()
    }
}

/// CPU use and memory of one thing over time: tenths of a percent of the whole machine, and
/// MiB (memory) or tenths of a percent of the machine's memory (the host).
#[derive(Debug, Default)]
pub struct Series {
    pub cpu: Ring,
    pub mem: Ring,
    /// The latest values, exactly: CPU tenths of a percent, memory in bytes.
    pub cpu_now: Option<u16>,
    pub mem_now: Option<u64>,
    pub at: i64,
}

#[derive(Debug, Default)]
pub struct Metrics {
    pub inner: Mutex<Inner>,
}

#[derive(Debug, Default)]
pub struct Inner {
    pub host: Series,
    pub mem_total: Option<u64>,
    pub disk: Option<(u64, u64)>,
    pub daemon_rss: Option<u64>,
    pub docker: DockerMem,
    pub cache: Option<u64>,
    pub cpus: Option<u32>,
    pub apps: BTreeMap<String, Series>,
    /// How long the last sample took, in microseconds (the sampler's own cost).
    pub sample_micros: u64,
}

/// What Docker holds besides the apps.
#[derive(Debug, Default, Clone, PartialEq, Serialize)]
pub struct DockerMem {
    /// Docker's own programs (dockerd, containerd and its per-container shims); `null` where
    /// their cgroups cannot be read.
    pub engine: Option<u64>,
    /// Its port helpers: Docker runs one small `docker-proxy` program (two with IPv6) for every
    /// published port, so an app that publishes a range of ports pays for each one. Not part of
    /// `engine`.
    pub ports: Option<u64>,
    /// How many of them run.
    pub port_helpers: usize,
    /// The disk cache its programs filled. Linux takes it back when needed: not part of
    /// `engine`, nor of the machine's memory in use.
    pub engine_cache: Option<u64>,
    /// The steps of image builds that run right now.
    pub builds: Option<u64>,
    /// Running containers Crabploy did not make, the biggest first.
    pub others: Vec<OtherContainer>,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize)]
pub struct OtherContainer {
    /// Empty for a role that may not see it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub mem: u64,
}

/// What one sample saw.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Sample {
    pub at: i64,
    pub cpu_tenths: Option<u16>,
    pub mem_used: Option<u64>,
    pub mem_total: Option<u64>,
    pub disk: Option<(u64, u64)>,
    pub daemon_rss: Option<u64>,
    pub docker: DockerMem,
    /// Memory Linux uses as disk cache until a program needs it (part of what is free).
    pub cache: Option<u64>,
    pub cpus: Option<u32>,
    /// app -> (CPU tenths of a percent of the machine, memory bytes)
    pub apps: BTreeMap<String, (Option<u16>, Option<u64>)>,
}

impl Metrics {
    /// Keep one sample. Apps that are gone get gaps and are dropped once their 24 hours hold
    /// nothing.
    pub fn record(&self, s: &Sample) {
        let mut m = self.inner.lock().expect("metrics lock");
        let mem_pct = match (s.mem_used, s.mem_total) {
            (Some(u), Some(t)) if t > 0 => Some(((u as u128 * 1000) / t as u128) as u16),
            _ => None,
        };
        m.host.cpu.push(s.at, s.cpu_tenths);
        m.host.mem.push(s.at, mem_pct);
        m.host.cpu_now = s.cpu_tenths;
        m.host.mem_now = s.mem_used;
        m.host.at = s.at;
        m.mem_total = s.mem_total;
        m.disk = s.disk;
        m.daemon_rss = s.daemon_rss;
        m.docker = s.docker.clone();
        m.cache = s.cache;
        m.cpus = s.cpus;
        for (app, (cpu, mem)) in &s.apps {
            let e = m.apps.entry(app.clone()).or_default();
            e.cpu.push(s.at, *cpu);
            e.mem.push(s.at, mem.map(|b| (b / (1024 * 1024)) as u16));
            e.cpu_now = *cpu;
            e.mem_now = *mem;
            e.at = s.at;
        }
        let at = s.at;
        m.apps.retain(|name, e| {
            if s.apps.contains_key(name) {
                return true;
            }
            e.cpu.push(at, None);
            e.mem.push(at, None);
            e.cpu_now = None;
            e.mem_now = None;
            e.cpu.read(at, POINTS).iter().any(Option::is_some)
        });
    }
}

// ---- reading the numbers -------------------------------------------------------------------------

/// `/proc/stat`'s first line: (busy, total) jiffies, and the number of `cpuN` lines.
pub fn parse_proc_stat(text: &str) -> Option<((u64, u64), u32)> {
    let mut lines = text.lines();
    let first = lines.next()?;
    let mut f = first.split_whitespace();
    if f.next()? != "cpu" {
        return None;
    }
    let v: Vec<u64> = f.filter_map(|x| x.parse().ok()).collect();
    if v.len() < 4 {
        return None;
    }
    // user nice system idle iowait irq softirq steal (guest time is already in user/nice)
    let total: u64 = v.iter().take(8).sum();
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    let cpus = text
        .lines()
        .filter(|l| l.starts_with("cpu") && l.as_bytes().get(3).is_some_and(u8::is_ascii_digit))
        .count() as u32;
    Some(((total - idle, total), cpus.max(1)))
}

/// `/proc/meminfo`: (used, total, cache) bytes. Used is total - available; cache is the part of
/// what is available that Linux keeps files in until it is needed.
pub fn parse_meminfo(text: &str) -> Option<(u64, u64, u64)> {
    let kb = |name: &str| -> Option<u64> {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))
            .and_then(|r| r.split_whitespace().next()?.parse::<u64>().ok())
            .map(|k| k * 1024)
    };
    let total = kb("MemTotal")?;
    let available = kb("MemAvailable")?;
    let free = kb("MemFree").unwrap_or(available);
    Some((
        total.saturating_sub(available),
        total,
        available.saturating_sub(free),
    ))
}

/// `VmRSS` from `/proc/self/status`, in bytes.
pub fn parse_vmrss(text: &str) -> Option<u64> {
    text.lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .and_then(|r| r.split_whitespace().next()?.parse::<u64>().ok())
        .map(|k| k * 1024)
}

/// A cgroup v2 `cpu.stat`: `usage_usec`, in nanoseconds.
pub fn parse_cgroup_cpu(text: &str) -> Option<u64> {
    text.lines()
        .find_map(|l| l.strip_prefix("usage_usec "))
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|us| us * 1000)
}

/// What a cgroup really holds and what Linux can take back from it: (used, cache) bytes, from
/// `memory.current` and `memory.stat`. The cache is its file pages and the kernel's reclaimable
/// records of them, the same things `MemAvailable` counts as available for the whole machine.
/// `docker stats` leaves out only half of the file pages (`inactive_file`), so it says more.
pub fn cgroup_memory(current: &str, stat: &str) -> Option<(u64, u64)> {
    let cur: u64 = current.trim().parse().ok()?;
    let cache: u64 = stat
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(k, _)| RECLAIMABLE.contains(k))
        .filter_map(|(_, v)| v.trim().parse::<u64>().ok())
        .sum();
    Some((cur.saturating_sub(cache), cache.min(cur)))
}

const RECLAIMABLE: [&str; 3] = ["inactive_file", "active_file", "slab_reclaimable"];

/// Docker's one-shot stats JSON: (CPU nanoseconds used so far, memory bytes like [`cgroup_memory`]).
pub fn parse_docker_stats(v: &serde_json::Value) -> (Option<u64>, Option<u64>) {
    let cpu = v["cpu_stats"]["cpu_usage"]["total_usage"].as_u64();
    let usage = v["memory_stats"]["usage"].as_u64();
    let stats = &v["memory_stats"]["stats"];
    let cache: u64 = RECLAIMABLE
        .iter()
        .filter_map(|k| {
            stats[*k]
                .as_u64()
                .or_else(|| stats[format!("total_{k}")].as_u64())
        })
        .sum();
    (cpu, usage.map(|u| u.saturating_sub(cache)))
}

/// Share of the machine used between two readings of a busy counter, in tenths of a percent.
pub fn share_tenths(busy_delta: u64, total_delta: u64) -> Option<u16> {
    (total_delta > 0).then(|| ((busy_delta as u128 * 1000 / total_delta as u128).min(1000)) as u16)
}

// ---- the sampler -----------------------------------------------------------------------------------

/// What the previous sample saw, to turn the CPU counters into a rate.
#[derive(Default)]
struct Previous {
    host: Option<(u64, u64)>,
    /// container id -> (CPU nanoseconds, when)
    containers: BTreeMap<String, (u64, Instant)>,
}

fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// Used and total bytes of the filesystem that holds `path`.
pub fn disk_usage(path: &std::path::Path) -> Option<(u64, u64)> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `st` a writable statvfs.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let frsize = st.f_frsize as u64;
    let total = st.f_blocks as u64 * frsize;
    let free = st.f_bfree as u64 * frsize;
    Some((total.saturating_sub(free), total))
}

/// A container's CPU nanoseconds and memory from its cgroup v2 files (systemd or cgroupfs
/// layout), if this machine has them.
fn cgroup_reading(id: &str) -> Option<(u64, u64)> {
    for dir in [
        format!("/sys/fs/cgroup/system.slice/docker-{id}.scope"),
        format!("/sys/fs/cgroup/docker/{id}"),
    ] {
        let Some(cpu) = read(&format!("{dir}/cpu.stat")).and_then(|t| parse_cgroup_cpu(&t)) else {
            continue;
        };
        let (mem, _) = cgroup_dir(std::path::Path::new(&dir))?;
        return Some((cpu, mem));
    }
    None
}

fn cgroup_dir(dir: &std::path::Path) -> Option<(u64, u64)> {
    cgroup_memory(
        &std::fs::read_to_string(dir.join("memory.current")).ok()?,
        &std::fs::read_to_string(dir.join("memory.stat")).unwrap_or_default(),
    )
}

/// Docker's own (used, cache) memory: the `docker` and `containerd` services' cgroups under
/// `root` (systemd's layout; containerd's cgroup also holds the per-container shims). `None`
/// where neither is there, e.g. without systemd.
pub fn engine_memory(root: &std::path::Path) -> Option<(u64, u64)> {
    ["docker.service", "containerd.service"]
        .iter()
        .filter_map(|unit| cgroup_dir(&root.join("system.slice").join(unit)))
        .reduce(|a, b| (a.0 + b.0, a.1 + b.1))
}

/// Memory of Docker's `docker-proxy` programs, and how many run: what each holds itself (its
/// anonymous pages and page tables), not the program file they all share.
fn port_helpers(service: &std::path::Path, proc: &std::path::Path) -> (u64, usize) {
    let pids = std::fs::read_to_string(service.join("cgroup.procs")).unwrap_or_default();
    pids.lines()
        .filter_map(|pid| std::fs::read_to_string(proc.join(pid.trim()).join("status")).ok())
        .filter(|s| s.lines().next() == Some("Name:\tdocker-proxy"))
        .fold((0, 0), |(sum, n), s| {
            let own: u64 = s
                .lines()
                .filter_map(|l| l.split_once(':'))
                .filter(|(k, _)| ["RssAnon", "VmPTE"].contains(k))
                .filter_map(|(_, v)| v.split_whitespace().next()?.parse::<u64>().ok())
                .sum();
            (sum + own * 1024, n + 1)
        })
}

/// Memory of the image builds that run now. BuildKit runs each step in a cgroup next to the
/// containers', with an id no container has: `system.slice/docker-<id>.scope` (or `buildkit-`)
/// under systemd, `docker/buildkit/<id>` without it. `containers` are the ids Docker lists.
pub fn builds_memory(root: &std::path::Path, containers: &HashSet<String>) -> Option<u64> {
    let mut total = None;
    let mut add = |dir: std::path::PathBuf| {
        if let Some((used, _)) = cgroup_dir(&dir) {
            total = Some(total.unwrap_or(0) + used);
        }
    };
    let names = |dir: &std::path::Path| -> Vec<String> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .collect()
    };
    let slice = root.join("system.slice");
    for n in names(&slice) {
        let Some(scope) = n.strip_suffix(".scope") else {
            continue;
        };
        let step = scope.starts_with("buildkit-")
            || scope
                .strip_prefix("docker-")
                .is_some_and(|id| !containers.contains(id));
        if step {
            add(slice.join(&n));
        }
    }
    add(root.join("docker").join("buildkit"));
    total
}

async fn sample(state: &State, prev: &mut Previous, ncpu: u32) -> Sample {
    let mut s = Sample {
        at: state.now(),
        ..Default::default()
    };
    if let Some(((busy, total), cpus)) = read("/proc/stat").and_then(|t| parse_proc_stat(&t)) {
        if let Some((pb, pt)) = prev.host {
            s.cpu_tenths = share_tenths(busy.saturating_sub(pb), total.saturating_sub(pt));
        }
        prev.host = Some((busy, total));
        s.cpus = Some(cpus);
    }
    if let Some((used, total, cache)) = read("/proc/meminfo").and_then(|t| parse_meminfo(&t)) {
        s.mem_used = Some(used);
        s.mem_total = Some(total);
        s.cache = Some(cache);
    }
    s.disk = disk_usage(&state.cfg.data_dir);
    s.daemon_rss = read("/proc/self/status").and_then(|t| parse_vmrss(&t));
    let cgroups = std::path::Path::new("/sys/fs/cgroup");
    if let Some((used, cache)) = engine_memory(cgroups) {
        let (ports, helpers) = port_helpers(
            &cgroups.join("system.slice/docker.service"),
            std::path::Path::new("/proc"),
        );
        s.docker.engine = Some(used.saturating_sub(ports));
        s.docker.ports = (helpers > 0).then_some(ports.min(used));
        s.docker.port_helpers = helpers;
        s.docker.engine_cache = Some(cache);
    }
    let ncpu = s.cpus.unwrap_or(ncpu).max(1) as u64;

    // each app's running containers, summed per app; the others one by one
    let Ok(list) = state.docker.list_all(false).await else {
        return s;
    };
    s.docker.builds = builds_memory(cgroups, &list.iter().map(|c| c.id.clone()).collect());
    let now = Instant::now();
    let mut seen = BTreeMap::new();
    for c in list.iter().filter(|c| c.state == "running") {
        let ours = c.labels.get(crate::docker::LABEL_SERVER) == Some(&state.cfg.server_id);
        let app = c.labels.get(crate::docker::LABEL_APP).filter(|_| ours);
        if c.labels.contains_key(crate::docker::LABEL_HELPER) {
            continue;
        }
        let reading = match cgroup_reading(&c.id) {
            Some(r) => Some(r),
            None => match state.docker.stats_once(&c.id).await {
                Ok(v) => match parse_docker_stats(&v) {
                    (Some(cpu), Some(mem)) => Some((cpu, mem)),
                    _ => None,
                },
                Err(_) => None,
            },
        };
        let Some((cpu_ns, mem)) = reading else {
            continue;
        };
        let Some(app) = app else {
            s.docker.others.push(OtherContainer {
                name: c.name.clone(),
                mem,
            });
            continue;
        };
        let cpu = prev.containers.get(&c.id).and_then(|(p, when)| {
            let wall = now.duration_since(*when).as_nanos() as u64 * ncpu;
            share_tenths(cpu_ns.saturating_sub(*p), wall)
        });
        seen.insert(c.id.clone(), (cpu_ns, now));
        let e = s.apps.entry(app.clone()).or_insert((None, Some(0)));
        e.0 = match (e.0, cpu) {
            (Some(a), Some(b)) => Some(a.saturating_add(b)),
            (a, b) => a.or(b),
        };
        e.1 = Some(e.1.unwrap_or(0) + mem);
    }
    s.docker
        .others
        .sort_by(|a, b| b.mem.cmp(&a.mem).then(a.name.cmp(&b.name)));
    prev.containers = seen;
    s
}

/// Sample every `every` until the daemon stops. The first sample is taken at once (CPU rates
/// need two, so they appear from the second minute).
pub async fn sampler(state: Arc<State>, every: Duration) {
    let mut prev = Previous::default();
    let ncpu = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1);
    let mut tick = tokio::time::interval(every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let t = Instant::now();
        let s = sample(&state, &mut prev, ncpu).await;
        state.metrics.record(&s);
        state
            .metrics
            .inner
            .lock()
            .expect("metrics lock")
            .sample_micros = t.elapsed().as_micros() as u64;
    }
}

// ---- the API ----------------------------------------------------------------------------------------

#[derive(Serialize)]
pub struct MetricsResponse {
    pub ok: bool,
    /// Seconds between two points in the arrays.
    pub step_secs: i64,
    /// The time of the last point (Unix seconds).
    pub now: i64,
    pub host: HostMetrics,
    pub apps: BTreeMap<String, AppMetrics>,
}

#[derive(Serialize)]
pub struct HostMetrics {
    pub cpus: Option<u32>,
    /// Tenths of a percent of the whole machine, oldest first, `null` for a gap.
    pub cpu: Vec<Option<u16>>,
    /// Tenths of a percent of the machine's memory in use.
    pub mem: Vec<Option<u16>>,
    pub cpu_now: Option<u16>,
    pub mem_used: Option<u64>,
    pub mem_total: Option<u64>,
    pub disk_used: Option<u64>,
    pub disk_total: Option<u64>,
    pub daemon_rss: Option<u64>,
    /// What Docker holds besides the apps.
    pub docker: DockerMem,
    /// The part of the free memory Linux keeps files in until it is needed.
    pub cache: Option<u64>,
    pub sample_micros: u64,
}

#[derive(Serialize)]
pub struct AppMetrics {
    pub cpu: Vec<Option<u16>>,
    /// MiB.
    pub mem: Vec<Option<u16>>,
    pub cpu_now: Option<u16>,
    pub mem_now: Option<u64>,
}

/// `GET /v1/metrics[?step=<minutes>][&apps=0|now]`: the last 24 hours, one point per `step`
/// minutes (1 by default; the Apps list asks for 30). `apps=0` leaves the apps out, `apps=now`
/// gives only their current values (the Server screen's memory by app). `names`: may this role
/// see what the containers Crabploy did not make are called?
pub fn response(metrics: &Metrics, now: i64, query: Option<&str>, names: bool) -> MetricsResponse {
    let param = |name: &str| -> Option<String> {
        query?
            .split('&')
            .find_map(|kv| kv.strip_prefix(&format!("{name}=")))
            .map(str::to_owned)
    };
    let step: usize = param("step")
        .and_then(|s| s.parse().ok())
        .unwrap_or(1)
        .clamp(1, 240);
    let apps = param("apps");
    let with_apps = apps.as_deref() != Some("0");
    let arrays = apps.as_deref() != Some("now");
    let m = metrics.inner.lock().expect("metrics lock");
    let mut docker = m.docker.clone();
    if !names {
        docker.others.iter_mut().for_each(|o| o.name.clear());
    }
    MetricsResponse {
        ok: true,
        step_secs: step as i64 * EVERY_SECS,
        now,
        host: HostMetrics {
            cpus: m.cpus,
            cpu: m.host.cpu.read(now, step),
            mem: m.host.mem.read(now, step),
            cpu_now: m.host.cpu_now,
            mem_used: m.host.mem_now,
            mem_total: m.mem_total,
            disk_used: m.disk.map(|d| d.0),
            disk_total: m.disk.map(|d| d.1),
            daemon_rss: m.daemon_rss,
            docker,
            cache: m.cache,
            sample_micros: m.sample_micros,
        },
        apps: if with_apps {
            m.apps
                .iter()
                .map(|(name, s)| {
                    (
                        name.clone(),
                        AppMetrics {
                            cpu: if arrays {
                                s.cpu.read(now, step)
                            } else {
                                Vec::new()
                            },
                            mem: if arrays {
                                s.mem.read(now, step)
                            } else {
                                Vec::new()
                            },
                            cpu_now: s.cpu_now,
                            mem_now: s.mem_now,
                        },
                    )
                })
                .collect()
        } else {
            BTreeMap::new()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_800_000_000; // a whole minute

    fn vals(r: &Ring, now: i64, step: usize) -> Vec<Option<u16>> {
        r.read(now, step)
    }

    #[test]
    fn a_day_of_minutes_reads_back_in_order_and_older_ones_fall_off() {
        let mut r = Ring::default();
        // 1,500 minutes: the first 60 are older than 24 hours by the end
        for i in 0..1_500i64 {
            r.push(T0 + i * 60, Some((i % 1000) as u16));
        }
        let now = T0 + 1_499 * 60;
        let v = vals(&r, now, 1);
        assert_eq!(v.len(), POINTS);
        assert_eq!(v[0], Some(60), "the oldest kept minute is 24 hours back");
        assert_eq!(
            v[POINTS - 1],
            Some(499),
            "the newest is the last pushed (1499 % 1000)"
        );
        assert!(v.windows(2).all(|w| w[0].is_some() && w[1].is_some()));
    }

    #[test]
    fn missed_minutes_are_gaps_and_a_stopped_series_does_not_look_current() {
        let mut r = Ring::default();
        r.push(T0, Some(10));
        r.push(T0 + 60, Some(20));
        // the daemon was away for 3 minutes
        r.push(T0 + 5 * 60, Some(50));
        let v = vals(&r, T0 + 5 * 60, 1);
        assert_eq!(
            &v[POINTS - 6..],
            &[Some(10), Some(20), None, None, None, Some(50)]
        );
        // 10 minutes later nothing new was recorded: the newest 10 minutes are gaps
        let later = vals(&r, T0 + 15 * 60, 1);
        assert_eq!(later[POINTS - 11], Some(50));
        assert!(later[POINTS - 10..].iter().all(Option::is_none));
        // a gap longer than the whole window leaves only gaps before the new value
        r.push(T0 + 5 * 60 + 3 * 86_400, Some(7));
        let v = vals(&r, T0 + 5 * 60 + 3 * 86_400, 1);
        assert_eq!(v[POINTS - 1], Some(7));
        assert!(v[..POINTS - 1].iter().all(Option::is_none));
    }

    #[test]
    fn a_second_sample_in_the_same_minute_replaces_the_first_and_an_older_one_is_ignored() {
        let mut r = Ring::default();
        r.push(T0, Some(1));
        r.push(T0 + 30, Some(2));
        r.push(T0 - 60, Some(9));
        assert_eq!(&vals(&r, T0, 1)[POINTS - 2..], &[None, Some(2)]);
    }

    #[test]
    fn steps_average_what_was_seen_and_end_at_now() {
        let mut r = Ring::default();
        for (i, v) in [Some(10), Some(20), None, Some(40), Some(50), Some(60)]
            .into_iter()
            .enumerate()
        {
            r.push(T0 + i as i64 * 60, v);
        }
        let v = vals(&r, T0 + 5 * 60, 3);
        assert_eq!(v.len(), POINTS / 3);
        // the last two steps: (10, 20, gap) -> 15 and (40, 50, 60) -> 50
        assert_eq!(&v[v.len() - 2..], &[Some(15), Some(50)]);
        assert_eq!(vals(&r, T0 + 5 * 60, 30).len(), 48);
    }

    #[test]
    fn an_app_that_is_gone_gets_gaps_then_is_forgotten_after_a_day() {
        let m = Metrics::default();
        let mut s = Sample {
            at: T0,
            ..Default::default()
        };
        s.apps
            .insert("shop".into(), (Some(25), Some(64 * 1024 * 1024)));
        m.record(&s);
        let r = response(&m, T0, None, true);
        assert_eq!(r.apps["shop"].mem[POINTS - 1], Some(64));
        assert_eq!(r.apps["shop"].cpu_now, Some(25));
        // it stops: an hour later it is still listed, with gaps and no current value
        s.apps.clear();
        s.at = T0 + 3_600;
        m.record(&s);
        let r = response(&m, T0 + 3_600, None, true);
        assert_eq!(r.apps["shop"].cpu_now, None);
        assert_eq!(r.apps["shop"].cpu[POINTS - 1], None);
        // a day later its 24 hours hold nothing and it goes
        s.at = T0 + 86_400 + 60;
        m.record(&s);
        assert!(response(&m, s.at, None, true).apps.is_empty());
    }

    #[test]
    fn a_day_of_every_series_stays_small() {
        // 2 rings per series, u16 each: the host plus 50 apps is well under 1 MB
        let per_series = 2 * POINTS * std::mem::size_of::<u16>();
        assert!(per_series * 51 < 300 * 1024, "{per_series}");
        assert_eq!(Ring::default().buf.capacity(), POINTS);
    }

    #[test]
    fn proc_and_cgroup_files_are_read_like_the_kernel_writes_them() {
        let stat = "cpu  4705 356 584 3699 23 0 7 0 0 0\ncpu0 2000 100 300 1800 10 0 3 0 0 0\ncpu1 2705 256 284 1899 13 0 4 0 0 0\nintr 1\n";
        let ((busy, total), cpus) = parse_proc_stat(stat).unwrap();
        assert_eq!(
            (busy, total, cpus),
            (4705 + 356 + 584 + 7, 4705 + 356 + 584 + 3699 + 23 + 7, 2)
        );
        assert_eq!(share_tenths(50, 200), Some(250));
        assert_eq!(share_tenths(5, 0), None);

        let meminfo = "MemTotal:        2048000 kB\nMemFree:          100000 kB\nMemAvailable:    1024000 kB\nBuffers:            2000 kB\n";
        assert_eq!(
            parse_meminfo(meminfo),
            Some((1024000 * 1024, 2048000 * 1024, 924000 * 1024))
        );
        assert_eq!(
            parse_vmrss("Name:\tcrabployd\nVmRSS:\t    2048 kB\n"),
            Some(2048 * 1024)
        );

        assert_eq!(
            parse_cgroup_cpu("usage_usec 1500\nuser_usec 1000\nsystem_usec 500\n"),
            Some(1_500_000)
        );
        assert_eq!(
            cgroup_memory(
                "10485760\n",
                "anon 5\nfile 6\ninactive_file 1048576\nactive_file 524288\nslab_reclaimable 524288\n"
            ),
            Some((8 << 20, 2 << 20)),
            "file pages and their records are cache, busy or not"
        );
        assert_eq!(
            cgroup_memory("10\n", "active_file 4096\n"),
            Some((0, 10)),
            "read a moment apart, the two files can disagree"
        );

        let docker = serde_json::json!({
            "cpu_stats": {"cpu_usage": {"total_usage": 123456789}},
            "memory_stats": {"usage": 10485760, "stats": {"inactive_file": 1048576, "active_file": 1048576}}
        });
        assert_eq!(
            parse_docker_stats(&docker),
            (Some(123456789), Some(8 * 1024 * 1024))
        );
        // cgroup v1 names the page cache total_inactive_file
        let v1 = serde_json::json!({"cpu_stats": {"cpu_usage": {"total_usage": 1}}, "memory_stats": {"usage": 100, "stats": {"total_inactive_file": 40}}});
        assert_eq!(parse_docker_stats(&v1), (Some(1), Some(60)));
    }

    #[test]
    fn dockers_own_memory_and_the_builds_are_read_apart_from_the_containers() {
        let root = std::env::temp_dir().join(format!("crabploy-engine-mem-{}", std::process::id()));
        let unit = |name: &str, current: &str, stat: &str| {
            let d = root.join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("memory.current"), current).unwrap();
            std::fs::write(d.join("memory.stat"), stat).unwrap();
        };
        assert_eq!(
            engine_memory(&root),
            None,
            "no systemd services: unknown, not zero"
        );
        // after a build Docker's cgroup is mostly files it read and wrote, still "active"
        unit(
            "system.slice/docker.service",
            "2147483648\n",
            "anon 1\ninactive_file 1073741824\nactive_file 969932800\n",
        );
        unit(
            "system.slice/containerd.service",
            "52428800\n",
            "inactive_file 0\n",
        );
        assert_eq!(engine_memory(&root), Some((149 << 20, 1949 << 20)));

        // one helper per published port, apart from Docker's main program
        for (pid, name) in [(1, "dockerd"), (2, "docker-proxy"), (3, "docker-proxy")] {
            let d = root.join("proc").join(pid.to_string());
            std::fs::create_dir_all(&d).unwrap();
            let status = format!(
                "Name:\t{name}\nRssAnon:\t    3000 kB\nRssFile:\t 900 kB\nVmPTE:\t 72 kB\n"
            );
            std::fs::write(d.join("status"), status).unwrap();
        }
        let service = root.join("system.slice/docker.service");
        std::fs::write(service.join("cgroup.procs"), "1\n2\n3\n").unwrap();
        assert_eq!(
            port_helpers(&service, &root.join("proc")),
            (2 * 3072 * 1024, 2)
        );

        let known = HashSet::from(["c0ffee".to_owned()]);
        unit("system.slice/docker-c0ffee.scope", "1000\n", "");
        assert_eq!(
            builds_memory(&root, &known),
            None,
            "a container is no build"
        );
        unit("system.slice/docker-f00d.scope", "30\n", "");
        unit("system.slice/buildkit-beef.scope", "4\n", "");
        unit("docker/buildkit", "500\n", "");
        assert_eq!(builds_memory(&root, &known), Some(534));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
