//! Host routing, forwarding, health-checked swap and draining
//! (ADR 0012 proofs 2, 3, 4; conformance rows from ADR 0021).

use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use arc_swap::ArcSwap;
use bytes::Bytes;
use http_body_util::{combinators::BoxBody, BodyExt, Full};
use hyper::body::{Body, Frame, Incoming};
use hyper::header::{HeaderName, HeaderValue, ACCEPT, CONNECTION, HOST, UPGRADE};
use hyper::{HeaderMap, Method, Request, Response, StatusCode, Uri, Version};
use hyper_util::client::legacy::{connect::HttpConnector, Client};
use hyper_util::rt::{TokioExecutor, TokioIo};
use tokio::sync::Notify;

use crate::health::{wait_until_healthy, HealthError, HealthOpts};
use crate::page::{wants_html, Problem};

pub type RespBody = BoxBody<Bytes, hyper::Error>;

/// The proxy's own answer when it cannot hand a request to an app: a page for a browser, the
/// short text for anything else (scripts, health checks). The status is the same either way.
fn problem(p: Problem, html: bool, host: &str) -> Response<RespBody> {
    let mut b = Response::builder()
        .status(p.status())
        .header("cache-control", "no-store");
    if p == Problem::Restarting {
        b = b.header("retry-after", "5");
    }
    let body = if html {
        b = b
            .header("content-type", "text/html; charset=utf-8")
            .header("x-content-type-options", "nosniff")
            .header(
                "content-security-policy",
                "default-src 'none'; style-src 'unsafe-inline'; form-action 'none'; frame-ancestors 'none'; base-uri 'none'",
            );
        Bytes::from(p.page(host))
    } else {
        b = b.header("content-type", "text/plain; charset=utf-8");
        Bytes::from_static(p.text().as_bytes())
    };
    b.body(Full::new(body).map_err(|n| match n {}).boxed())
        .expect("static response")
}

fn full(status: StatusCode, msg: &'static str) -> Response<RespBody> {
    Response::builder()
        .status(status)
        .header("content-type", "text/plain; charset=utf-8")
        .body(
            Full::new(Bytes::from_static(msg.as_bytes()))
                .map_err(|n| match n {})
                .boxed(),
        )
        .expect("static response")
}

/// One running backend. `inflight` counts requests (until their response body is done).
pub struct Target {
    pub addr: SocketAddr,
    inflight: AtomicUsize,
    draining: AtomicBool,
    /// The container behind `addr` stopped and is not confirmed back: nothing is sent to
    /// `addr`, which Docker may have handed to another container meanwhile.
    down: AtomicBool,
    idle: Notify,
}

impl Target {
    pub fn new(addr: SocketAddr) -> Arc<Self> {
        Arc::new(Self {
            addr,
            inflight: AtomicUsize::new(0),
            draining: AtomicBool::new(false),
            down: AtomicBool::new(false),
            idle: Notify::new(),
        })
    }

    pub fn is_down(&self) -> bool {
        self.down.load(Ordering::SeqCst)
    }

    /// Take a slot. Returns None if the target started draining: the caller must
    /// re-read the route table (which already points at the new target).
    fn acquire(self: &Arc<Self>) -> Option<Guard> {
        self.inflight.fetch_add(1, Ordering::SeqCst);
        if self.draining.load(Ordering::SeqCst) {
            self.release();
            return None;
        }
        Some(Guard(self.clone()))
    }

    fn release(&self) {
        if self.inflight.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.idle.notify_waiters();
        }
    }

    pub fn inflight(&self) -> usize {
        self.inflight.load(Ordering::SeqCst)
    }

    /// Stop taking new requests, then wait for the in-flight ones.
    /// Returns how many were still running when the timeout hit (0 = clean drain).
    pub async fn drain(&self, timeout: Duration) -> usize {
        self.draining.store(true, Ordering::SeqCst);
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.idle.notified();
            tokio::pin!(notified);
            // Register interest before checking, so a release in between is not lost.
            notified.as_mut().enable();
            let n = self.inflight.load(Ordering::SeqCst);
            if n == 0 {
                return 0;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return self.inflight.load(Ordering::SeqCst);
            }
        }
    }
}

struct Guard(Arc<Target>);
impl Drop for Guard {
    fn drop(&mut self) {
        self.0.release();
    }
}

/// Response body that holds the in-flight slot until the body is finished or dropped
/// (so a draining target waits for streaming responses, not just headers).
struct Tracked {
    inner: RespBody,
    _guard: Guard,
}
impl Body for Tracked {
    type Data = Bytes;
    type Error = hyper::Error;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, hyper::Error>>> {
        Pin::new(&mut self.inner).poll_frame(cx)
    }
    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }
    fn size_hint(&self) -> hyper::body::SizeHint {
        self.inner.size_hint()
    }
}

/// A request body on its way to a backend, cut off when it arrives too slowly (see
/// `RouterOpts::body_window`).
pub struct Paced {
    inner: Incoming,
    window: Duration,
    min_bytes: u64,
    seen: u64,
    deadline: Pin<Box<tokio::time::Sleep>>,
    /// True while we are waiting on the client (the last poll found nothing to send). Time spent
    /// otherwise is the backend not asking for more (busy, or back-pressure): not the client's
    /// fault, so the window starts over when the backend comes back.
    waiting: bool,
}

impl Paced {
    fn new(inner: Incoming, window: Duration, min_bytes: u64) -> Self {
        Self {
            inner,
            window,
            min_bytes,
            seen: 0,
            deadline: Box::pin(tokio::time::sleep(window)),
            waiting: false,
        }
    }

    fn restart_window(&mut self, now: tokio::time::Instant) {
        self.seen = 0;
        self.deadline.as_mut().reset(now + self.window);
    }
}

/// The client sent its request body too slowly.
#[derive(Debug)]
pub struct TooSlow;
impl std::fmt::Display for TooSlow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the request body arrived too slowly")
    }
}
impl std::error::Error for TooSlow {}

