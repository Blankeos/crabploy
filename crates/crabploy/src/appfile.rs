//! `crabploy.toml`: the app definition that lives in the app's repo (spec 1.1), and the env
//! forwarding of `crabploy deploy` (spec 1.4).

use std::collections::BTreeMap;
use std::path::Path;

use crabploy_types::{default_kind, service_app_name, AppSpec, FileMount, Strategy};
use serde::Deserialize;

/// `env` is either a list of variable NAMES whose values come from the environment, or a table
/// of NAME = "value" pairs where values may reference the environment as `${VAR}`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum EnvField {
    Names(Vec<String>),
    Values(BTreeMap<String, String>),
}

impl Default for EnvField {
    fn default() -> Self {
        EnvField::Names(Vec::new())
    }
}

/// One service of a multi-service app, as written under `[services.<name>]`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ServiceFile {
    /// Image, with its tag if it has one: `postgres:17-alpine`. Leave it out when the service
    /// uses `build`.
    #[serde(default)]
    pub image: String,
    /// Build the image on the server from a Dockerfile: the directory to build from, relative to
    /// this file (`.` for the folder it is in). Instead of `image`.
    #[serde(default)]
    pub build: Option<String>,
    /// The Dockerfile inside the build directory (default `Dockerfile`).
    #[serde(default)]
    pub dockerfile: Option<String>,
    /// `--build-arg` values; they may reference the environment as `${VAR}`.
    #[serde(default)]
    pub build_args: BTreeMap<String, String>,
    /// Where `build` happens by default: `server` (the default) or `local` (build on the
    /// machine that runs `crabploy deploy` and upload the image, ADR 0031). `--build` and
    /// CRABPLOY_BUILD override it.
    #[serde(default)]
    pub build_where: Option<String>,
    /// Public hostname. Leave it out for a service only the other services talk to.
    #[serde(default)]
    pub domain: String,
    #[serde(default = "crabploy_types::default_port")]
    pub port: u16,
    #[serde(default = "crabploy_types::default_health")]
    pub health: String,
    /// Default: true for `kind = "database"`, false otherwise.
    #[serde(default)]
    pub protected: Option<bool>,
    #[serde(default)]
    pub env: EnvField,
    #[serde(default)]
    pub env_names_from: Option<String>,
    #[serde(default)]
    pub command: Option<Vec<String>>,
    #[serde(default)]
    pub entrypoint: Option<Vec<String>>,
    /// `name:/path[:ro]` for a named volume, or `./file-or-dir:/path` to ship a file or a
    /// directory from next to this crabploy.toml into the container.
    #[serde(default)]
    pub volumes: Vec<String>,
    #[serde(default)]
    pub strategy: Option<Strategy>,
    /// Raw TCP/UDP ports to open on the server: `"8890"`, `"8809/udp"`, `"49152-51200/udp"`
    /// (game servers, relays). A service with ports defaults to `strategy = "recreate"`.
    #[serde(default)]
    pub ports: Vec<String>,
    /// Services that must be running and healthy before this one starts.
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// `app` (default) or `database`.
    #[serde(default)]
    pub kind: Option<String>,
    /// More public routes: another host, a path prefix on a host shared with other services
    /// (`/api` for the API service, `/` for the web service), or another port.
    #[serde(default)]
    pub routes: Vec<RouteFile>,
    /// How this service's data is backed up (`[services.<name>.backup]`).
    #[serde(default)]
    pub backup: Option<crabploy_types::BackupSpec>,
}

/// One `[[services.<name>.routes]]` entry.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RouteFile {
    /// Public hostname; `auto` is the generated one.
    pub host: String,
    /// Path prefix (default `/`).
    #[serde(default)]
    pub path: String,
    /// Port inside the container (default: the service's `port`).
    #[serde(default)]
    pub port: Option<u16>,
    /// Remove the prefix before the request reaches the app.
    #[serde(default)]
    pub strip_prefix: bool,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AppFile {
    pub name: String,
    /// The one-service shorthand: `image` (and the keys below) at the top level. A file has
    /// either this or `[services.*]` tables, not both.
    #[serde(default)]
    pub image: Option<String>,
    /// The one-service form of `build`: build the image on the server from this directory's
    /// Dockerfile instead of pulling `image` (ADR 0028).
    #[serde(default)]
    pub build: Option<String>,
    /// The Dockerfile inside the build directory (default `Dockerfile`).
    #[serde(default)]
    pub dockerfile: Option<String>,
    /// `--build-arg` values; they may reference the environment as `${VAR}`.
    #[serde(default)]
    pub build_args: BTreeMap<String, String>,
    /// Where `build` happens by default: `server` (the default) or `local` (build on the
    /// machine that runs `crabploy deploy` and upload the image, ADR 0031). `--build` and
    /// CRABPLOY_BUILD override it.
    #[serde(default)]
    pub build_where: Option<String>,
    /// Public hostname. Leave it out for an internal app (a database, a worker).
    #[serde(default)]
    pub domain: String,
    #[serde(default = "crabploy_types::default_port")]
    pub port: u16,
    #[serde(default = "crabploy_types::default_health")]
    pub health: String,
    /// The server to deploy to: a saved profile name or a host (default: the current profile).
    #[serde(default)]
    pub server: Option<String>,
    #[serde(default)]
    pub protected: bool,
    #[serde(default)]
    pub env: EnvField,
    /// A file (usually `.env.schema`) to read more names from.
    #[serde(default)]
    pub env_names_from: Option<String>,
    #[serde(default)]
    pub command: Option<Vec<String>>,
    #[serde(default)]
    pub entrypoint: Option<Vec<String>>,
    /// Named volumes, `name:/path[:ro]` (or `./path:/path` to ship files).
    #[serde(default)]
    pub volumes: Vec<String>,
    /// `bluegreen` (default) or `recreate`. Apps with volumes or ports default to `recreate`.
    #[serde(default)]
    pub strategy: Option<Strategy>,
    /// Raw TCP/UDP ports to open on the server (the one-service form of the same key).
    #[serde(default)]
    pub ports: Vec<String>,
    #[serde(default)]
    pub kind: Option<String>,
    /// More public routes (the one-service form of `[[services.<name>.routes]]`).
    #[serde(default)]
    pub routes: Vec<RouteFile>,
    /// How the data is backed up (the one-service form of `[services.<name>.backup]`).
    #[serde(default)]
    pub backup: Option<crabploy_types::BackupSpec>,
    /// The multi-service form.
    #[serde(default)]
    pub services: BTreeMap<String, ServiceFile>,
    /// Descriptions of what a template needs from the person deploying it; `crabploy env init`
    /// reads them (`vars.toml` has the same tables). Not used when deploying.
    #[serde(default)]
    pub inputs: Option<toml::Value>,
    #[serde(default)]
    pub generate: Option<toml::Value>,
}