impl Body for Paced {
    type Data = Bytes;
    type Error = Box<dyn std::error::Error + Send + Sync>;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let this = &mut *self;
        if !this.waiting && this.deadline.is_elapsed() {
            this.restart_window(tokio::time::Instant::now());
        }
        match Pin::new(&mut this.inner).poll_frame(cx) {
            Poll::Ready(Some(Ok(frame))) => {
                this.waiting = false;
                if let Some(data) = frame.data_ref() {
                    this.seen += data.len() as u64;
                }
                return Poll::Ready(Some(Ok(frame)));
            }
            Poll::Ready(Some(Err(e))) => return Poll::Ready(Some(Err(e.into()))),
            Poll::Ready(None) => return Poll::Ready(None),
            Poll::Pending => this.waiting = true,
        }
        // Waiting on the client: each window must have brought enough bytes.
        loop {
            match this.deadline.as_mut().poll(cx) {
                Poll::Ready(()) => {
                    if this.seen < this.min_bytes {
                        return Poll::Ready(Some(Err(Box::new(TooSlow))));
                    }
                    this.restart_window(tokio::time::Instant::now());
                }
                Poll::Pending => return Poll::Pending,
            }
        }
    }
    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }
    fn size_hint(&self) -> hyper::body::SizeHint {
        self.inner.size_hint()
    }
}

/// Is `T` somewhere in this error's chain of causes?
fn caused_by<T: std::error::Error + 'static>(e: &(dyn std::error::Error + 'static)) -> bool {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(err) = cur {
        if err.is::<T>() {
            return true;
        }
        cur = err.source();
    }
    false
}

#[derive(Debug)]
pub enum SwapError {
    Unhealthy(HealthError),
    /// The route table itself is invalid (empty, duplicate or malformed prefix).
    BadRoutes(String),
}
impl std::fmt::Display for SwapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SwapError::Unhealthy(e) => write!(f, "{e}"),
            SwapError::BadRoutes(e) => write!(f, "invalid routes: {e}"),
        }
    }
}
impl std::error::Error for SwapError {}

#[derive(Debug, Clone, Copy)]
pub struct SwapReport {
    /// Requests still running on the old target when the drain timeout hit (0 = clean).
    pub abandoned: usize,
    pub had_previous: bool,
}

/// One route of an app: requests whose path starts with `prefix` (on a segment boundary) go to
/// `addr`. `prefix` "/" matches everything. With `strip_prefix` the prefix is removed from the
/// path before it is forwarded (`/api/users` becomes `/users`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteSpec {
    pub prefix: String,
    pub strip_prefix: bool,
    pub addr: SocketAddr,
}

impl RouteSpec {
    /// The single catch-all route most apps have.
    pub fn root(addr: SocketAddr) -> Self {
        Self {
            prefix: "/".into(),
            strip_prefix: false,
            addr,
        }
    }
}

#[derive(Clone)]
struct RouteEntry {
    prefix: String,
    strip: bool,
    target: Arc<Target>,
}

/// The routes of one host, longest prefix first, so the first match is the most specific.
struct HostRoutes {
    entries: Vec<RouteEntry>,
}

/// Trim a trailing slash (except for "/") and check the prefix is something we can match on.
fn clean_prefix(prefix: &str) -> Result<String, String> {
    if !prefix.starts_with('/') {
        return Err(format!("prefix {prefix:?} must start with '/'"));
    }
    if prefix.contains(['?', '#']) || prefix.contains("//") {
        return Err(format!("prefix {prefix:?} must be a plain path"));
    }
    if prefix.split('/').any(|seg| seg == "." || seg == "..") {
        return Err(format!("prefix {prefix:?} must not contain dot segments"));
    }
    let t = prefix.trim_end_matches('/');
    Ok(if t.is_empty() {
        "/".into()
    } else {
        t.to_owned()
    })
}

impl HostRoutes {
    fn new(specs: &[RouteSpec]) -> Result<Self, String> {
        if specs.is_empty() {
            return Err("an app needs at least one route".into());
        }
        let mut entries = Vec::with_capacity(specs.len());
        for spec in specs {
            let prefix = clean_prefix(&spec.prefix)?;
            if entries.iter().any(|e: &RouteEntry| e.prefix == prefix) {
                return Err(format!("duplicate prefix {prefix:?}"));
            }
            entries.push(RouteEntry {
                strip: spec.strip_prefix && prefix != "/",
                prefix,
                target: Target::new(spec.addr),
            });
        }
        // Longest prefix first; the order among equal lengths cannot matter (no duplicates).
        entries.sort_by_key(|e| std::cmp::Reverse(e.prefix.len()));
        Ok(Self { entries })
    }

    fn find(&self, path: &str) -> Option<&RouteEntry> {
        self.entries
            .iter()
            .find(|e| prefix_matches(&e.prefix, path))
    }

    fn targets(&self) -> Vec<Arc<Target>> {
        self.entries.iter().map(|e| e.target.clone()).collect()
    }

    fn root_addr(&self) -> Option<SocketAddr> {
        self.entries
            .iter()
            .find(|e| e.prefix == "/")
            .or(self.entries.first())
            .map(|e| e.target.addr)
    }
}

/// `/api` matches `/api` and `/api/...` but not `/apiary`.
fn prefix_matches(prefix: &str, path: &str) -> bool {
    prefix == "/"
        || path == prefix
        || (path.starts_with(prefix) && path.as_bytes().get(prefix.len()) == Some(&b'/'))
}

/// Resolve `.` and `..` segments (also in their `%2e` spellings) so `/api/../admin` is routed
/// and forwarded as `/admin`, and cannot reach a service the rule for `/api` was meant to keep
/// separate. Paths without such segments are returned untouched (no re-encoding).
pub fn normalize_path(path: &str) -> std::borrow::Cow<'_, str> {
    let is_dot = |seg: &str| matches!(seg.to_ascii_lowercase().as_str(), "." | "%2e");
    let is_dotdot = |seg: &str| {
        matches!(
            seg.to_ascii_lowercase().as_str(),
            ".." | ".%2e" | "%2e." | "%2e%2e"
        )
    };
    if !path.split('/').any(|s| is_dot(s) || is_dotdot(s)) {
        return std::borrow::Cow::Borrowed(path);
    }
    let mut out: Vec<&str> = Vec::new();
    let segs: Vec<&str> = path.split('/').collect();
    for (i, seg) in segs.iter().enumerate() {
        if is_dot(seg) {
            if i == segs.len() - 1 {
                out.push("");
            }
        } else if is_dotdot(seg) {
            if out.len() > 1 {
                out.pop();
            }
            if i == segs.len() - 1 {
                out.push("");
            }
        } else {
            out.push(seg);
        }
    }
    let joined = out.join("/");
    std::borrow::Cow::Owned(if joined.starts_with('/') {
        joined
    } else {
        format!("/{joined}")
    })
}

/// The targets a route-table change replaced. The caller drains them once the new state is
/// recorded.
pub struct OldRoutes(Vec<Arc<Target>>);

impl OldRoutes {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Wait for in-flight requests on every old target, in parallel. Returns how many were
    /// still running when the timeout hit (0 = clean drain).
    pub async fn drain(&self, timeout: Duration) -> usize {
        let mut set = tokio::task::JoinSet::new();
        for t in &self.0 {
            let t = t.clone();
            set.spawn(async move { t.drain(timeout).await });
        }
        let mut abandoned = 0;
        while let Some(r) = set.join_next().await {
            abandoned += r.unwrap_or(0);
        }
        abandoned
    }
}

/// Behavior knobs that are safe to leave at their defaults.
#[derive(Debug, Clone)]
pub struct RouterOpts {
    /// Believe the `X-Forwarded-*`, `Forwarded` and `X-Real-IP` headers a client sends.
    /// Off by default: the proxy is the edge, so a client must not be able to forge its own
    /// address. Turn it on only when another trusted proxy (a CDN or tunnel) sits in front.
    pub trust_forwarded_headers: bool,
    /// How long a backend has to start answering (response head). Slower gets a 504.
    pub response_header_timeout: Duration,
    /// Hosts that are only ever served over HTTPS (the daemon's API host when TLS is on). On
    /// plain HTTP they are never forwarded: the HTTP listener redirects them once a certificate
    /// exists, and until then they get a 503, so passwords and tokens never cross the network in
    /// clear text. Their HTTPS answers carry `Strict-Transport-Security`.
    pub secure_hosts: Vec<String>,
    /// A WebSocket tunnel with no bytes in either direction for this long is closed.
    pub upgrade_idle_timeout: Duration,
    /// A request body must keep arriving: at least `body_min_bytes` in every
    /// `body_window` (until it is complete). A client that stalls or trickles slower gets a 408
    /// and its request is cut off, so it can't hold a connection and a backend slot for ever.
    pub body_window: Duration,
    pub body_min_bytes: u64,
}

impl Default for RouterOpts {
    fn default() -> Self {
        Self {
            trust_forwarded_headers: false,
            response_header_timeout: Duration::from_secs(60),
            secure_hosts: Vec::new(),
            upgrade_idle_timeout: Duration::from_secs(600),
            body_window: Duration::from_secs(60),
            body_min_bytes: 16 * 1024,
        }
    }
}

/// The longest request target (path and query) forwarded. Real apps stay far below; a longer
/// one gets a 414 instead of reaching the app.
pub const MAX_REQUEST_TARGET: usize = 8 * 1024;

/// What a connection holds while it is open (its slot under the connection limits). The
/// listener puts it in each request's extensions; a WebSocket tunnel keeps a clone, so an
/// upgraded connection still counts against the limits until the tunnel closes.
#[derive(Clone)]
pub struct ConnHold(pub Arc<dyn Send + Sync>);

/// Client headers that claim to describe the original request (its address, scheme, port or
/// URL). At the edge they are dropped: only the proxy says what it saw.
const CLIENT_FORWARDING_HEADERS: [&str; 11] = [
    "forwarded",
    "x-real-ip",
    "x-forwarded-port",
    "x-forwarded-ssl",
    "x-forwarded-scheme",
    "x-original-url",
    "x-rewrite-url",
    "true-client-ip",
    "x-client-ip",
    "cf-connecting-ip",
    "x-forwarded-prefix",
];

pub struct Router {
    routes: ArcSwap<HashMap<String, Arc<HostRoutes>>>,
    client: Client<HttpConnector, Paced>,
    opts: RouterOpts,
    /// The host whose backend is the daemon's own API, and the value of [`INTERNAL_HEADER`] the
    /// proxy adds to every request it forwards there. The API believes the client address in
    /// `X-Forwarded-For` only when this header is present and right, so another process on the
    /// server cannot claim an address by talking to the API port directly.
    internal: std::sync::OnceLock<(String, HeaderValue)>,
    /// Sign-in for previews (ADR 0043), when the daemon sets it.
    gate: std::sync::OnceLock<Arc<crate::gate::Gate>>,
}

/// The header that marks a request as forwarded by this proxy (see `Router::set_internal`).
/// Whatever a client sends under this name is always removed.
pub const INTERNAL_HEADER: &str = "x-crabploy-proxy";

impl Default for Router {
    fn default() -> Self {
        Self::new()
    }
}

impl Router {
    pub fn new() -> Self {
        Self::with_opts(RouterOpts::default())
    }

    pub fn with_opts(opts: RouterOpts) -> Self {
        let mut http = HttpConnector::new();
        http.set_nodelay(true);
        // Establishing a connection to a local backend should be instant; a backend that
        // does not accept within this time is down.
        http.set_connect_timeout(Some(Duration::from_secs(10)));
        Self {
            routes: ArcSwap::from_pointee(HashMap::new()),
            client: Client::builder(TokioExecutor::new()).build(http),
            opts,
            internal: std::sync::OnceLock::new(),
            gate: std::sync::OnceLock::new(),
        }
    }

    /// Put preview hosts behind a sign-in (ADR 0043). Set once, when the daemon starts.
    pub fn set_gate(&self, gate: Arc<crate::gate::Gate>) {
        let _ = self.gate.set(gate);
    }

    pub fn gate(&self) -> Option<&Arc<crate::gate::Gate>> {
        self.gate.get()
    }

    /// Mark requests forwarded to `host` (the daemon's API host) with `value` in
    /// [`INTERNAL_HEADER`]. Set once, when the daemon starts; later calls are ignored.
    pub fn set_internal(&self, host: &str, value: &str) {
        if let Ok(v) = HeaderValue::from_str(value) {
            let _ = self.internal.set((host.to_ascii_lowercase(), v));
        }
    }