/// Expand `${VAR}`, `${VAR:-default}` (default when unset or empty) and `${VAR-default}`
/// (default when unset); a default may itself contain `${...}`. `$${X}` is a literal `${X}`.
/// Names of variables that are needed but not set (and have no default) are added to `missing`.
pub fn interpolate(
    input: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
    missing: &mut Vec<String>,
) -> Result<String, String> {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && chars.get(i + 1) == Some(&'$') && chars.get(i + 2) == Some(&'{') {
            // `$${` -> a literal `${`
            out.push_str("${");
            i += 3;
            continue;
        }
        if chars[i] == '$' && chars.get(i + 1) == Some(&'{') {
            // the matching `}`, counting nested `${`
            let mut depth = 1usize;
            let mut j = i + 2;
            while j < chars.len() && depth > 0 {
                if chars[j] == '$' && chars.get(j + 1) == Some(&'{') {
                    depth += 1;
                    j += 2;
                    continue;
                }
                if chars[j] == '}' {
                    depth -= 1;
                }
                j += 1;
            }
            if depth > 0 {
                return Err(format!("unterminated ${{ in {input:?}"));
            }
            let body: String = chars[i + 2..j - 1].iter().collect();
            let name_len = body
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(body.len());
            let (name, rest) = body.split_at(name_len);
            // what follows the name: nothing, `:-default` or `-default`
            let (default, empty_counts_as_unset) = match rest {
                "" => (None, false),
                r if r.starts_with(":-") => (Some(&r[2..]), true),
                r if r.starts_with('-') => (Some(&r[1..]), false),
                _ => (None, false),
            };
            let valid = !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && (rest.is_empty() || default.is_some());
            if !valid {
                let shown = if default.is_none() && !rest.is_empty() {
                    body.as_str()
                } else {
                    name
                };
                return Err(format!("invalid variable name {shown:?} in {input:?}"));
            }
            let found = lookup(name).filter(|v| !(empty_counts_as_unset && v.is_empty()));
            match (found, default) {
                (Some(v), _) => out.push_str(&v),
                (None, Some(d)) => out.push_str(&interpolate(d, lookup, missing)?),
                (None, None) => {
                    if !missing.contains(&name.to_string()) {
                        missing.push(name.to_owned());
                    }
                }
            }
            i = j;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    Ok(out)
}

/// Expand the variables a template declares inside a shipped text file: `${NAME}` becomes the
/// value of NAME when NAME is one of `declared` (the `[inputs]` and `[generate]` names of
/// `vars.toml`). Any other `${...}` is left as written, so shell scripts and config files that use
/// their own `${...}` keep working; `$${` is a literal `${`. A declared name with no value is
/// added to `missing`. Content that is not UTF-8 is returned unchanged.
pub(crate) fn expand_shipped(
    content: Vec<u8>,
    declared: &[String],
    lookup: &dyn Fn(&str) -> Option<String>,
    missing: &mut Vec<String>,
) -> Vec<u8> {
    let Ok(text) = String::from_utf8(content.clone()) else {
        return content;
    };
    if !text.contains("${") {
        return content;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && chars.get(i + 1) == Some(&'$') && chars.get(i + 2) == Some(&'{') {
            out.push_str("${");
            i += 3;
            continue;
        }
        if chars[i] == '$' && chars.get(i + 1) == Some(&'{') {
            if let Some(end) = chars[i + 2..].iter().position(|c| *c == '}') {
                let name: String = chars[i + 2..i + 2 + end].iter().collect();
                if declared.contains(&name) {
                    match lookup(&name) {
                        Some(v) => out.push_str(&v),
                        None => {
                            if !missing.contains(&name) {
                                missing.push(name.clone());
                            }
                        }
                    }
                    i += 2 + end + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out.into_bytes()
}

/// One service, ready to send: its definition, the tag to deploy, and its environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedService {
    /// The key under `[services.*]`, or the app name for the one-service form.
    pub key: String,
    pub spec: AppSpec,
    /// The tag written in `image` (`@sha256:...` for a digest); empty when there is none and the
    /// `--tag` option applies.
    pub tag: String,
    pub env: BTreeMap<String, String>,
    /// Names listed in the schema file but not set: skipped.
    pub env_not_set: Vec<String>,
    /// Names listed in `env = [...]` with no value here. The server may hold a value for them
    /// (a server env); `crabploy deploy` asks before calling them missing.
    pub env_names_unset: Vec<String>,
    /// Set when the service builds on the server: what to pack and upload (ADR 0028).
    pub build: Option<BuildPlan>,
}

/// What `crabploy deploy` needs to build one service on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildPlan {
    /// The directory to pack: the `build` path next to `crabploy.toml`.
    pub context: std::path::PathBuf,
    /// The Dockerfile inside the context.
    pub dockerfile: String,
    /// Build arguments, values expanded. Sent for the build only.
    pub args: BTreeMap<String, String>,
    /// `build_where` from the file, when it says.
    pub build_where: Option<BuildWhere>,
}

/// Where a service's image is built (ADR 0031).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildWhere {
    /// Upload the folder; the server builds it (ADR 0028). The default.
    Server,
    /// Build on this machine (a laptop or CI) and upload the finished image.
    Local,
}

impl BuildWhere {
    pub fn parse(s: &str) -> Result<BuildWhere, String> {
        match s {
            "server" => Ok(BuildWhere::Server),
            "local" => Ok(BuildWhere::Local),
            other => Err(format!(
                "build location must be `server` or `local`, not {other:?}"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            BuildWhere::Server => "server",
            BuildWhere::Local => "local",
        }
    }

    /// The command line (`--build`, or CRABPLOY_BUILD) wins over `build_where` in the file;
    /// without either, the server builds.
    pub fn resolve(cli: Option<BuildWhere>, file: Option<BuildWhere>) -> BuildWhere {
        cli.or(file).unwrap_or(BuildWhere::Server)
    }
}

/// Everything `crabploy deploy` will do, in the order it will do it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub app: String,
    /// True for the `[services.*]` form: the services share a private network.
    pub grouped: bool,
    /// Dependencies first.
    pub services: Vec<PlannedService>,
    /// Variables that are needed but not set, across all services.
    pub missing: Vec<String>,
}

/// `postgres:17-alpine` -> (`postgres`, `17-alpine`); `x/y@sha256:ab` -> (`x/y`, `@sha256:ab`);
/// `localhost:5000/y` -> (`localhost:5000/y`, ``).
pub fn split_image_tag(image: &str) -> (String, String) {
    if let Some((name, digest)) = image.split_once('@') {
        return (name.to_owned(), format!("@{digest}"));
    }
    match image.rsplit_once(':') {
        Some((name, tag)) if !tag.contains('/') => (name.to_owned(), tag.to_owned()),
        _ => (image.to_owned(), String::new()),
    }
}

fn merge_missing(into: &mut Vec<String>, names: impl IntoIterator<Item = String>) {
    for n in names {
        if !into.contains(&n) {
            into.push(n);
        }
    }
}

impl AppFile {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "{} not found. Create it with at least: name, image (and domain for a public app).",
                    path.display()
                )
            } else {
                format!("cannot read {}: {e}", path.display())
            }
        })?;
        // Shape only. Values may still contain ${VAR}, so the full check runs in `plan()`.
        let f: AppFile = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        f.services_as_written()
            .map_err(|m| format!("{}: {m}", path.display()))?;
        Ok(f)
    }

    /// The services as written: the `[services.*]` tables, or the one-service shorthand.
    fn services_as_written(&self) -> Result<Vec<(String, ServiceFile)>, String> {
        let shorthand = self.image.is_some() || self.build.is_some();
        if self.image.is_some() && self.build.is_some() {
            return Err("use `image` or `build`, not both: with `build` the server builds the image from your Dockerfile".into());
        }
        match (shorthand, self.services.is_empty()) {
            (true, false) => Err(
                "use either `image` or `build` at the top level (one service) or [services.*] tables, not both"
                    .into(),
            ),
            (false, true) => Err(
                "nothing to deploy: add `image = \"...\"`, `build = \".\"`, or a [services.<name>] table".into(),
            ),
            (true, true) => Ok(vec![(
                self.name.clone(),
                ServiceFile {
                    image: self.image.clone().unwrap_or_default(),
                    build: self.build.clone(),
                    dockerfile: self.dockerfile.clone(),
                    build_args: self.build_args.clone(),
                    build_where: self.build_where.clone(),
                    domain: self.domain.clone(),
                    port: self.port,
                    health: self.health.clone(),
                    protected: self.protected.then_some(true),
                    env: self.env.clone(),
                    env_names_from: self.env_names_from.clone(),
                    command: self.command.clone(),
                    entrypoint: self.entrypoint.clone(),
                    volumes: self.volumes.clone(),
                    strategy: self.strategy,
                    ports: self.ports.clone(),
                    depends_on: Vec::new(),
                    kind: self.kind.clone(),
                    routes: self.routes.clone(),
                    backup: self.backup.clone(),
                },
            )]),
            (false, false) => Ok(self
                .services
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()),
        }
    }

    /// The variable names this app declares: `[inputs]` and `[generate]` tables in the file and
    /// in `vars.toml` next to it. Shipped text files expand only these names.
    fn declared_names(&self, base: &Path) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        let mut take = |v: &toml::Value| {
            if let Some(t) = v.as_table() {
                names.extend(t.keys().cloned());
            }
        };
        for v in [&self.inputs, &self.generate].into_iter().flatten() {
            take(v);
        }
        if let Ok(text) = std::fs::read_to_string(base.join("vars.toml")) {
            if let Ok(doc) = text.parse::<toml::Table>() {
                for k in ["inputs", "generate"] {
                    if let Some(v) = doc.get(k) {
                        take(v);
                    }
                }
            }
        }
        names.sort();
        names.dedup();
        names
    }

    /// Resolve the file against the environment: expand `${VAR}`, read the files to ship, pick
    /// the environment of each service and order the services so dependencies come first.
    /// `base` is the directory of crabploy.toml. Syntax problems are an `Err`; variables that
    /// are needed but not set are collected in `Plan::missing`.
    pub fn plan(
        &self,
        base: &Path,
        lookup: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Plan, String> {
        let written = self.services_as_written()?;
        let grouped = self.image.is_none() && self.build.is_none();
        let declared = self.declared_names(base);
        let mut missing = Vec::new();
        let mut planned: Vec<(String, Vec<String>, PlannedService)> = Vec::new();
        for (key, sf) in &written {
            let svc = plan_service(
                &self.name,
                grouped,
                key,
                sf,
                base,
                lookup,
                &declared,
                &mut missing,
            )
            .map_err(|m| {
                if grouped {
                    format!("service {key}: {m}")
                } else {
                    m
                }
            })?;
            planned.push((key.clone(), sf.depends_on.clone(), svc));
        }
        // dependencies must exist, then order them (Kahn, alphabetical among the ready ones)
        for (key, deps, _) in &planned {
            for d in deps {
                if !planned.iter().any(|(k, _, _)| k == d) {
                    return Err(format!(
                        "service {key} depends_on {d}, which is not defined"
                    ));
                }
                if d == key {
                    return Err(format!("service {key} depends on itself"));
                }
            }
        }
        let mut ordered: Vec<PlannedService> = Vec::new();
        let mut done: Vec<String> = Vec::new();
        while ordered.len() < planned.len() {
            let next = planned
                .iter()
                .find(|(k, deps, _)| !done.contains(k) && deps.iter().all(|d| done.contains(d)));
            match next {
                Some((k, _, svc)) => {
                    done.push(k.clone());
                    ordered.push(svc.clone());
                }
                None => {
                    let stuck: Vec<&str> = planned
                        .iter()
                        .filter(|(k, _, _)| !done.contains(k))
                        .map(|(k, _, _)| k.as_str())
                        .collect();
                    return Err(format!(
                        "depends_on has a cycle among: {}",
                        stuck.join(", ")
                    ));
                }
            }
        }
        Ok(Plan {
            app: self.name.clone(),
            grouped,
            services: ordered,
            missing,
        })
    }
}