    /// In-flight requests on the current targets of `host` (for tests and `status`).
    pub fn inflight(&self, host: &str) -> Option<usize> {
        self.routes
            .load()
            .get(&host.to_ascii_lowercase())
            .map(|hr| hr.entries.iter().map(|e| e.target.inflight()).sum())
    }

    pub fn hosts(&self) -> Vec<String> {
        self.routes.load().keys().cloned().collect()
    }

    pub fn is_known_host(&self, host: &str) -> bool {
        self.routes.load().contains_key(&host.to_ascii_lowercase())
    }

    /// One address per host: the catch-all route (or the first route when there is none).
    pub fn snapshot(&self) -> Vec<(String, SocketAddr)> {
        let mut v: Vec<_> = self
            .routes
            .load()
            .iter()
            .filter_map(|(h, hr)| hr.root_addr().map(|a| (h.clone(), a)))
            .collect();
        v.sort();
        v
    }

    /// Every route of every host, for `status`: host, prefix, strip flag, backend address.
    pub fn routes_snapshot(&self) -> Vec<(String, Vec<RouteSpec>)> {
        let mut v: Vec<_> = self
            .routes
            .load()
            .iter()
            .map(|(h, hr)| {
                let mut specs: Vec<RouteSpec> = hr
                    .entries
                    .iter()
                    .map(|e| RouteSpec {
                        prefix: e.prefix.clone(),
                        strip_prefix: e.strip,
                        addr: e.target.addr,
                    })
                    .collect();
                specs.sort_by(|a, b| a.prefix.cmp(&b.prefix));
                (h.clone(), specs)
            })
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    /// The whole deploy primitive: health-check the new target, and only if it is
    /// healthy move the host to it; then drain the old one.
    /// A broken target returns Err and the route table is untouched (proof 4).
    pub async fn swap(
        &self,
        host: &str,
        new_addr: SocketAddr,
        health: &HealthOpts,
        drain_timeout: Duration,
    ) -> Result<SwapReport, SwapError> {
        self.swap_routes(host, &[RouteSpec::root(new_addr)], health, drain_timeout)
            .await
    }

    /// The same for an app with several routes: every new backend must be healthy, then the
    /// whole route table of the host is replaced in one step (a request sees either all the old
    /// routes or all the new ones), then every old backend drains. If any new backend is
    /// unhealthy the host keeps its old routes untouched.
    pub async fn swap_routes(
        &self,
        host: &str,
        specs: &[RouteSpec],
        health: &HealthOpts,
        drain_timeout: Duration,
    ) -> Result<SwapReport, SwapError> {
        let new = Arc::new(HostRoutes::new(specs).map_err(SwapError::BadRoutes)?);
        let mut checks = tokio::task::JoinSet::new();
        for e in &new.entries {
            let (addr, health) = (e.target.addr, health.clone());
            checks.spawn(async move { wait_until_healthy(addr, &health).await });
        }
        while let Some(r) = checks.join_next().await {
            match r {
                Ok(Ok(())) => {}
                Ok(Err(e)) => return Err(SwapError::Unhealthy(e)),
                Err(_) => return Err(SwapError::BadRoutes("health check task failed".into())),
            }
        }
        let old = self.install(host, new);
        let had_previous = !old.is_empty();
        let abandoned = old.drain(drain_timeout).await;
        Ok(SwapReport {
            abandoned,
            had_previous,
        })
    }

    /// Point `host` at `addr` right now, with no health check and no drain. Used when the
    /// daemon starts and restores the routes of apps that were already live.
    pub fn restore(&self, host: &str, addr: SocketAddr) {
        let _ = self.restore_routes(host, &[RouteSpec::root(addr)]);
    }

    /// `restore` for an app with several routes.
    pub fn restore_routes(&self, host: &str, specs: &[RouteSpec]) -> Result<(), String> {
        let new = Arc::new(HostRoutes::new(specs)?);
        let _ = self.install(host, new);
        Ok(())
    }

    /// The atomic cutover of a deploy whose new target is already known healthy: one step
    /// moves new requests to `new_addr`. Returns the old target, which the caller drains
    /// (`Target::drain`) after it has recorded the new state. A broken target must never
    /// reach this call; `swap` is the all-in-one version that checks health first.
    pub fn switch(&self, host: &str, new_addr: SocketAddr) -> Option<Arc<Target>> {
        let old = self
            .switch_routes(host, &[RouteSpec::root(new_addr)])
            .expect("a single root route is always valid");
        old.0.into_iter().next()
    }

    /// `switch` for an app with several routes: the whole table is replaced in one step. The
    /// caller drains the returned `OldRoutes` after recording the new state.
    pub fn switch_routes(&self, host: &str, specs: &[RouteSpec]) -> Result<OldRoutes, String> {
        let new = Arc::new(HostRoutes::new(specs)?);
        Ok(self.install(host, new))
    }

    /// Put one route of `host` in place, leaving the host's other routes (and their in-flight
    /// counters) untouched. The target is already known healthy. Returns the target this route
    /// had before, which the caller drains after it has recorded the new state.
    pub fn set_route(&self, host: &str, spec: &RouteSpec) -> Result<Option<Arc<Target>>, String> {
        let prefix = clean_prefix(&spec.prefix)?;
        let entry = RouteEntry {
            strip: spec.strip_prefix && prefix != "/",
            prefix: prefix.clone(),
            target: Target::new(spec.addr),
        };
        let host = host.to_ascii_lowercase();
        let mut old = None;
        self.routes.rcu(|current| {
            let mut next = HashMap::clone(current);
            let mut entries: Vec<RouteEntry> = match current.get(&host) {
                Some(hr) => hr
                    .entries
                    .iter()
                    .filter(|e| e.prefix != prefix)
                    .cloned()
                    .collect(),
                None => Vec::new(),
            };
            old = current
                .get(&host)
                .and_then(|hr| hr.entries.iter().find(|e| e.prefix == prefix))
                .map(|e| e.target.clone());
            entries.push(entry.clone());
            entries.sort_by_key(|e| std::cmp::Reverse(e.prefix.len()));
            next.insert(host.clone(), Arc::new(HostRoutes { entries }));
            next
        });
        Ok(old)
    }

    /// `set_route` without a health check or a drain, for restoring routes at startup.
    pub fn restore_route(&self, host: &str, spec: &RouteSpec) -> Result<(), String> {
        self.set_route(host, spec).map(|_| ())
    }

    /// A backend came back on a new IP (Docker restarted its container): every route of `host`
    /// that still sends to `from` now sends to `to`, same port, in one atomic step. Routes that
    /// point anywhere else (a deploy already switched them) are left alone, so this can never
    /// undo a deploy. Returns how many routes changed.
    pub fn retarget(&self, host: &str, from: std::net::IpAddr, to: std::net::IpAddr) -> usize {
        let host = host.to_ascii_lowercase();
        let mut changed = 0;
        self.routes.rcu(|current| {
            changed = 0;
            let Some(hr) = current.get(&host) else {
                return HashMap::clone(current);
            };
            let entries: Vec<RouteEntry> = hr
                .entries
                .iter()
                .map(|e| {
                    if e.target.addr.ip() == from {
                        changed += 1;
                        RouteEntry {
                            prefix: e.prefix.clone(),
                            strip: e.strip,
                            target: Target::new(SocketAddr::new(to, e.target.addr.port())),
                        }
                    } else {
                        e.clone()
                    }
                })
                .collect();
            let mut next = HashMap::clone(current);
            if changed > 0 {
                next.insert(host.clone(), Arc::new(HostRoutes { entries }));
            }
            next
        });
        changed
    }

    /// Mark the backend at `ip` of every route of `host` down (`true`) or up again (`false`).
    /// While down, requests get a 503 "restarting" answer and are never forwarded: the address
    /// may already belong to another container. Returns how many routes changed state.
    pub fn set_down(&self, host: &str, ip: std::net::IpAddr, down: bool) -> usize {
        let Some(hr) = self.routes.load().get(&host.to_ascii_lowercase()).cloned() else {
            return 0;
        };
        let mut n = 0;
        for e in hr.entries.iter().filter(|e| e.target.addr.ip() == ip) {
            if e.target.down.swap(down, Ordering::SeqCst) != down {
                n += 1;
            }
        }
        n
    }

    /// Whether any route of `host` sends to `ip` while it is marked down.
    pub fn is_down(&self, host: &str, ip: std::net::IpAddr) -> bool {
        self.routes
            .load()
            .get(&host.to_ascii_lowercase())
            .is_some_and(|hr| {
                hr.entries
                    .iter()
                    .any(|e| e.target.addr.ip() == ip && e.target.is_down())
            })
    }

    /// Take one route away. When it was the host's last route the host goes too. Returns true
    /// when the host has no routes left.
    pub fn unset_route(&self, host: &str, prefix: &str) -> bool {
        let prefix = clean_prefix(prefix).unwrap_or_else(|_| prefix.to_owned());
        let host = host.to_ascii_lowercase();
        let mut gone = true;
        self.routes.rcu(|current| {
            let mut next = HashMap::clone(current);
            if let Some(hr) = current.get(&host) {
                let entries: Vec<RouteEntry> = hr
                    .entries
                    .iter()
                    .filter(|e| e.prefix != prefix)
                    .cloned()
                    .collect();
                gone = entries.is_empty();
                if gone {
                    next.remove(&host);
                } else {
                    next.insert(host.clone(), Arc::new(HostRoutes { entries }));
                }
            } else {
                gone = true;
            }
            next
        });
        gone
    }

    fn install(&self, host: &str, new: Arc<HostRoutes>) -> OldRoutes {
        let host = host.to_ascii_lowercase();
        let mut old = None;
        self.routes.rcu(|current| {
            let mut next = HashMap::clone(current);
            old = next.insert(host.clone(), new.clone());
            next
        });
        OldRoutes(old.map(|o| o.targets()).unwrap_or_default())
    }

    pub fn remove(&self, host: &str) {
        let host = host.to_ascii_lowercase();
        self.routes.rcu(|current| {
            let mut next = HashMap::clone(current);
            next.remove(&host);
            next
        });
    }

    /// Handle one request (shared by the HTTP and HTTPS listeners).
    pub async fn handle(
        self: &Arc<Self>,
        mut req: Request<Incoming>,
        scheme: &'static str,
        peer: SocketAddr,
    ) -> Result<Response<RespBody>, Infallible> {
        if req.method() == Method::CONNECT {
            return Ok(full(
                StatusCode::METHOD_NOT_ALLOWED,
                "CONNECT is not supported\n",
            ));
        }
        let Some(host) = request_host(&req) else {
            return Ok(full(StatusCode::BAD_REQUEST, "missing Host header\n"));
        };
        let html = wants_html(req.headers().get(ACCEPT).and_then(|v| v.to_str().ok()));
        // Only origin-form targets (`/path`). `OPTIONS *` and friends would otherwise be sent
        // to the backend's IP with no usable port (the client falls back to port 80).
        if !req.uri().path().starts_with('/') {
            return Ok(full(
                StatusCode::BAD_REQUEST,
                "only /path request targets are supported\n",
            ));
        }
        if req
            .uri()
            .path_and_query()
            .is_some_and(|pq| pq.as_str().len() > MAX_REQUEST_TARGET)
        {
            return Ok(full(StatusCode::URI_TOO_LONG, "request target too long\n"));
        }
        let secure_host = self.opts.secure_hosts.contains(&host);
        if secure_host && scheme == "http" {
            return Ok(problem(Problem::CertificatePending, html, &host));
        }
        if let Some(gate) = self.gate.get() {
            if let Some(app) = gate.app_for(&host) {
                if let Some(resp) = check_preview_access(gate, &app, &mut req, &host, scheme, html)
                {
                    return Ok(resp);
                }
            }
        }

        // Resolve dot segments first, so the route (and the app) sees the path it was routed by.
        let raw_path = req.uri().path().to_owned();
        let path = normalize_path(&raw_path).into_owned();

        // Find the route (longest matching prefix) and take a slot on its target; retry if it
        // started draining meanwhile.
        let (target, guard, strip_prefix) = {
            let mut found = None;
            let mut host_known = false;
            for _ in 0..3 {
                let Some(hr) = self.routes.load().get(&host).cloned() else {
                    break;
                };
                host_known = true;
                let Some(entry) = hr.find(&path) else {
                    break;
                };
                if entry.target.is_down() {
                    // the app's container stopped and is not back yet: never forward to an
                    // address that may now belong to someone else
                    return Ok(problem(Problem::Restarting, html, &host));
                }
                if let Some(g) = entry.target.acquire() {
                    found = Some((
                        entry.target.clone(),
                        g,
                        entry.strip.then(|| entry.prefix.clone()),
                    ));
                    break;
                }
            }
            match found {
                Some(x) => x,
                None if host_known => return Ok(problem(Problem::NoRoute, html, &host)),
                None => return Ok(problem(Problem::NoApp, html, &host)),
            }
        };

        // Upgrades are an HTTP/1.1 feature; an HTTP/2 stream cannot carry one. Only WebSocket
        // is tunnelled: another protocol (`h2c`) would let the client talk to the app directly,
        // past the headers the proxy sets.
        let wants_upgrade =
            req.version() <= Version::HTTP_11 && is_websocket_upgrade(req.headers());
        let client_upgrade = wants_upgrade.then(|| hyper::upgrade::on(&mut req));
        let conn_hold = req.extensions().get::<ConnHold>().cloned();
        let from_h2 = req.version() == Version::HTTP_2;

        let (mut parts, body) = req.into_parts();
        let forwarded_path = match &strip_prefix {
            Some(prefix) => {
                let rest = &path[prefix.len()..];
                if rest.is_empty() {
                    "/".to_owned()
                } else {
                    rest.to_owned()
                }
            }
            None => path.clone(),
        };
        // Keep the original text (and its percent-encoding) when nothing was changed.
        let path_and_query = if forwarded_path == raw_path {
            parts
                .uri
                .path_and_query()
                .map(|p| p.as_str())
                .unwrap_or("/")
                .to_owned()
        } else {
            match parts.uri.query() {
                Some(q) => format!("{forwarded_path}?{q}"),
                None => forwarded_path,
            }
        };
        // Never `expect` here: the daemon builds with panic = "abort", so one odd request would
        // stop every app. A target that does not make a URI is refused.
        // the port the client connected to, for X-Forwarded-Port
        let port = parts
            .headers
            .get(HOST)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
            .or_else(|| parts.uri.authority().map(|a| a.as_str().to_owned()))
            .and_then(|h| host_port(&h))
            .unwrap_or(if scheme == "https" { 443 } else { 80 });
        let Some(uri) = upstream_uri(target.addr, &path_and_query) else {
            return Ok(full(StatusCode::BAD_REQUEST, "bad request target\n"));
        };
        parts.uri = uri;
        // Backends are always spoken to over HTTP/1.1, whatever the client used.
        parts.version = Version::HTTP_11;
        if from_h2 {
            join_cookies(&mut parts.headers);
        }
        strip_hop_by_hop(&mut parts.headers, wants_upgrade);
        // Only the proxy says a request came through it.
        parts.headers.remove(INTERNAL_HEADER);
        if let Some((internal_host, value)) = self.internal.get() {
            if *internal_host == host {
                parts.headers.insert(INTERNAL_HEADER, value.clone());
            }
        }
        add_forwarded(
            &mut parts.headers,
            &host,
            scheme,
            peer,
            self.opts.trust_forwarded_headers,
        );
        if !self.opts.trust_forwarded_headers || !parts.headers.contains_key("x-forwarded-port") {
            parts
                .headers
                .insert("x-forwarded-port", HeaderValue::from(port));
        }
        let Ok(host_value) = HeaderValue::from_str(&host) else {
            return Ok(full(StatusCode::BAD_REQUEST, "bad Host header\n"));
        };
        parts.headers.insert(HOST, host_value);
        if let Some(prefix) = &strip_prefix {
            if let Ok(v) = HeaderValue::from_str(prefix) {
                parts.headers.insert("x-forwarded-prefix", v);
            }
        }
        let out = Request::from_parts(
            parts,
            Paced::new(body, self.opts.body_window, self.opts.body_min_bytes),
        );

        let mut resp =
            match tokio::time::timeout(self.opts.response_header_timeout, self.client.request(out))
                .await
            {
                Ok(Ok(r)) => r,
                Ok(Err(e)) if caused_by::<TooSlow>(&e) => {
                    return Ok(full(
                        StatusCode::REQUEST_TIMEOUT,
                        "the request body arrived too slowly\n",
                    ))
                }
                Ok(Err(_)) => return Ok(problem(Problem::NotAnswering, html, &host)),
                Err(_) => return Ok(problem(Problem::TooSlow, html, &host)),
            };

        if resp.status() == StatusCode::SWITCHING_PROTOCOLS {
            if let Some(client_upgrade) = client_upgrade {
                let backend_upgrade = hyper::upgrade::on(&mut resp);
                let idle = self.opts.upgrade_idle_timeout;
                tokio::spawn(async move {
                    let _hold = guard; // WebSocket keeps the slot until it closes
                    let _conn = conn_hold; // and its connection still counts against the limits
                    if let (Ok(c), Ok(b)) = (client_upgrade.await, backend_upgrade.await) {
                        tunnel(TokioIo::new(c), TokioIo::new(b), idle).await;
                    }
                });
                let (parts, _) = resp.into_parts();
                return Ok(Response::from_parts(parts, empty_body()));
            }
        }

        let (mut parts, body) = resp.into_parts();
        strip_hop_by_hop(&mut parts.headers, false);
        if secure_host && scheme == "https" {
            parts.headers.insert(
                "strict-transport-security",
                HeaderValue::from_static("max-age=31536000"),
            );
        }
        let body = Tracked {
            inner: body.boxed(),
            _guard: guard,
        };
        Ok(Response::from_parts(parts, body.boxed()))
    }
}

/// The URI the backend is asked for; None when the target cannot make one (too long, say).
fn upstream_uri(addr: SocketAddr, path_and_query: &str) -> Option<Uri> {
    Uri::builder()
        .scheme("http")
        .authority(addr.to_string())
        .path_and_query(path_and_query)
        .build()
        .ok()
}

/// `Upgrade: websocket` (any case, possibly among other offers).
fn is_websocket_upgrade(headers: &HeaderMap) -> bool {
    headers
        .get_all(UPGRADE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|p| p.trim().eq_ignore_ascii_case("websocket"))
}

/// The explicit port of a Host header value, if any.
fn host_port(raw: &str) -> Option<u16> {
    let after = match raw.rfind(']') {
        Some(i) => &raw[i + 1..],
        None => raw,
    };
    after.rsplit_once(':').and_then(|(_, p)| p.parse().ok())
}

/// HTTP/2 lets a client send its cookies as several `cookie` fields; an HTTP/1.1 backend expects
/// one, joined with "; " (RFC 9113 section 8.2.3).
fn join_cookies(headers: &mut HeaderMap) {
    if headers.get_all(hyper::header::COOKIE).iter().count() < 2 {
        return;
    }
    let joined: Vec<&[u8]> = headers
        .get_all(hyper::header::COOKIE)
        .iter()
        .map(|v| v.as_bytes())
        .collect();
    let joined = joined.join(&b"; "[..]);
    if let Ok(v) = HeaderValue::from_bytes(&joined) {
        headers.insert(hyper::header::COOKIE, v);
    }
}

/// Splice a WebSocket both ways until both sides close, or until nothing moves in either
/// direction for `idle`.
async fn tunnel<A, B>(client: A, backend: B, idle: Duration)
where
    A: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    B: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let activity = Activity {
        start: tokio::time::Instant::now(),
        last_ms: AtomicU64::new(0),
        idle,
    };
    let (cr, cw) = tokio::io::split(client);
    let (br, bw) = tokio::io::split(backend);
    tokio::join!(pump(cr, bw, &activity), pump(br, cw, &activity));
}