impl Plan {
    /// Turn the plan into a preview copy: every service gets the preview label, a lifetime, and
    /// a host under the label (`pr-42.myapp.example.com`). The names (`myapp--pr-42-...`) were
    /// already made from the renamed app, so volumes, networks and containers are separate from
    /// the real app's. A preview is never protected, databases included: previews expire.
    pub fn into_preview(mut self, label: &str, ttl_secs: u64) -> Result<Plan, String> {
        crabploy_types::validate_preview_label(label)?;
        for svc in &mut self.services {
            svc.spec.preview = label.to_owned();
            svc.spec.preview_ttl_secs = ttl_secs;
            svc.spec.protected = false;
            // The host ports belong to the real service; a preview copy runs without them.
            svc.spec.ports.clear();
            svc.spec.domain = crabploy_types::preview_domain(&svc.spec.domain, label);
            for r in &mut svc.spec.routes {
                r.host = crabploy_types::preview_domain(&r.host, label);
            }
            svc.spec
                .validate()
                .map_err(|m| format!("service {}: {m}", svc.key))?;
        }
        Ok(self)
    }
}

#[allow(clippy::too_many_arguments)]
fn plan_service(
    app: &str,
    grouped: bool,
    key: &str,
    sf: &ServiceFile,
    base: &Path,
    lookup: &dyn Fn(&str) -> Option<String>,
    declared: &[String],
    missing: &mut Vec<String>,
) -> Result<PlannedService, String> {
    let mut miss = Vec::new();
    let mut ex = |t: &str| interpolate(t, lookup, &mut miss);
    // `image` pulls, `build` builds on the server; a service has exactly one of them.
    let (image, tag, build_spec, build_plan) = match &sf.build {
        Some(dir) => {
            if !sf.image.trim().is_empty() {
                return Err("use `image` or `build`, not both: with `build` the server builds the image from your Dockerfile".into());
            }
            let dir = ex(dir)?;
            let dockerfile = ex(sf.dockerfile.as_deref().unwrap_or("Dockerfile"))?;
            crabploy_types::validate_dockerfile_path(&dockerfile)?;
            let build_where = sf
                .build_where
                .as_deref()
                .map(BuildWhere::parse)
                .transpose()?;
            let mut args = BTreeMap::new();
            for (k, v) in &sf.build_args {
                crabploy_types::validate_build_arg_name(k)?;
                args.insert(k.clone(), ex(v)?);
            }
            (
                String::new(),
                String::new(),
                Some(crabploy_types::BuildSpec {
                    dockerfile: dockerfile.clone(),
                }),
                Some(BuildPlan {
                    context: base.join(dir),
                    dockerfile,
                    args,
                    build_where,
                }),
            )
        }
        None => {
            if sf.dockerfile.is_some() || !sf.build_args.is_empty() || sf.build_where.is_some() {
                return Err(
                    "`dockerfile`, `build_args` and `build_where` only go with `build`".into(),
                );
            }
            if sf.image.trim().is_empty() {
                return Err("add `image = \"...\"` or `build = \".\"`".into());
            }
            let image_full = ex(&sf.image)?;
            let (image, tag) = split_image_tag(&image_full);
            (image, tag, None, None)
        }
    };
    let domain = ex(&sf.domain)?;
    let mut routes = Vec::new();
    for r in &sf.routes {
        routes.push(crabploy_types::AppRoute {
            host: ex(&r.host)?,
            path: ex(&r.path)?,
            port: r.port.unwrap_or(0),
            strip_prefix: r.strip_prefix,
        });
    }
    let mut command = sf.command.clone();
    let mut entrypoint = sf.entrypoint.clone();
    for argv in [&mut command, &mut entrypoint].into_iter().flatten() {
        for a in argv.iter_mut() {
            *a = ex(a)?;
        }
    }
    // `./path:/target` ships files; anything else is a named volume. Variables are expanded
    // first, so `${DATA_DIR:-data}:/data` works.
    let vols: Vec<String> = sf.volumes.iter().map(|v| ex(v)).collect::<Result<_, _>>()?;
    let ports: Vec<String> = sf.ports.iter().map(|p| ex(p)).collect::<Result<_, _>>()?;
    let mut volumes = Vec::new();
    let mut files: Vec<FileMount> = Vec::new();
    for v in &vols {
        match v.split_once(':') {
            Some((src, rest)) if src.starts_with("./") || src.starts_with("../") => {
                let target = rest
                    .strip_suffix(":ro")
                    .or(rest.strip_suffix(":rw"))
                    .unwrap_or(rest);
                files.extend(read_files(base, src, target, declared, lookup, &mut miss)?);
            }
            _ => volumes.push(v.clone()),
        }
    }
    let (values, req, optional, named_unset) =
        collect_env(&sf.env, sf.env_names_from.as_deref(), base, lookup)?;
    merge_missing(&mut miss, req);
    merge_missing(missing, miss);

    // A service that opens ports and has no web address has no page to ask for `/up`: check the
    // first TCP port instead, or just that it stays up when it only speaks UDP.
    let mut health = sf.health.clone();
    if !ports.is_empty()
        && health == crabploy_types::default_health()
        && domain.is_empty()
        && routes.is_empty()
    {
        health = "tcp".into();
    }
    let kind = sf.kind.clone().unwrap_or_else(default_kind);
    let name = if grouped {
        service_app_name(app, key)
    } else {
        app.to_owned()
    };
    let spec = AppSpec {
        name,
        image,
        domain,
        port: sf.port,
        health,
        protected: sf.protected.unwrap_or(kind == "database"),
        command,
        entrypoint,
        strategy: sf
            .strategy
            .unwrap_or(if volumes.is_empty() && ports.is_empty() {
                Strategy::BlueGreen
            } else {
                Strategy::Recreate
            }),
        volumes,
        group: if grouped {
            app.to_owned()
        } else {
            String::new()
        },
        service: if grouped {
            key.to_owned()
        } else {
            String::new()
        },
        kind,
        files,
        preview: String::new(),
        preview_ttl_secs: 0,
        backup: sf.backup.clone(),
        routes,
        ports,
        build: build_spec,
    };
    // Shape check now, unless a variable is still missing (its value could change the result).
    if missing.is_empty() {
        spec.validate()?;
    }
    Ok(PlannedService {
        key: key.to_owned(),
        spec,
        tag,
        env: values,
        env_not_set: optional,
        env_names_unset: named_unset,
        build: build_plan,
    })
}