/// When a tunnel last moved a byte, in either direction.
struct Activity {
    start: tokio::time::Instant,
    last_ms: AtomicU64,
    idle: Duration,
}

impl Activity {
    fn touch(&self) {
        self.last_ms
            .store(self.start.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    fn quiet(&self) -> bool {
        let since = (self.start.elapsed().as_millis() as u64)
            .saturating_sub(self.last_ms.load(Ordering::Relaxed));
        Duration::from_millis(since) >= self.idle
    }
}

/// One direction of a tunnel. Ends at EOF, on an error, or when the whole tunnel went quiet.
async fn pump<R, W>(mut r: R, mut w: W, activity: &Activity)
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        match tokio::time::timeout(activity.idle, r.read(&mut buf)).await {
            Ok(Ok(0)) | Ok(Err(_)) => break,
            Ok(Ok(n)) => {
                if w.write_all(&buf[..n]).await.is_err() {
                    break;
                }
                activity.touch();
            }
            // nothing from this side for a while: fine while the other side is busy
            Err(_) if activity.quiet() => break,
            Err(_) => {}
        }
    }
    let _ = w.shutdown().await;
}

fn empty_body() -> RespBody {
    http_body_util::Empty::<Bytes>::new()
        .map_err(|n| match n {})
        .boxed()
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn redirect(location: &str) -> Response<RespBody> {
    let mut r = full(StatusCode::SEE_OTHER, "");
    r.headers_mut().insert(
        hyper::header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    if let Ok(v) = HeaderValue::from_str(location) {
        r.headers_mut().insert(hyper::header::LOCATION, v);
    }
    r
}

/// Sign-in for a preview host (ADR 0043). `None`: the request may go on to the app (with the
/// proxy's own cookie and the bypass header taken out). `Some`: the proxy's own answer.
fn check_preview_access<B>(
    gate: &crate::gate::Gate,
    app: &str,
    req: &mut Request<B>,
    host: &str,
    scheme: &str,
    html: bool,
) -> Option<Response<RespBody>> {
    use crate::gate::{query_param, safe_path, AUTH_PATH, BYPASS_HEADER, COOKIE, COOKIE_SECS};
    let now = now_secs();
    // the hop back from the dashboard: trade the token for this host's cookie
    if req.uri().path() == AUTH_PATH {
        let q = req.uri().query().unwrap_or("");
        let token = query_param(q, "token").unwrap_or_default();
        let to = query_param(q, "to").unwrap_or_else(|| "/".into());
        return Some(match gate.redeem_token(host, &token, now) {
            Some(cookie) => {
                let mut r = redirect(safe_path(&to));
                let secure = if scheme == "https" { "; Secure" } else { "" };
                let c = format!(
                    "{COOKIE}={cookie}; Path=/; Max-Age={COOKIE_SECS}; HttpOnly; SameSite=Lax{secure}"
                );
                if let Ok(v) = HeaderValue::from_str(&c) {
                    r.headers_mut().insert(hyper::header::SET_COOKIE, v);
                }
                r
            }
            None => problem(Problem::SignInLinkExpired, html, host),
        });
    }
    // automation: the app's bypass secret
    if let Some(v) = req.headers().get(BYPASS_HEADER) {
        let ok = v.to_str().is_ok_and(|v| gate.bypass_ok(app, v));
        req.headers_mut().remove(BYPASS_HEADER);
        return (!ok).then(|| problem(Problem::SignInRequired, false, host));
    }
    // a browser that signed in: its cookie, which the app never sees
    let mut signed_in = false;
    let mut kept: Vec<String> = Vec::new();
    for v in req.headers().get_all(hyper::header::COOKIE) {
        for part in v.to_str().unwrap_or("").split(';') {
            let part = part.trim();
            match part.split_once('=') {
                Some((k, val)) if k == COOKIE => {
                    signed_in |= gate.cookie_ok(host, val, now);
                }
                _ if !part.is_empty() => kept.push(part.to_owned()),
                _ => {}
            }
        }
    }
    if signed_in {
        req.headers_mut().remove(hyper::header::COOKIE);
        if !kept.is_empty() {
            if let Ok(v) = HeaderValue::from_str(&kept.join("; ")) {
                req.headers_mut().insert(hyper::header::COOKIE, v);
            }
        }
        return None;
    }
    // a page load goes to sign in; anything else gets a plain 401
    let is_page = html && matches!(*req.method(), Method::GET | Method::HEAD);
    if is_page {
        let authority = req
            .headers()
            .get(HOST)
            .and_then(|h| h.to_str().ok())
            .map(str::to_owned)
            .or_else(|| req.uri().authority().map(|a| a.as_str().to_owned()))
            .unwrap_or_else(|| host.to_owned());
        let pq = req
            .uri()
            .path_and_query()
            .map(|p| p.as_str())
            .unwrap_or("/");
        let url = format!("{scheme}://{authority}{pq}");
        return Some(redirect(&gate.signin_url(&url)));
    }
    Some(problem(Problem::SignInRequired, html, host))
}

pub fn request_host<B>(req: &Request<B>) -> Option<String> {
    let raw = req
        .headers()
        .get(HOST)
        .and_then(|h| h.to_str().ok())
        .map(str::to_owned)
        .or_else(|| req.uri().authority().map(|a| a.as_str().to_owned()))?;
    Some(normalize_host(&raw))
}

/// "App.Example.com:443" -> "app.example.com"
pub fn normalize_host(raw: &str) -> String {
    let h = raw.trim();
    let h = if let Some(stripped) = h.strip_prefix('[') {
        // [::1]:80
        stripped.split(']').next().unwrap_or(stripped)
    } else {
        h.rsplit_once(':')
            .filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit()))
            .map(|(a, _)| a)
            .unwrap_or(h)
    };
    h.trim_end_matches('.').to_ascii_lowercase()
}