/// Read `src` (a file, or a directory with all its files) relative to `base`, to be placed at
/// `target` in the container. Refuses anything that resolves outside `base`.
fn read_files(
    base: &Path,
    src: &str,
    target: &str,
    declared: &[String],
    lookup: &dyn Fn(&str) -> Option<String>,
    missing: &mut Vec<String>,
) -> Result<Vec<FileMount>, String> {
    let root = base
        .canonicalize()
        .map_err(|e| format!("cannot read {}: {e}", base.display()))?;
    let path = base
        .join(src)
        .canonicalize()
        .map_err(|e| format!("cannot read {src}: {e}"))?;
    if !path.starts_with(&root) {
        return Err(format!(
            "{src} is outside the app's folder; only files next to crabploy.toml can be shipped"
        ));
    }
    let mut out = Vec::new();
    let mut total = 0usize;
    let mut stack = vec![(path.clone(), target.trim_end_matches('/').to_owned())];
    while let Some((p, t)) = stack.pop() {
        let meta =
            std::fs::metadata(&p).map_err(|e| format!("cannot read {}: {e}", p.display()))?;
        if meta.is_dir() {
            let mut entries: Vec<_> = std::fs::read_dir(&p)
                .map_err(|e| format!("cannot read {}: {e}", p.display()))?
                .filter_map(|e| e.ok())
                .collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let child = e.path().canonicalize().map_err(|e| e.to_string())?;
                if !child.starts_with(&root) {
                    return Err(format!(
                        "{} resolves outside the app's folder",
                        e.path().display()
                    ));
                }
                let name = e.file_name().to_string_lossy().into_owned();
                stack.push((child, format!("{t}/{name}")));
            }
        } else {
            let content =
                std::fs::read(&p).map_err(|e| format!("cannot read {}: {e}", p.display()))?;
            let content = expand_shipped(content, declared, lookup, missing);
            total += content.len();
            if total > crabploy_types::MAX_FILES_BYTES {
                return Err(format!(
                    "{src} is larger than the {} byte limit for shipped files",
                    crabploy_types::MAX_FILES_BYTES
                ));
            }
            #[cfg(unix)]
            let mode = {
                use std::os::unix::fs::PermissionsExt;
                (meta.permissions().mode() & 0o777) | 0o400
            };
            #[cfg(not(unix))]
            let mode = 0o644;
            out.push(FileMount {
                target: t,
                content: crabploy_types::b64::encode(&content),
                mode,
            });
        }
    }
    out.sort_by(|a, b| a.target.cmp(&b.target));
    Ok(out)
}

#[derive(Debug, PartialEq, Eq)]
pub enum SpecError {
    Syntax(String),
    Missing(Vec<String>),
}

/// The variables in a `.env` file: `KEY=value`, optional `export `, single or double quotes,
/// `#` comments. Process environment variables win over it.
pub fn parse_dotenv(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_prefix("export ")
            .map(str::trim_start)
            .unwrap_or(line);
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        let name = name.trim();
        let valid = !name.is_empty()
            && name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            continue;
        }
        let value = value.trim();
        let value = if let Some(inner) = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\''))
        {
            // the `'\''` sequence is how a single quote is written inside single quotes
            inner.replace("'\\''", "'")
        } else if let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
            inner.replace("\\\"", "\"").replace("\\\\", "\\")
        } else {
            // unquoted: a trailing ` # comment` is not part of the value
            value
                .split_once(" #")
                .map(|(v, _)| v.trim_end())
                .unwrap_or(value)
                .to_owned()
        };
        out.insert(name.to_owned(), value);
    }
    out
}

/// The names in a dotenv-style schema file (varlock's `.env.schema`, see docs/spec/verified.md):
/// skip blank and `#` lines; take the text before the first `=` if it looks like a name.
pub fn names_from_schema(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_prefix("export ")
            .map(str::trim_start)
            .unwrap_or(line);
        let Some((name, _)) = line.split_once('=') else {
            continue;
        };
        let name = name.trim();
        let valid = !name.is_empty()
            && name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if valid && !names.contains(&name.to_string()) {
            names.push(name.to_owned());
        }
    }
    names
}