const HOP_BY_HOP: [&str; 7] = [
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "proxy-connection",
];

fn strip_hop_by_hop(headers: &mut HeaderMap, keep_upgrade: bool) {
    // Headers named in `Connection` are hop-by-hop too.
    let named: Vec<HeaderName> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(','))
        .filter_map(|n| HeaderName::from_bytes(n.trim().as_bytes()).ok())
        .collect();
    for n in named {
        if keep_upgrade && n == UPGRADE {
            continue;
        }
        headers.remove(n);
    }
    for n in HOP_BY_HOP {
        headers.remove(n);
    }
    if !keep_upgrade {
        headers.remove(CONNECTION);
        headers.remove(UPGRADE);
    } else {
        headers.insert(CONNECTION, HeaderValue::from_static("upgrade"));
    }
}

/// Set the headers that tell the app who really connected. At the edge (the default) anything
/// the client sent in these headers is discarded, so it cannot forge its address. Behind a
/// trusted proxy, `trust` keeps the earlier hops and appends ours.
fn add_forwarded(headers: &mut HeaderMap, host: &str, scheme: &str, peer: SocketAddr, trust: bool) {
    let ip = peer.ip().to_string();
    let previous = if trust {
        headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    } else {
        for h in CLIENT_FORWARDING_HEADERS {
            headers.remove(h);
        }
        None
    };
    let xff = match previous {
        Some(prev) => format!("{prev}, {ip}"),
        None => ip,
    };
    headers.insert(
        "x-forwarded-for",
        HeaderValue::from_str(&xff).expect("ascii"),
    );
    headers.insert(
        "x-forwarded-proto",
        HeaderValue::from_str(scheme).expect("ascii"),
    );
    headers.insert(
        "x-forwarded-host",
        HeaderValue::from_str(host).expect("ascii"),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    // The race the load test can't hit on purpose: a request that loaded the old
    // target just before the swap must not get a slot once draining started.
    // paused clock: the 50 ms below only lets the drain task start; no real time passes
    #[tokio::test(start_paused = true)]
    async fn a_draining_target_refuses_new_slots_and_waits_for_old_ones() {
        let t = Target::new("127.0.0.1:1".parse().unwrap());
        let held = t.acquire().expect("slot before drain");
        let t2 = t.clone();
        let drain = tokio::spawn(async move { t2.drain(Duration::from_secs(2)).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            t.acquire().is_none(),
            "new slot handed out after drain started"
        );
        assert_eq!(t.inflight(), 1, "refused slot must not stay counted");
        assert!(!drain.is_finished(), "drain must wait for the held slot");
        drop(held);
        assert_eq!(drain.await.unwrap(), 0);
    }

    // A container came back on a new IP. Routes that still use the old one follow it; a route a
    // deploy already switched elsewhere must not be pulled back.
    #[test]
    fn retarget_moves_only_routes_that_still_use_the_old_address() {
        let r = Router::new();
        let route = |prefix: &str, addr: &str| RouteSpec {
            prefix: prefix.into(),
            strip_prefix: false,
            addr: addr.parse().unwrap(),
        };
        r.restore_route("app.test", &route("/", "10.0.0.5:3000"))
            .unwrap();
        r.restore_route("app.test", &route("/api", "10.0.0.5:4000"))
            .unwrap();
        r.restore_route("other.test", &route("/", "10.0.0.9:3000"))
            .unwrap();

        let from = "10.0.0.5".parse().unwrap();
        assert_eq!(r.retarget("app.test", from, "10.0.0.7".parse().unwrap()), 2);
        let addrs = |host: &str| -> Vec<String> {
            r.routes_snapshot()
                .into_iter()
                .find(|(h, _)| h == host)
                .unwrap()
                .1
                .into_iter()
                .map(|s| format!("{}{}", s.addr, s.prefix))
                .collect()
        };
        let mut app = addrs("app.test");
        app.sort();
        assert_eq!(
            app,
            ["10.0.0.7:3000/", "10.0.0.7:4000/api"],
            "ports are kept"
        );
        assert_eq!(addrs("other.test"), ["10.0.0.9:3000/"]);

        // Already moved (a deploy switched it): nothing to do, and nothing is undone.
        assert_eq!(r.retarget("app.test", from, "10.0.0.8".parse().unwrap()), 0);
        assert_eq!(
            r.retarget("missing.test", from, "10.0.0.8".parse().unwrap()),
            0
        );
    }

    #[test]
    fn host_normalizing_handles_case_port_dot_and_ipv6() {
        assert_eq!(normalize_host("App.Example.com:443"), "app.example.com");
        assert_eq!(normalize_host("app.example.com."), "app.example.com");
        assert_eq!(normalize_host("[::1]:8080"), "::1");
        assert_eq!(normalize_host("localhost"), "localhost");
    }
}