/// Pick the values to send. With `env = ["A", "B"]` the values come from the environment
/// (unset is an error). With an `[env]` table the values are written in the file and may use
/// `${VAR}`. Names from `env_names_from` are added when set and skipped quietly when not.
/// `lookup` is the process environment, injected so tests do not touch it.
///
/// Returns (values, names that must be set but are not, names only the schema listed and not set).
#[allow(clippy::type_complexity)]
pub fn collect_env(
    field: &EnvField,
    names_from: Option<&str>,
    base_dir: &Path,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<
    (
        BTreeMap<String, String>,
        Vec<String>,
        Vec<String>,
        Vec<String>,
    ),
    String,
> {
    let mut values = BTreeMap::new();
    // names listed in `env = [...]` that have no value here: the server may hold one
    let mut named_unset = Vec::new();
    let mut missing_required = Vec::new();
    let mut missing_optional = Vec::new();
    let mut explicit: Vec<String> = Vec::new();
    match field {
        EnvField::Names(names) => {
            for name in names {
                explicit.push(name.clone());
                match lookup(name) {
                    Some(v) => {
                        values.insert(name.clone(), v);
                    }
                    None => {
                        missing_required.push(name.clone());
                        named_unset.push(name.clone());
                    }
                }
            }
        }
        EnvField::Values(map) => {
            for (name, raw) in map {
                explicit.push(name.clone());
                let v = interpolate(raw, lookup, &mut missing_required)
                    .map_err(|e| format!("env {name}: {e}"))?;
                values.insert(name.clone(), v);
            }
        }
    }
    if let Some(rel) = names_from {
        let path = base_dir.join(rel);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read env_names_from {}: {e}", path.display()))?;
        for name in names_from_schema(&text) {
            if explicit.contains(&name) {
                continue;
            }
            match lookup(&name) {
                Some(v) => {
                    values.insert(name, v);
                }
                None => missing_optional.push(name),
            }
        }
    }
    Ok((values, missing_required, missing_optional, named_unset))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<AppFile, String> {
        toml::from_str(s).map_err(|e| e.to_string())
    }

    fn lookup_from(pairs: &[(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        let m: BTreeMap<&'static str, &'static str> = pairs.iter().copied().collect();
        move |n| m.get(n).map(|v| v.to_string())
    }

    fn plan_of(text: &str, lk: &dyn Fn(&str) -> Option<String>) -> Result<Plan, String> {
        parse(text)?.plan(Path::new("."), lk)
    }

    #[test]
    fn minimal_file_gets_defaults_and_validates() {
        let f =
            parse("name = \"myapp\"\nimage = \"ghcr.io/x/myapp\"\ndomain = \"myapp.example.com\"")
                .unwrap();
        assert_eq!(
            (f.port, f.health.as_str(), f.protected),
            (3000, "/up", false)
        );
        let p = f.plan(Path::new("."), &|_| None).unwrap();
        assert!(!p.grouped && p.services.len() == 1 && p.missing.is_empty());
        let s = &p.services[0];
        assert_eq!(s.spec.name, "myapp");
        assert_eq!(s.spec.image, "ghcr.io/x/myapp");
        assert!(s.spec.group.is_empty() && s.spec.service.is_empty());
        assert_eq!(s.tag, "");
    }

    #[test]
    fn typos_are_errors() {
        assert!(parse("name = \"a\"\nimage = \"i\"\ndomain = \"a.b\"\nprotcted = true").is_err());
        assert!(
            parse("image = \"i\"\ndomain = \"a.b\"").is_err(),
            "name is required"
        );
    }

    #[test]
    fn a_file_needs_an_image_or_services_but_not_both() {
        let none = parse("name = \"a\"").unwrap();
        assert!(none.plan(Path::new("."), &|_| None).is_err());
        let both = parse("name = \"a\"\nimage = \"i\"\n[services.x]\nimage = \"j\"").unwrap();
        assert!(both
            .plan(Path::new("."), &|_| None)
            .unwrap_err()
            .contains("not both"));
    }

    #[test]
    fn interpolation_follows_compose_rules() {
        let lk = lookup_from(&[("A", "1"), ("EMPTY", "")]);
        let t = |s: &str| {
            let mut missing = vec![];
            let out = interpolate(s, &lk, &mut missing).unwrap();
            (out, missing)
        };
        assert_eq!(t("x-${A}-y").0, "x-1-y");
        assert_eq!(t("${NOPE:-fallback}").0, "fallback");
        assert_eq!(
            t("${EMPTY:-fallback}").0,
            "fallback",
            ":- also covers empty values"
        );
        assert_eq!(t("${A:-fallback}").0, "1");
        assert_eq!(
            t("$${A}").0,
            "${A}",
            "double dollar escapes a literal brace"
        );
        assert_eq!(t("plain $ dollar").0, "plain $ dollar");
        assert!(t("${A}").1.is_empty());
        assert_eq!(t("${NOPE} and ${ALSO}").1, ["NOPE", "ALSO"]);
        let mut m = vec![];
        assert!(interpolate("${A", &lk, &mut m).is_err());
        assert!(interpolate("${1X}", &lk, &mut m).is_err());
        assert!(interpolate("${}", &lk, &mut m).is_err());
    }

    #[test]
    fn a_full_app_file_with_a_table_env_volumes_and_command() {
        let lk = lookup_from(&[("DB_PASSWORD", "s3cret")]);
        let text = r#"
name = "db"
image = "postgres"
port = 5432
health = "tcp"
protected = true
strategy = "recreate"
volumes = ["data:/var/lib/postgresql/data"]
command = ["postgres", "-c", "wal_level=logical"]
[env]
POSTGRES_PASSWORD = "${DB_PASSWORD}"
POSTGRES_DB = "app"
"#;
        let p = plan_of(text, &lk).unwrap();
        let s = &p.services[0];
        assert!(s.spec.is_internal() && s.spec.protected);
        assert_eq!(s.spec.strategy, Strategy::Recreate);
        assert_eq!(s.env["POSTGRES_PASSWORD"], "s3cret");
        assert_eq!(s.env["POSTGRES_DB"], "app");
        // without the password set, we are told which variable is missing
        let none = plan_of(text, &lookup_from(&[])).unwrap();
        assert_eq!(none.missing, ["DB_PASSWORD"]);
    }

    #[test]
    fn domain_auto_is_accepted() {
        let p = plan_of("name = \"a\"\nimage = \"i\"\ndomain = \"auto\"", &|_| None).unwrap();
        assert_eq!(
            p.services[0].spec.domain, "auto",
            "the server resolves it, the client sends it as is"
        );
    }

    #[test]
    fn apps_with_volumes_default_to_recreate() {
        let strategy = |t: &str| plan_of(t, &|_| None).unwrap().services[0].spec.strategy;
        assert_eq!(
            strategy("name = \"a\"\nimage = \"i\"\nvolumes = [\"d:/data\"]"),
            Strategy::Recreate
        );
        assert_eq!(strategy("name = \"a\"\nimage = \"i\""), Strategy::BlueGreen);
        let bad = plan_of(
            "name = \"a\"\nimage = \"i\"\nvolumes = [\"d:/data\"]\nstrategy = \"bluegreen\"",
            &|_| None,
        );
        assert!(
            bad.is_err(),
            "an explicit bluegreen with a volume is refused"
        );
    }

    #[test]
    fn image_tags_are_split_off() {
        assert_eq!(
            split_image_tag("postgres:17-alpine"),
            ("postgres".into(), "17-alpine".into())
        );
        assert_eq!(split_image_tag("postgres"), ("postgres".into(), "".into()));
        assert_eq!(
            split_image_tag("localhost:5000/y"),
            ("localhost:5000/y".into(), "".into())
        );
        assert_eq!(
            split_image_tag("localhost:5000/y:v2"),
            ("localhost:5000/y".into(), "v2".into())
        );
        assert_eq!(
            split_image_tag("x/y@sha256:abc"),
            ("x/y".into(), "@sha256:abc".into())
        );
    }

    const STACK: &str = r#"
name = "cms"

[services.web]
image = "cms/app:1.2"
depends_on = ["database", "cache"]
domain = "${DOMAIN}"
port = 8055
health = "tcp"
volumes = ["uploads:/uploads"]
[services.web.env]
DB_HOST = "database"
DB_PASSWORD = "${DB_PASSWORD}"

[services.database]
image = "postgres:16-alpine"
kind = "database"
port = 5432
health = "tcp"
volumes = ["pg:/var/lib/postgresql/data"]
[services.database.env]
POSTGRES_PASSWORD = "${DB_PASSWORD}"

[services.cache]
image = "redis:7"
kind = "database"
port = 6379
health = "tcp"

[inputs.DOMAIN]
required = true
[generate]
DB_PASSWORD = "password:24"
"#;

    #[test]
    fn services_deploy_in_dependency_order_with_their_own_names_and_defaults() {
        let lk = lookup_from(&[("DOMAIN", "cms.example.com"), ("DB_PASSWORD", "pw")]);
        let p = plan_of(STACK, &lk).unwrap();
        assert!(p.grouped && p.missing.is_empty());
        let order: Vec<&str> = p.services.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(
            order,
            ["cache", "database", "web"],
            "dependencies first, then by name"
        );
        let web = &p.services[2];
        assert_eq!(web.spec.name, "cms-web");
        assert_eq!(
            (web.spec.group.as_str(), web.spec.service.as_str()),
            ("cms", "web")
        );
        assert_eq!(web.spec.domain, "cms.example.com");
        assert_eq!(
            (web.spec.image.as_str(), web.tag.as_str()),
            ("cms/app", "1.2")
        );
        assert!(!web.spec.protected, "an app is not protected by default");
        assert_eq!(
            web.env["DB_HOST"], "database",
            "service names are used as written"
        );
        let db = &p.services[1];
        assert!(db.spec.protected, "a database is protected by default");
        assert_eq!(db.spec.strategy, Strategy::Recreate, "it owns a volume");
        assert_eq!(db.spec.kind, "database");
        assert!(db.spec.is_internal());
        // without the inputs, every missing name is reported once
        let none = plan_of(STACK, &lookup_from(&[])).unwrap();
        assert_eq!(none.missing, ["DB_PASSWORD", "DOMAIN"]);
    }

    #[test]
    fn service_problems_are_reported_by_name() {
        let lk = |_: &str| None;
        let e = plan_of(
            "name = \"a\"\n[services.x]\nimage = \"i\"\ndepends_on = [\"y\"]",
            &lk,
        )
        .unwrap_err();
        assert!(e.contains("depends_on y"), "{e}");
        let e = plan_of(
            "name = \"a\"\n[services.x]\nimage = \"i\"\ndepends_on = [\"y\"]\n[services.y]\nimage = \"i\"\ndepends_on = [\"x\"]",
            &lk,
        )
        .unwrap_err();
        assert!(e.contains("cycle"), "{e}");
        let e = plan_of(
            "name = \"a\"\n[services.x]\nimage = \"i\"\nkind = \"cache\"",
            &lk,
        )
        .unwrap_err();
        assert!(e.contains("service x") && e.contains("kind"), "{e}");
        // A route needs a valid host and path; two services cannot claim the same host and path.
        for bad in [
            "[[services.x.routes]]\nhost = \"not a host\"\n",
            "[[services.x.routes]]\nhost = \"h.example.com\"\npath = \"api\"\n",
            "[[services.x.routes]]\nhost = \"h.example.com\"\npath = \"/a/../b\"\n",
        ] {
            let text = format!("name = \"a\"\n[services.x]\nimage = \"i\"\n{bad}");
            assert!(plan_of(&text, &lk).is_err(), "{bad}");
        }
    }

    #[test]
    fn routes_share_a_host_by_path_and_default_to_the_service_port() {
        let p = plan_of(
            "name = \"shop\"\n\
             [services.web]\nimage = \"w\"\ndomain = \"shop.example.com\"\nport = 3002\n\
             [services.api]\nimage = \"a\"\nport = 3001\n\
             [[services.api.routes]]\nhost = \"shop.example.com\"\npath = \"/api/\"\nstrip_prefix = true\n\
             [[services.api.routes]]\nhost = \"metrics.example.com\"\nport = 9100\n",
            &|_| None,
        )
        .unwrap();
        let api = p.services.iter().find(|s| s.key == "api").unwrap();
        assert!(!api.spec.is_internal());
        let claims = api.spec.claims();
        assert_eq!(claims.len(), 2);
        assert_eq!(
            (
                claims[0].host.as_str(),
                claims[0].prefix.as_str(),
                claims[0].port,
                claims[0].strip_prefix
            ),
            ("shop.example.com", "/api", 3001, true)
        );
        assert_eq!((claims[1].prefix.as_str(), claims[1].port), ("/", 9100));
        let web = p.services.iter().find(|s| s.key == "web").unwrap();
        assert_eq!(web.spec.claims()[0].prefix, "/");
        // A preview moves every route host under the label.
        let pv = p.into_preview("pr-7", 3600).unwrap();
        let api = pv.services.iter().find(|s| s.key == "api").unwrap();
        assert_eq!(api.spec.routes[0].host, "pr-7.shop.example.com");
    }

    #[test]
    fn service_names_become_valid_app_names() {
        let p = plan_of(
            "name = \"plausible\"\n[services.plausible_events_db]\nimage = \"i\"\nhealth = \"tcp\"\n[services.x]\nimage = \"i\"",
            &|_| None,
        )
        .unwrap();
        let names: Vec<_> = p.services.iter().map(|s| s.spec.name.as_str()).collect();
        assert_eq!(names, ["plausible-plausible-events-db", "plausible-x"]);
        // the DNS name other services use stays as written
        assert_eq!(p.services[0].spec.service, "plausible_events_db");
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("crabploy-af-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    use std::path::PathBuf;

    #[test]
    fn files_and_directories_next_to_the_file_are_shipped_and_nothing_else() {
        let d = tmpdir("files");
        std::fs::create_dir_all(d.join("files/conf")).unwrap();
        std::fs::write(d.join("files/a.xml"), "<a/>").unwrap();
        std::fs::write(d.join("files/conf/b.xml"), "<b/>").unwrap();
        std::fs::write(d.join("outside.txt"), "no").ok();
        let text = |vols: &str| format!("name = \"a\"\nimage = \"i\"\nvolumes = [{vols}]");
        let f = parse(&text(
            "\"./files/a.xml:/etc/app/a.xml:ro\", \"./files/conf:/etc/app/conf.d\", \"data:/data\"",
        ))
        .unwrap();
        let p = f.plan(&d, &|_| None).unwrap();
        let spec = &p.services[0].spec;
        let targets: Vec<&str> = spec.files.iter().map(|f| f.target.as_str()).collect();
        assert_eq!(targets, ["/etc/app/a.xml", "/etc/app/conf.d/b.xml"]);
        assert_eq!(
            crabploy_types::b64::decode(&spec.files[0].content).unwrap(),
            b"<a/>"
        );
        assert_eq!(spec.volumes, ["data:/data"], "named volumes stay volumes");
        // a path that leaves the folder is refused
        let sub = d.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let f = parse(&text("\"../outside.txt:/x\"")).unwrap();
        let e = f.plan(&sub, &|_| None).unwrap_err();
        assert!(e.contains("outside"), "{e}");
        // a file that does not exist is a clear error
        let f = parse(&text("\"./nope:/x\"")).unwrap();
        assert!(f.plan(&d, &|_| None).unwrap_err().contains("nope"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn dotenv_files_are_read_the_way_people_write_them() {
        let m = parse_dotenv(
            "# c\nA=1\nexport B = two # trailing\nC='it'\\''s'\nD=\"say \\\"hi\\\"\"\nnot a name=1\nE=\n",
        );
        assert_eq!(m["A"], "1");
        assert_eq!(m["B"], "two");
        assert_eq!(m["C"], "it's");
        assert_eq!(m["D"], "say \"hi\"");
        assert_eq!(m["E"], "");
        assert!(!m.contains_key("not a name"));
    }

    #[test]
    fn schema_names_are_scanned_like_varlock_files() {
        let schema = "\
# This is the header
# @currentEnv=$APP_ENV
# ---

# @required @sensitive
DATABASE_URL=
# a normal comment mentioning @decorators
APP_ENV=dev
export SECRET_KEY=abc # trailing comment
# COMMENTED_OUT=1
not a name=1
9STARTS_WITH_DIGIT=1
DUP=1
DUP=2
no_equals_here
";
        assert_eq!(
            names_from_schema(schema),
            ["DATABASE_URL", "APP_ENV", "SECRET_KEY", "DUP"]
        );
    }

    #[test]
    fn env_collection_sends_only_the_named_variables() {
        let dir = tmpdir("env");
        std::fs::write(
            dir.join(".env.schema"),
            "FROM_SCHEMA=\nOPTIONAL_UNSET=\nEXPLICIT=\n",
        )
        .unwrap();
        let f = parse(
            "name = \"a\"\nimage = \"i\"\ndomain = \"a.b\"\nenv = [\"EXPLICIT\", \"REQUIRED_UNSET\"]\nenv_names_from = \".env.schema\"",
        )
        .unwrap();
        let process_env: BTreeMap<&str, &str> = [
            ("FROM_SCHEMA", "1"),
            ("EXPLICIT", "2"),
            ("PATH", "/bin"),
            ("HOME", "/home/x"),
        ]
        .into();
        let p = f
            .plan(&dir, &|n| process_env.get(n).map(|v| v.to_string()))
            .unwrap();
        let s = &p.services[0];
        assert_eq!(
            s.env.keys().collect::<Vec<_>>(),
            ["EXPLICIT", "FROM_SCHEMA"],
            "PATH and HOME must not leak"
        );
        assert_eq!(p.missing, ["REQUIRED_UNSET"]);
        assert_eq!(s.env_not_set, ["OPTIONAL_UNSET"]);
    }

    /// The file with its name changed the way `deploy --preview` does before planning.
    fn preview_plan(text: &str, label: &str, ttl: u64) -> Result<Plan, String> {
        let mut f = parse(text)?;
        f.name = crabploy_types::preview_name(&f.name, label);
        f.plan(Path::new("."), &|_| None)?.into_preview(label, ttl)
    }

    #[test]
    fn a_single_service_preview_gets_its_own_name_host_label_and_lifetime() {
        let p = preview_plan(
            "name = \"myapp\"\nimage = \"ghcr.io/x/myapp\"\ndomain = \"myapp.example.com\"\nport = 3000\n",
            "pr-42",
            3600,
        )
        .unwrap();
        let s = &p.services[0].spec;
        assert_eq!(s.name, "myapp--pr-42");
        assert_eq!(s.domain, "pr-42.myapp.example.com");
        assert_eq!((s.preview.as_str(), s.preview_ttl_secs), ("pr-42", 3600));
        assert!(!s.protected);
    }

    #[test]
    fn a_multi_service_preview_has_its_own_group_volumes_and_unprotected_databases() {
        let p = preview_plan(
            r#"
name = "shop"
[services.web]
image = "x/web"
domain = "shop.example.com"
depends_on = ["db"]
[services.db]
image = "postgres:17"
kind = "database"
port = 5432
health = "tcp"
volumes = ["data:/var/lib/postgresql/data"]
"#,
            "pr-7",
            0,
        )
        .unwrap();
        let web = p.services.iter().find(|s| s.key == "web").unwrap();
        let db = p.services.iter().find(|s| s.key == "db").unwrap();
        // everything lives under the preview's own group, so names, the private network and the
        // volume names (which come from the app name) cannot collide with the real app
        assert_eq!(web.spec.group, "shop--pr-7");
        assert_eq!(db.spec.group, "shop--pr-7");
        assert!(web.spec.name.starts_with("shop--pr-7") && db.spec.name.starts_with("shop--pr-7"));
        assert_eq!(web.spec.domain, "pr-7.shop.example.com");
        assert_eq!(db.spec.domain, "", "an internal service stays internal");
        assert!(!db.spec.protected, "previews expire, databases included");
        assert_eq!(db.spec.preview, "pr-7");
        // the real app's volume would be crabploy_shop-db_data; the preview's differs
        assert_ne!(
            crabploy_types::volume_name(&db.spec.name, "data"),
            crabploy_types::volume_name("shop-db", "data")
        );
    }

    #[test]
    fn a_bad_label_is_rejected_before_anything_is_sent() {
        assert!(preview_plan("name = \"a\"\nimage = \"i\"\n", "PR_1", 0).is_err());
        assert!(preview_plan("name = \"a\"\nimage = \"i\"\n", "", 0).is_err());
    }

    #[test]
    fn a_game_server_is_five_lines_and_gets_recreate_and_a_tcp_check() {
        let p = plan_of(
            "name = \"noray\"\nimage = \"ghcr.io/x/noray-go\"\nport = 8890\nports = [\"8890\", \"8809/udp\", \"49152-51200/udp\"]",
            &|_| None,
        )
        .unwrap();
        let s = &p.services[0].spec;
        assert_eq!(s.ports, ["8890", "8809/udp", "49152-51200/udp"]);
        assert_eq!(s.strategy, Strategy::Recreate, "one host port, one owner");
        assert_eq!(s.health, "tcp", "no web page to ask for /up");
        assert!(s.domain.is_empty());
    }

    #[test]
    fn ports_with_a_web_address_keep_the_http_check_unless_told_otherwise() {
        let h = |t: &str| {
            plan_of(t, &|_| None).unwrap().services[0]
                .spec
                .health
                .clone()
        };
        assert_eq!(
            h("name = \"a\"\nimage = \"i\"\ndomain = \"a.b.c\"\nports = [\"2222\"]"),
            "/up"
        );
        assert_eq!(
            h("name = \"a\"\nimage = \"i\"\nports = [\"9/udp\"]\nhealth = \"running\""),
            "running"
        );
    }

    #[test]
    fn a_bad_ports_entry_is_refused_before_anything_is_sent() {
        let e = plan_of("name = \"a\"\nimage = \"i\"\nports = [\"80\"]", &|_| None).unwrap_err();
        assert!(e.contains("HTTP proxy"), "{e}");
        let e = plan_of("name = \"a\"\nimage = \"i\"\nports = [\"99999\"]", &|_| {
            None
        })
        .unwrap_err();
        assert!(e.contains("99999"), "{e}");
    }

    #[test]
    fn ports_can_use_variables_and_a_preview_runs_without_them() {
        let p = plan_of(
            "name = \"a\"\nimage = \"i\"\nports = [\"${GAME_PORT:-7777}/udp\"]",
            &|_| None,
        )
        .unwrap();
        assert_eq!(p.services[0].spec.ports, ["7777/udp"]);
        let pv = preview_plan(
            "name = \"a\"\nimage = \"i\"\nports = [\"7777/udp\"]",
            "pr-3",
            60,
        )
        .unwrap();
        assert!(pv.services[0].spec.ports.is_empty());
        assert_eq!(pv.services[0].spec.preview, "pr-3");
    }

    #[test]
    fn a_service_that_builds_is_four_lines_and_has_no_image() {
        let p = plan_of(
            "name = \"shop\"\nbuild = \".\"\nport = 3000\ndomain = \"shop.example.com\"",
            &|_| None,
        )
        .unwrap();
        let svc = &p.services[0];
        assert_eq!(svc.spec.image, "", "the server names the image it builds");
        assert_eq!(
            svc.spec.build,
            Some(crabploy_types::BuildSpec {
                dockerfile: "Dockerfile".into()
            })
        );
        let b = svc.build.as_ref().expect("a build plan");
        assert_eq!(b.dockerfile, "Dockerfile");
        assert!(b.context.ends_with("."));
        assert!(b.args.is_empty());
        assert_eq!(svc.tag, "");
    }

    #[test]
    fn image_and_build_are_mutually_exclusive_with_a_clear_message() {
        let both = parse("name = \"a\"\nimage = \"i\"\nbuild = \".\"").unwrap();
        let e = both.plan(Path::new("."), &|_| None).err().unwrap();
        assert!(e.contains("`image` or `build`"), "{e}");
        let e = both.services_as_written().err().unwrap();
        assert!(e.contains("`image` or `build`"), "{e}");
        let e = plan_of("name = \"a\"\ndockerfile = \"x\"\nimage = \"i\"", &|_| None)
            .err()
            .unwrap();
        assert!(e.contains("only go with `build`"), "{e}");
        let e = plan_of("name = \"a\"\nport = 80", &|_| None).err().unwrap();
        assert!(e.contains("nothing to deploy"), "{e}");
    }

    #[test]
    fn build_args_expand_variables_and_never_reach_the_stored_definition() {
        let p = plan_of(
            "name = \"a\"\nbuild = \"web\"\ndockerfile = \"docker/Dockerfile.prod\"\n[build_args]\nNPM_TOKEN = \"${NPM_TOKEN}\"\nMODE = \"${MODE:-prod}\"",
            &lookup_from(&[("NPM_TOKEN", "s3cret-value")]),
        )
        .unwrap();
        let b = p.services[0].build.as_ref().unwrap();
        assert_eq!(b.args["NPM_TOKEN"], "s3cret-value");
        assert_eq!(b.args["MODE"], "prod");
        assert!(b.context.ends_with("web"));
        let stored = serde_json::to_string(&p.services[0].spec).unwrap();
        assert!(
            !stored.contains("s3cret-value"),
            "the definition never holds a build arg value: {stored}"
        );
        // a missing variable is reported like any other
        let p = plan_of(
            "name = \"a\"\nbuild = \".\"\n[build_args]\nNPM_TOKEN = \"${NPM_TOKEN}\"",
            &|_| None,
        )
        .unwrap();
        assert_eq!(p.missing, ["NPM_TOKEN"]);
    }

    #[test]
    fn bad_build_settings_are_refused_before_anything_is_sent() {
        for (extra, what) in [
            ("dockerfile = \"/etc/passwd\"", "dockerfile"),
            ("dockerfile = \"../Dockerfile\"", "dockerfile"),
            ("[build_args]\nPATH = \"x\"", "not allowed"),
            ("[build_args]\n1BAD = \"x\"", "build argument"),
            ("[build_args]\nDOCKER_HOST = \"x\"", "not allowed"),
        ] {
            let text = format!("name = \"a\"\nbuild = \".\"\n{extra}");
            let e = plan_of(&text, &|_| None).err().unwrap_or_default();
            assert!(e.contains(what), "{extra}: {e}");
        }
    }

    #[test]
    fn services_can_build_and_pull_side_by_side() {
        let p = plan_of(
            "name = \"shop\"\n[services.web]\nbuild = \"web\"\ndomain = \"shop.example.com\"\n[services.db]\nimage = \"postgres:17\"\nkind = \"database\"",
            &|_| None,
        )
        .unwrap();
        let web = p.services.iter().find(|s| s.key == "web").unwrap();
        let db = p.services.iter().find(|s| s.key == "db").unwrap();
        assert!(web.build.is_some() && web.spec.image.is_empty());
        assert!(db.build.is_none() && db.spec.image == "postgres");
    }
}
