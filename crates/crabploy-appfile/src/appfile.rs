//! `crabploy.toml`: the app definition that lives in the app's repo (spec 1.1), and the env
//! forwarding of `crabploy deploy` (spec 1.4).

use std::collections::BTreeMap;
use std::path::Path;

use crabploy_types::{default_kind, service_app_name, AppSpec, FileMount, Strategy};
use serde::Deserialize;

/// `env` is a table of NAME = "value" pairs written in the file, where values may reference the
/// environment as `${VAR}` (ADR 0033). The list form (`env = ["A", "B"]`, names to forward from
/// the environment) is the old spelling of `forward = [...]`: it still works, with a warning.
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

/// `build`: a folder (built with its `Dockerfile`), a path to a Dockerfile (the context is the
/// file's folder), or a `[build]` table for the rare cases (ADR 0033).
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum BuildField {
    Path(String),
    Table(BuildTable),
}

/// `[build]`: a context other than the Dockerfile's folder, or build arguments.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BuildTable {
    /// The folder sent to the build (default `.`, the folder of crabploy.toml).
    #[serde(default)]
    pub context: Option<String>,
    /// The Dockerfile, relative to the context (default `Dockerfile`).
    #[serde(default)]
    pub dockerfile: Option<String>,
    /// `--build-arg` values; they may reference the environment as `${VAR}`.
    #[serde(default)]
    pub args: BTreeMap<String, String>,
}

/// One service of a multi-service app, as written under `[services.<name>]`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ServiceFile {
    /// Image, with its tag if it has one: `postgres:17-alpine`. Leave it out when the service
    /// uses `build`.
    #[serde(default)]
    pub image: String,
    /// Build the image from a Dockerfile: a folder (`.`), a Dockerfile path (`Dockerfile.prod`),
    /// or a `[build]` table. With `image` too, the image is built where the deploy runs and
    /// pushed to that registry name (ADR 0033).
    #[serde(default)]
    pub build: Option<BuildField>,
    /// Deprecated: the `dockerfile` of a `[build]` table (or a Dockerfile path in `build`).
    #[serde(default)]
    pub dockerfile: Option<String>,
    /// Deprecated: the `args` of a `[build]` table.
    #[serde(default)]
    pub build_args: BTreeMap<String, String>,
    /// Deprecated: where it builds is chosen when deploying (`--build local`, CRABPLOY_BUILD).
    /// Still honoured, with a warning.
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
    /// Values for this service: NAME = "value", `${VAR}` filled in from the environment.
    #[serde(default)]
    pub env: EnvField,
    /// Names to forward from the deploying machine's environment (plain shell variables that are
    /// in no `.env` file and no `.env.schema`).
    #[serde(default)]
    pub forward: Vec<String>,
    /// Deprecated: a `.env.schema` next to crabploy.toml is read by itself.
    #[serde(default)]
    pub env_names_from: Option<String>,
    #[serde(default)]
    pub command: Option<Vec<String>>,
    #[serde(default)]
    pub entrypoint: Option<Vec<String>>,
    /// Run the container as this user (`uid`, `uid:gid` or a name), like `docker run --user`.
    #[serde(default)]
    pub user: Option<String>,
    /// Seconds a new version may take to become healthy, when longer than the server's default.
    #[serde(default)]
    pub health_timeout: Option<u64>,
    /// `name:/path[:ro]` for a named volume, or `./file-or-dir:/path` to ship a file or a
    /// directory from next to this crabploy.toml into the container.
    #[serde(default)]
    pub volumes: Vec<String>,
    #[serde(default)]
    pub strategy: Option<Strategy>,
    /// Raw TCP/UDP ports to open on the server, like Docker's `--publish`: `"8890"`,
    /// `"8809/udp"`, `"49152-51200/udp"` (game servers, relays). Defaults to `recreate`.
    #[serde(default)]
    pub publish: Vec<String>,
    /// Deprecated name of `publish`.
    #[serde(default)]
    pub ports: Vec<String>,
    /// `network = "host"`: run on the server's own network, for services with very many ports.
    /// `publish` then lists the ports the app itself listens on.
    #[serde(default)]
    pub network: Option<crabploy_types::Network>,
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
    /// The app's stable id (ADR 0045): written by the first deploy, then kept in the file. A
    /// rename changes `name` but not this. Optional: a file that never deployed has none.
    #[serde(default)]
    pub id: String,
    /// The one-service shorthand: `image` (and the keys below) at the top level. A file has
    /// either this or `[services.*]` tables, not both.
    #[serde(default)]
    pub image: Option<String>,
    /// The one-service form of `build` (a folder, a Dockerfile path or a `[build]` table).
    #[serde(default)]
    pub build: Option<BuildField>,
    /// Deprecated: see `build`.
    #[serde(default)]
    pub dockerfile: Option<String>,
    /// Deprecated: the `args` of a `[build]` table.
    #[serde(default)]
    pub build_args: BTreeMap<String, String>,
    /// Deprecated: where it builds is chosen when deploying.
    #[serde(default)]
    pub build_where: Option<String>,
    /// Public hostname. Leave it out for an internal app (a database, a worker).
    #[serde(default)]
    pub domain: String,
    #[serde(default = "crabploy_types::default_port")]
    pub port: u16,
    #[serde(default = "crabploy_types::default_health")]
    pub health: String,
    /// Deprecated: the server is a choice of whoever deploys (`crabploy use`, `--profile`,
    /// CRABPLOY_SERVER). Still honoured, with a warning.
    #[serde(default)]
    pub server: Option<String>,
    #[serde(default)]
    pub protected: bool,
    #[serde(default)]
    pub env: EnvField,
    /// Names to forward from the deploying machine's environment.
    #[serde(default)]
    pub forward: Vec<String>,
    /// Deprecated: a `.env.schema` next to crabploy.toml is read by itself.
    #[serde(default)]
    pub env_names_from: Option<String>,
    #[serde(default)]
    pub command: Option<Vec<String>>,
    #[serde(default)]
    pub entrypoint: Option<Vec<String>>,
    /// Run the container as this user (`uid`, `uid:gid` or a name), like `docker run --user`.
    #[serde(default)]
    pub user: Option<String>,
    /// Seconds a new version may take to become healthy, when longer than the server's default.
    #[serde(default)]
    pub health_timeout: Option<u64>,
    /// Named volumes, `name:/path[:ro]` (or `./path:/path` to ship files).
    #[serde(default)]
    pub volumes: Vec<String>,
    /// `bluegreen` (default) or `recreate`. Apps with volumes or ports default to `recreate`.
    #[serde(default)]
    pub strategy: Option<Strategy>,
    /// Raw TCP/UDP ports to open on the server (the one-service form of the same key).
    #[serde(default)]
    pub publish: Vec<String>,
    /// Deprecated name of `publish`.
    #[serde(default)]
    pub ports: Vec<String>,
    /// `network = "host"` (the one-service form of the same key).
    #[serde(default)]
    pub network: Option<crabploy_types::Network>,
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
    interpolate_nested(input, lookup, missing, 0)
}

/// How deep `${A:-${B:-...}}` may go.
const MAX_NESTED_DEFAULTS: usize = 32;

fn interpolate_nested(
    input: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
    missing: &mut Vec<String>,
    level: usize,
) -> Result<String, String> {
    if level > MAX_NESTED_DEFAULTS {
        return Err(format!(
            "variable defaults are nested more than {MAX_NESTED_DEFAULTS} deep"
        ));
    }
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
                (None, Some(d)) => {
                    out.push_str(&interpolate_nested(d, lookup, missing, level + 1)?)
                }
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
    /// Where its variables come from, for `--dry-run`: `files` (the .env files or the
    /// .env.schema), `forward`, `env table`, `env_names_from <path>`.
    pub env_sources: Vec<String>,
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
    /// `build_where` from the file (deprecated, still honoured), when it says.
    pub build_where: Option<BuildWhere>,
    /// `image` written next to `build`: build where the deploy runs, push the image to this
    /// registry name (its tag, if any, is the start of the pushed tag), and the server pulls it.
    pub push_to: Option<String>,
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

/// How one service's image gets to the server for this deploy (ADR 0033). Decided by the keys
/// written (`image`, `build`, or both) and `--build`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildMode {
    /// `image` only: the server pulls it from the registry.
    Pull,
    /// `build` only: upload the folder; the server builds it. The default for `build`.
    Server,
    /// `build` only, with `--build local`: build here, upload the image. No registry.
    LocalUpload,
    /// `build` and `image`: build here, push to the `image` registry name, the server pulls.
    LocalPush,
}

impl BuildMode {
    /// The mode of a service with this build plan (None: `image` only), given `--build` (or
    /// CRABPLOY_BUILD). `--build server` cannot apply to a service with both keys: the
    /// registry name says the image is pushed from where the deploy runs.
    pub fn of(build: Option<&BuildPlan>, cli: Option<BuildWhere>) -> Result<BuildMode, String> {
        let Some(b) = build else {
            return Ok(BuildMode::Pull);
        };
        if let Some(to) = &b.push_to {
            if cli == Some(BuildWhere::Server)
                || (cli.is_none() && b.build_where == Some(BuildWhere::Server))
            {
                return Err(format!(
                    "this service has both `build` and `image = \"{to}\"`, which means: build where the deploy runs and push to {to}, so it cannot be built on the server. Drop `--build server` (or CRABPLOY_BUILD=server), or remove `image` to build on the server."
                ));
            }
            return Ok(BuildMode::LocalPush);
        }
        Ok(match BuildWhere::resolve(cli, b.build_where) {
            BuildWhere::Server => BuildMode::Server,
            BuildWhere::Local => BuildMode::LocalUpload,
        })
    }

    /// The name in `--json` output (`build_mode`).
    pub fn as_str(self) -> &'static str {
        match self {
            BuildMode::Pull => "pull",
            BuildMode::Server => "server",
            BuildMode::LocalUpload => "local-upload",
            BuildMode::LocalPush => "local-push-registry",
        }
    }

    /// The steps of a deploy in this mode, by the names of their progress events.
    pub fn steps(self) -> &'static [&'static str] {
        match self {
            BuildMode::Pull => &["pull", "start", "health", "swap"],
            BuildMode::Server => &["upload", "build", "start", "health", "swap"],
            BuildMode::LocalUpload => &["build", "upload", "load", "start", "health", "swap"],
            BuildMode::LocalPush => &["build", "push", "pull", "start", "health", "swap"],
        }
    }

    /// The one line every deploy prints first for a service. `image_ref`: what is pulled, or
    /// pushed then pulled (unused for the two upload modes).
    pub fn line(self, image_ref: &str) -> String {
        match self {
            BuildMode::Pull => format!("▸ Image: pull {image_ref} from the registry"),
            BuildMode::Server => {
                "▸ Build: on the server (uploading your folder, the server builds it)".into()
            }
            BuildMode::LocalUpload => {
                "▸ Build: on this machine → upload to the server (no registry)".into()
            }
            BuildMode::LocalPush => {
                format!("▸ Build: on this machine → push to {image_ref} → the server pulls it")
            }
        }
    }
}

/// `name:tag` or `name@sha256:...`, from the two halves `split_image_tag` gives.
pub fn image_ref(image: &str, tag: &str) -> String {
    if tag.starts_with('@') {
        format!("{image}{tag}")
    } else {
        format!("{image}:{tag}")
    }
}

/// Where a `build` + `image` service is pushed: the `image` name, and its tag (if written)
/// followed by `-<id>`, else the id alone. `id` is the git commit or a time stamp.
pub fn push_ref(push_to: &str, id: &str) -> (String, String) {
    let (name, base) = split_image_tag(push_to);
    let mut tag = if base.is_empty() {
        id.to_owned()
    } else {
        format!("{base}-{id}")
    };
    tag.truncate(128);
    (name, tag)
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
                    "{} not found. `crabploy init` writes one. By hand it needs at least: name, image or build (and domain for a public app).",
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
                    forward: self.forward.clone(),
                    env_names_from: self.env_names_from.clone(),
                    command: self.command.clone(),
                    entrypoint: self.entrypoint.clone(),
                    user: self.user.clone(),
                    health_timeout: self.health_timeout,
                    volumes: self.volumes.clone(),
                    strategy: self.strategy,
                    publish: self.publish.clone(),
                    ports: self.ports.clone(),
                    network: self.network,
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

    /// The deprecated keys this file uses, each with the exact new spelling (ADR 0033). They all
    /// still work; `crabploy deploy` and `crabploy config check` print these as warnings.
    pub fn deprecations(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(s) = &self.server {
            out.push(format!(
                "`server = \"{s}\"` is deprecated: the server is chosen by whoever deploys. Use `crabploy use {s}`, `--profile {s}` or CRABPLOY_SERVER instead, and remove the line."
            ));
        }
        let shorthand = self.image.is_some() || self.build.is_some();
        if shorthand {
            let sf = ServiceFile {
                image: self.image.clone().unwrap_or_default(),
                build: self.build.clone(),
                dockerfile: self.dockerfile.clone(),
                build_args: self.build_args.clone(),
                build_where: self.build_where.clone(),
                env: self.env.clone(),
                forward: self.forward.clone(),
                env_names_from: self.env_names_from.clone(),
                ports: self.ports.clone(),
                ..service_defaults()
            };
            service_deprecations("", &sf, &mut out);
        }
        for (k, sf) in &self.services {
            service_deprecations(&format!("[services.{k}] "), sf, &mut out);
        }
        out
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
        self.plan_with(base, lookup, &SharedEnv::default())
    }

    /// `plan`, with the names every service gets from the `.env` files and the `.env.schema`
    /// next to crabploy.toml (ADR 0033). In a multi-service app a database or other
    /// infrastructure image does not get them: only what its own `env` gives it.
    pub fn plan_with(
        &self,
        base: &Path,
        lookup: &dyn Fn(&str) -> Option<String>,
        shared: &SharedEnv,
    ) -> Result<Plan, String> {
        let written = self.services_as_written()?;
        let grouped = self.image.is_none() && self.build.is_none();
        let declared = self.declared_names(base);
        let mut missing = Vec::new();
        let mut planned: Vec<(String, Vec<String>, PlannedService)> = Vec::new();
        for (key, sf) in &written {
            let (shared_names, required): (&[String], &[String]) =
                if grouped && is_infrastructure(sf) {
                    (&[], &[])
                } else {
                    (&shared.names, &shared.required)
                };
            let svc = plan_service(
                &self.name,
                &self.id,
                grouped,
                key,
                sf,
                base,
                lookup,
                &declared,
                shared_names,
                required,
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
            svc.spec.network = None;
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

/// Names that every service of the app gets (from the `.env` files and the `.env.schema`), with
/// where they came from, for `--dry-run`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SharedEnv {
    pub names: Vec<String>,
    /// Of those, the ones the `.env.schema` marks as required with no value of its own
    /// ([`schema_required`]). Sent as names with each deploy (`AppSpec::required_env`).
    pub required: Vec<String>,
}

/// Images of databases, caches and queues: in a multi-service app they only get the variables
/// their own `env` gives them, so the app's secrets do not reach them (ADR 0033).
const INFRASTRUCTURE_IMAGES: [&str; 20] = [
    "postgres",
    "postgis",
    "timescaledb",
    "pgvector",
    "mysql",
    "mariadb",
    "redis",
    "redis-stack",
    "valkey",
    "keydb",
    "dragonfly",
    "memcached",
    "mongo",
    "clickhouse",
    "clickhouse-server",
    "rabbitmq",
    "nats",
    "elasticsearch",
    "opensearch",
    "etcd",
];

/// `kind = "database"`, or an image from [`INFRASTRUCTURE_IMAGES`] (any registry, any tag).
pub fn is_infrastructure(sf: &ServiceFile) -> bool {
    if sf.kind.as_deref() == Some("database") {
        return true;
    }
    let name = sf.image.split(['@']).next().unwrap_or("");
    let last = name.rsplit('/').next().unwrap_or("");
    let repo = last.split(':').next().unwrap_or("");
    INFRASTRUCTURE_IMAGES.contains(&repo)
}

fn service_defaults() -> ServiceFile {
    toml::from_str("").expect("an empty service is valid")
}

fn toml_list(items: &[String]) -> String {
    let quoted: Vec<String> = items.iter().map(|i| format!("\"{i}\"")).collect();
    format!("[{}]", quoted.join(", "))
}

fn service_deprecations(at: &str, sf: &ServiceFile, out: &mut Vec<String>) {
    if !sf.ports.is_empty() {
        out.push(format!(
            "{at}`ports` is renamed `publish` (so it is not confused with `port`): write `publish = {}`.",
            toml_list(&sf.ports)
        ));
    }
    if let EnvField::Names(n) = &sf.env {
        if !n.is_empty() {
            out.push(format!(
                "{at}`env = {}` (a list of names) is deprecated: write `forward = {}`. Names in a .env file or a .env.schema need no listing at all.",
                toml_list(n),
                toml_list(n)
            ));
        }
    }
    if let Some(f) = &sf.env_names_from {
        out.push(format!(
            "{at}`env_names_from = \"{f}\"` is deprecated: a .env.schema next to crabploy.toml is read by itself (its keys are sent). Remove the line{}.",
            if f.trim_start_matches("./") == ".env.schema" { "" } else { " and move the schema next to crabploy.toml" }
        ));
    }
    if let Some(w) = &sf.build_where {
        out.push(format!(
            "{at}`build_where = \"{w}\"` is deprecated: where it builds is chosen when you deploy: `crabploy deploy --build {w}` or CRABPLOY_BUILD={w}. Remove the line."
        ));
    }
    if sf.dockerfile.is_some() || !sf.build_args.is_empty() {
        let ctx = match &sf.build {
            Some(BuildField::Path(p)) => p.clone(),
            _ => ".".into(),
        };
        let simple =
            sf.build_args.is_empty() && sf.dockerfile.as_deref().is_some_and(|d| !d.contains('/'));
        let suggestion = if simple {
            let d = sf.dockerfile.clone().unwrap_or_default();
            if ctx == "." {
                format!("`build = \"{d}\"`")
            } else {
                format!("`build = \"{}/{d}\"`", ctx.trim_end_matches('/'))
            }
        } else {
            let mut t = format!("a [build] table: context = \"{ctx}\"");
            if let Some(d) = &sf.dockerfile {
                t.push_str(&format!(", dockerfile = \"{d}\""));
            }
            if !sf.build_args.is_empty() {
                let a: Vec<String> = sf
                    .build_args
                    .iter()
                    .map(|(k, v)| format!("{k} = \"{v}\""))
                    .collect();
                t.push_str(&format!(", args = {{ {} }}", a.join(", ")));
            }
            t
        };
        out.push(format!(
            "{at}`dockerfile` and `build_args` next to `build` are deprecated: write {suggestion}."
        ));
    }
}

/// A Dockerfile's file name: `Dockerfile`, `Dockerfile.prod`, `web.Dockerfile`, `x.dockerfile`.
fn looks_like_dockerfile(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n == "dockerfile" || n.starts_with("dockerfile.") || n.ends_with(".dockerfile")
}

/// (context folder, Dockerfile inside it, build arguments) of a service's `build`, with the
/// deprecated flat `dockerfile` and `build_args` keys folded in.
fn build_parts(
    b: &BuildField,
    sf: &ServiceFile,
    base: &Path,
    ex: &mut dyn FnMut(&str) -> Result<String, String>,
) -> Result<(String, String, BTreeMap<String, String>), String> {
    let mut args = sf.build_args.clone();
    match b {
        BuildField::Path(p) => {
            let p = ex(p)?;
            if let Some(d) = &sf.dockerfile {
                return Ok((p, ex(d)?, args));
            }
            let full = base.join(&p);
            let path = Path::new(&p);
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let is_file = full.is_file() || (!full.is_dir() && looks_like_dockerfile(&file_name));
            if is_file {
                let parent = path
                    .parent()
                    .map(|q| q.to_string_lossy().into_owned())
                    .filter(|q| !q.is_empty())
                    .unwrap_or_else(|| ".".into());
                Ok((parent, file_name, args))
            } else {
                Ok((p, "Dockerfile".into(), args))
            }
        }
        BuildField::Table(t) => {
            if sf.dockerfile.is_some() || !sf.build_args.is_empty() {
                return Err("with a [build] table, put `dockerfile` and `args` inside it".into());
            }
            for (k, v) in &t.args {
                args.insert(k.clone(), v.clone());
            }
            let context = ex(t.context.as_deref().unwrap_or("."))?;
            let dockerfile = ex(t.dockerfile.as_deref().unwrap_or("Dockerfile"))?;
            Ok((context, dockerfile, args))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn plan_service(
    app: &str,
    app_id: &str,
    grouped: bool,
    key: &str,
    sf: &ServiceFile,
    base: &Path,
    lookup: &dyn Fn(&str) -> Option<String>,
    declared: &[String],
    shared_names: &[String],
    required: &[String],
    missing: &mut Vec<String>,
) -> Result<PlannedService, String> {
    let mut miss = Vec::new();
    let mut ex = |t: &str| interpolate(t, lookup, &mut miss);
    // `image` alone pulls; `build` builds; both: build where the deploy runs and push to `image`.
    let (image, tag, build_spec, build_plan) = match &sf.build {
        Some(b) => {
            let (context, dockerfile, raw_args) = build_parts(b, sf, base, &mut ex)?;
            crabploy_types::validate_dockerfile_path(&dockerfile)?;
            let build_where = sf
                .build_where
                .as_deref()
                .map(BuildWhere::parse)
                .transpose()?;
            let mut args = BTreeMap::new();
            for (k, v) in &raw_args {
                crabploy_types::validate_build_arg_name(k)?;
                args.insert(k.clone(), ex(v)?);
            }
            let push_to = match sf.image.trim() {
                "" => None,
                img => {
                    let img = ex(img)?;
                    if img.contains('@') {
                        return Err(format!(
                            "`image = \"{img}\"` next to `build` is where the image is pushed: write a name and maybe a tag (ghcr.io/you/app or ghcr.io/you/app:main), not a digest"
                        ));
                    }
                    Some(img)
                }
            };
            (
                String::new(),
                String::new(),
                Some(crabploy_types::BuildSpec {
                    dockerfile: dockerfile.clone(),
                }),
                Some(BuildPlan {
                    context: base.join(context),
                    dockerfile,
                    args,
                    build_where,
                    push_to,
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
    let user = match sf.user.as_deref() {
        Some(u) => Some(ex(u)?),
        None => None,
    };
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
    let ports: Vec<String> = sf
        .publish
        .iter()
        .chain(sf.ports.iter())
        .map(|p| ex(p))
        .collect::<Result<_, _>>()?;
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
    let (values, req, optional, named_unset) = collect_env(sf, shared_names, base, lookup)?;
    merge_missing(&mut miss, req);
    merge_missing(missing, miss);

    // A service that opens ports and has no web address has no page to ask for `/up`: check the
    // first TCP port instead, or just that it stays up when it only speaks UDP.
    let mut health = sf.health.clone();
    if (!ports.is_empty() || sf.network.is_some())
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
        id: app_id.to_owned(),
        image,
        domain,
        port: sf.port,
        health,
        protected: sf.protected.unwrap_or(kind == "database"),
        command,
        entrypoint,
        user,
        health_timeout: sf.health_timeout,
        strategy: sf.strategy.unwrap_or(
            if volumes.is_empty() && ports.is_empty() && sf.network.is_none() {
                Strategy::BlueGreen
            } else {
                Strategy::Recreate
            },
        ),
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
        network: sf.network,
        build: build_spec,
        required_env: required.to_vec(),
        wanted_host: String::new(),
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
        env_sources: env_sources(sf, shared_names),
    })
}

fn env_sources(sf: &ServiceFile, shared_names: &[String]) -> Vec<String> {
    let mut s = Vec::new();
    if !shared_names.is_empty() {
        s.push("files".to_owned());
    }
    if let Some(p) = &sf.env_names_from {
        s.push(format!("env_names_from {p}"));
    }
    if !sf.forward.is_empty() || matches!(&sf.env, EnvField::Names(n) if !n.is_empty()) {
        s.push("forward".to_owned());
    }
    if matches!(&sf.env, EnvField::Values(m) if !m.is_empty()) {
        s.push("env table".to_owned());
    }
    s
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

/// What a `.env.schema` item's value gives the server: nothing, a plain value, or one that only
/// `varlock run` can produce on the deploying machine (a function such as `exec(...)` or `op(...)`,
/// or a `$NAME` / `${NAME}` / `$(cmd)` expansion).
#[derive(Clone, Copy, PartialEq, Eq)]
enum SchemaValue {
    Empty,
    Plain,
    Resolved,
}

struct SchemaItem {
    name: String,
    /// The `# @...` comment lines directly above the item plus the comment after its value.
    decorators: String,
    value: SchemaValue,
}

/// A `.env.schema` read the way varlock reads it (checked against varlock's own loader:
/// crates/crabploy-appfile/tests/env_spec.rs): decorator comments attach to the item right below
/// them (a blank line or a `# ---` / `# ===` divider ends them), the ones before the first item are
/// the header, a `"`, `"""` or ``` value may run over several lines, and lines that are not
/// `NAME=...` are skipped. Returns (header decorators, items in file order).
fn read_schema(text: &str) -> (String, Vec<SchemaItem>) {
    let lines: Vec<&str> = text.lines().collect();
    let mut header = String::new();
    let mut block = String::new();
    let mut items = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim();
        i += 1;
        let divider = line.starts_with('#')
            && matches!(line[1..].trim_start().get(..3), Some("---") | Some("==="));
        if line.is_empty() || divider {
            if items.is_empty() {
                header.push_str(&block);
            }
            block.clear();
            continue;
        }
        if let Some(c) = line.strip_prefix('#') {
            if c.trim_start().starts_with('@') {
                block.push_str(c.split(" #").next().unwrap_or(""));
                block.push(' ');
            }
            continue;
        }
        let line = line
            .strip_prefix("export ")
            .map(str::trim_start)
            .unwrap_or(line);
        let Some((name, rest)) = line.split_once('=') else {
            block.clear();
            continue;
        };
        let name = name.trim();
        let valid = name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            block.clear();
            continue;
        }
        let (value, inline) = read_schema_value(rest.trim_start(), &lines, &mut i);
        let mut decorators = std::mem::take(&mut block);
        decorators.push_str(&inline);
        items.push(SchemaItem {
            name: name.to_owned(),
            decorators,
            value,
        });
    }
    (header, items)
}

/// An item's value (the text after `=`), reading on into the next lines for a multi-line one.
/// Returns what the value gives and the comment after it.
fn read_schema_value(rest: &str, lines: &[&str], i: &mut usize) -> (SchemaValue, String) {
    let comment = |tail: &str| tail.trim_start().strip_prefix('#').unwrap_or("").to_owned();
    let kind = |content: &str, expands: bool| {
        if content.is_empty() {
            SchemaValue::Empty
        } else if expands && has_expansion(content) {
            SchemaValue::Resolved
        } else {
            SchemaValue::Plain
        }
    };
    for triple in ["\"\"\"", "```"] {
        if let Some(after) = rest.strip_prefix(triple) {
            if let Some(end) = after.find(triple) {
                return (kind(&after[..end], true), comment(&after[end + 3..]));
            }
            let mut content = after.to_owned();
            while *i < lines.len() {
                let l = lines[*i];
                *i += 1;
                if let Some(end) = l.find(triple) {
                    content.push_str(&l[..end]);
                    return (kind(&content, true), comment(&l[end + 3..]));
                }
                content.push_str(l);
            }
            return (kind(&content, true), String::new());
        }
    }
    if let Some(q) = rest
        .chars()
        .next()
        .filter(|c| matches!(c, '"' | '\'' | '`'))
    {
        let expands = q != '\'';
        let after = &rest[1..];
        if let Some(end) = closing_quote(after, q) {
            return (kind(&after[..end], expands), comment(&after[end + 1..]));
        }
        if q == '"' {
            let mut content = after.to_owned();
            while *i < lines.len() {
                let l = lines[*i];
                *i += 1;
                if let Some(end) = closing_quote(l, q) {
                    content.push_str(&l[..end]);
                    return (kind(&content, true), comment(&l[end + 1..]));
                }
                content.push_str(l);
            }
            return (kind(&content, true), String::new());
        }
        return (kind(after, expands), String::new());
    }
    let (value, inline) = match rest.strip_prefix('#') {
        Some(c) => ("", c.to_owned()), // `NAME= # @optional`: no value, only a comment
        None => match rest.find(" #") {
            Some(at) => (rest[..at].trim(), rest[at + 2..].to_owned()),
            None => (rest.trim(), String::new()),
        },
    };
    let is_function = value.ends_with(')')
        && value.split_once('(').is_some_and(|(f, _)| {
            f.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && f.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
    if is_function {
        return (SchemaValue::Resolved, inline);
    }
    (kind(value, true), inline)
}

/// Where the unescaped closing `q` is in `s`.
fn closing_quote(s: &str, q: char) -> Option<usize> {
    let mut escaped = false;
    for (at, c) in s.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            c if c == q => return Some(at),
            _ => {}
        }
    }
    None
}

/// `$NAME`, `${...}` or `$(...)` not escaped with a backslash: varlock fills it in.
fn has_expansion(s: &str) -> bool {
    let b = s.as_bytes();
    let mut k = 0;
    while k < b.len() {
        match b[k] {
            b'\\' => k += 1,
            b'$' if b.get(k + 1).is_some_and(|&c| {
                c == b'{' || c == b'(' || c == b'_' || c.is_ascii_alphabetic()
            }) =>
            {
                return true;
            }
            _ => {}
        }
        k += 1;
    }
    false
}

fn is_internal(item: &SchemaItem) -> bool {
    decorator(&item.decorators, "internal").is_some_and(|v| v.as_deref() != Some("false"))
}

/// The names in a dotenv-style schema file (varlock's `.env.schema`), in order, once each.
pub fn names_from_schema(text: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for item in read_schema(text).1 {
        if !names.contains(&item.name) {
            names.push(item.name);
        }
    }
    names
}

/// The keys a varlock `.env.schema` defines, in order, without the `@internal` ones (varlock
/// keeps those to itself: they are only used to fetch other values).
pub fn schema_keys(text: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for item in read_schema(text).1 {
        if !is_internal(&item) && !keys.contains(&item.name) {
            keys.push(item.name);
        }
    }
    keys
}

/// The keys a varlock `.env.schema` marks as required that it gives no value the server could
/// see: an empty value, or one only `varlock run` produces (a function such as `op(...)`, or a
/// `${NAME}` expansion). A key with a plain default (`PORT=3000`) has a value. Required follows
/// varlock: the header's `@defaultRequired` (`true` when absent, `false`, or `infer`: required
/// when the schema gives a value), then the item's own `@required` / `@optional`. A conditional
/// one (`@required=forEnv(prod)`) cannot be decided here and is left out, as are `@internal` keys.
pub fn schema_required(text: &str) -> Vec<String> {
    let (header, items) = read_schema(text);
    let default = decorator(&header, "defaultRequired").flatten();
    let mut out: Vec<String> = Vec::new();
    for item in items {
        if is_internal(&item) {
            continue;
        }
        let required = match last_decorator(&item.decorators, &["required", "optional"]) {
            Some((word, v)) => {
                let yes = match v.as_deref() {
                    None | Some("true") => true,
                    Some("false") => false,
                    Some(_) => continue, // decided by varlock at run time
                };
                (word == "required") == yes
            }
            None => match default.as_deref() {
                Some("false") => false,
                Some("infer") => item.value != SchemaValue::Empty,
                _ => true,
            },
        };
        if required && item.value != SchemaValue::Plain && !out.contains(&item.name) {
            out.push(item.name);
        }
    }
    out
}

/// `@name` or `@name=value` in decorator text: `Some(None)` for the bare word, `Some(Some(v))`
/// with a value (a call such as `forEnv(a, b)` is kept whole), `None` when it is not there.
fn decorator(text: &str, name: &str) -> Option<Option<String>> {
    last_decorator(text, &[name]).map(|(_, v)| v)
}

fn last_decorator(text: &str, names: &[&str]) -> Option<(String, Option<String>)> {
    let mut found = None;
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'@' {
            i += 1;
            continue;
        }
        let start = i + 1;
        let mut j = start;
        while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
            j += 1;
        }
        let word = &text[start..j];
        let mut value = None;
        if j < b.len() && b[j] == b'=' {
            let vstart = j + 1;
            let mut k = vstart;
            let mut depth = 0i32;
            while k < b.len() {
                match b[k] {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    c if c.is_ascii_whitespace() && depth <= 0 => break,
                    _ => {}
                }
                k += 1;
            }
            value = Some(text[vstart..k].to_owned());
            j = k;
        }
        if names.contains(&word) {
            found = Some((word.to_owned(), value));
        }
        i = j.max(i + 1);
    }
    found
}

/// Pick the values to send (ADR 0033), weakest first: the `shared` names (every key of the
/// `.env` files and of the `.env.schema`), the names in `forward` (and the old `env = [...]`
/// list), then the `env` table written in the file. `lookup` gives the value of a name (the
/// process environment, then the `.env` files), injected so tests do not touch the environment.
///
/// Returns (values, names that must be set but are not, shared names that are not set: skipped,
/// forwarded names with no value here: the server may hold them).
#[allow(clippy::type_complexity)]
pub fn collect_env(
    sf: &ServiceFile,
    shared: &[String],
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
    let mut named_unset = Vec::new();
    let mut missing_required = Vec::new();
    let mut missing_optional = Vec::new();
    // the shared names, and the old `env_names_from` file: sent when set, skipped when not
    let mut optional: Vec<String> = shared.to_vec();
    if let Some(rel) = &sf.env_names_from {
        let path = base_dir.join(rel);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read env_names_from {}: {e}", path.display()))?;
        optional.extend(names_from_schema(&text));
    }
    for name in optional {
        if values.contains_key(&name) || missing_optional.contains(&name) {
            continue;
        }
        match lookup(&name) {
            Some(v) => {
                values.insert(name, v);
            }
            None => missing_optional.push(name),
        }
    }
    // forwarded names: they must have a value (here, or as a server env)
    let listed: Vec<String> = match &sf.env {
        EnvField::Names(n) => n.clone(),
        EnvField::Values(_) => Vec::new(),
    };
    for name in sf.forward.iter().chain(listed.iter()) {
        missing_optional.retain(|n| n != name);
        match lookup(name) {
            Some(v) => {
                values.insert(name.clone(), v);
            }
            None => {
                if !missing_required.contains(name) {
                    missing_required.push(name.clone());
                    named_unset.push(name.clone());
                }
            }
        }
    }
    // the table: values written in the file
    if let EnvField::Values(map) = &sf.env {
        for (name, raw) in map {
            missing_optional.retain(|n| n != name);
            let v = interpolate(raw, lookup, &mut missing_required)
                .map_err(|e| format!("env {name}: {e}"))?;
            values.insert(name.clone(), v);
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
    fn user_is_passed_through_with_variables_expanded() {
        let lk = lookup_from(&[("APP_UID", "1000")]);
        let p = plan_of("name = \"a\"\nimage = \"x\"\nuser = \"${APP_UID}:0\"", &lk).unwrap();
        assert_eq!(p.services[0].spec.user.as_deref(), Some("1000:0"));
        let p = plan_of("name = \"a\"\nimage = \"x\"", &|_| None).unwrap();
        assert_eq!(
            p.services[0].spec.user, None,
            "unset means the image's own user"
        );
    }

    #[test]
    fn health_timeout_reaches_the_service() {
        let p = plan_of("name = \"a\"\nimage = \"x\"\nhealth_timeout = 300", &|_| {
            None
        })
        .unwrap();
        assert_eq!(p.services[0].spec.health_timeout, Some(300));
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
    fn defaults_nest_only_so_deep() {
        let nested = |n: usize| format!("{}x{}", "${A:-".repeat(n), "}".repeat(n));
        let none = |_: &str| None;
        assert_eq!(interpolate(&nested(10), &none, &mut vec![]).unwrap(), "x");
        assert!(interpolate(&nested(100), &none, &mut vec![])
            .unwrap_err()
            .contains("nested"));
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
    fn a_long_name_with_other_letters_is_refused_not_cut_apart() {
        let text = format!(
            "name = \"{}\"\n[services.web]\nimage = \"x\"\n",
            "\u{e9}".repeat(60)
        );
        assert!(plan_of(&text, &|_| None).is_err());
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
    fn schema_lines_that_are_not_items_are_skipped() {
        // varlock refuses such a file; the old `env_names_from` file may still have them
        let schema = "\
not a name=1
9STARTS_WITH_DIGIT=1
DUP=1
DUP=2
no_equals_here
OK=1
";
        assert_eq!(names_from_schema(schema), ["DUP", "OK"]);
    }

    #[test]
    fn env_collection_sends_file_names_and_forwarded_names_and_nothing_else() {
        // (`shared` stands for the keys of the .env files, or of the .env.schema)
        let f = parse(
            "name = \"a\"\nimage = \"i\"\ndomain = \"a.b\"\nforward = [\"EXPLICIT\", \"REQUIRED_UNSET\"]\n[env]\nWRITTEN = \"v-${FROM_FILE}\"\nFROM_FILE = \"the table wins\"",
        )
        .unwrap();
        let shared = SharedEnv {
            names: vec![
                "FROM_FILE".into(),
                "OPTIONAL_UNSET".into(),
                "EXPLICIT".into(),
            ],
            ..Default::default()
        };
        let process_env: BTreeMap<&str, &str> = [
            ("FROM_FILE", "1"),
            ("EXPLICIT", "2"),
            ("PATH", "/bin"),
            ("HOME", "/home/x"),
        ]
        .into();
        let p = f
            .plan_with(
                Path::new("."),
                &|n| process_env.get(n).map(|v| v.to_string()),
                &shared,
            )
            .unwrap();
        let s = &p.services[0];
        assert_eq!(
            s.env.keys().collect::<Vec<_>>(),
            ["EXPLICIT", "FROM_FILE", "WRITTEN"],
            "PATH and HOME must not leak"
        );
        assert_eq!(s.env["FROM_FILE"], "the table wins");
        assert_eq!(s.env["WRITTEN"], "v-1");
        assert_eq!(
            p.missing,
            ["REQUIRED_UNSET"],
            "a forwarded name must be set"
        );
        assert_eq!(
            s.env_not_set,
            ["OPTIONAL_UNSET"],
            "a file name may be unset"
        );
    }

    #[test]
    fn database_and_infrastructure_services_get_only_their_own_env() {
        let f = parse(
            r#"
name = "shop"
[services.web]
image = "ghcr.io/x/web"
[services.db]
image = "postgres:17"
env = { POSTGRES_PASSWORD = "${DB_PASSWORD}" }
[services.cache]
image = "docker.io/library/redis:7-alpine"
[services.analytics]
image = "ghcr.io/x/olap"
kind = "database"
"#,
        )
        .unwrap();
        let shared = SharedEnv {
            names: vec!["DB_PASSWORD".into(), "STRIPE_KEY".into()],
            ..Default::default()
        };
        let p = f
            .plan_with(
                Path::new("."),
                &lookup_from(&[("DB_PASSWORD", "pw"), ("STRIPE_KEY", "sk")]),
                &shared,
            )
            .unwrap();
        let env = |k: &str| {
            p.services
                .iter()
                .find(|s| s.key == k)
                .unwrap()
                .env
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(env("web"), ["DB_PASSWORD", "STRIPE_KEY"]);
        assert_eq!(
            env("db"),
            ["POSTGRES_PASSWORD"],
            "the app's keys stay out of postgres"
        );
        assert!(env("cache").is_empty());
        assert!(env("analytics").is_empty(), "kind = database counts too");
    }

    #[test]
    fn required_names_go_with_the_app_services_not_the_database() {
        let f = parse(
            "name = \"shop\"\n[services.web]\nimage = \"ghcr.io/x/web\"\n[services.db]\nimage = \"postgres:17\"\n",
        )
        .unwrap();
        let shared = SharedEnv {
            names: vec!["STRIPE_KEY".into()],
            required: vec!["STRIPE_KEY".into()],
        };
        let p = f.plan_with(Path::new("."), &|_| None, &shared).unwrap();
        let req = |k: &str| {
            p.services
                .iter()
                .find(|s| s.key == k)
                .unwrap()
                .spec
                .required_env
                .clone()
        };
        assert_eq!(req("web"), ["STRIPE_KEY"]);
        assert!(req("db").is_empty());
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
            "name = \"noray\"\nimage = \"ghcr.io/x/noray-go\"\nport = 8890\npublish = [\"8890\", \"8809/udp\", \"49152-51200/udp\"]",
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
    fn host_network_is_one_more_line_and_a_preview_runs_without_it() {
        let file = "name = \"a\"\nimage = \"i\"\nport = 8890\nnetwork = \"host\"";
        let s = plan_of(file, &|_| None).unwrap().services[0].spec.clone();
        assert_eq!(s.network, Some(crabploy_types::Network::Host));
        assert_eq!(s.strategy, Strategy::Recreate);
        assert_eq!(s.health, "tcp");
        let pv = preview_plan(file, "pr-3", 60).unwrap();
        assert_eq!(pv.services[0].spec.network, None);
        assert!(plan_of(&file.replace("host", "bridge"), &|_| None).is_err());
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
    fn build_takes_a_folder_a_dockerfile_path_or_a_table() {
        let dir = tmpdir("build-forms");
        std::fs::write(dir.join("Containerfile"), "FROM scratch\n").unwrap();
        // (what is written, the context relative to the file, the Dockerfile in it)
        for (written, context, dockerfile) in [
            ("build = \".\"", ".", "Dockerfile"),
            ("build = \"web\"", "web", "Dockerfile"),
            ("build = \"Dockerfile.prod\"", ".", "Dockerfile.prod"),
            (
                "build = \"docker/web.Dockerfile\"",
                "docker",
                "web.Dockerfile",
            ),
            ("build = \"Containerfile\"", ".", "Containerfile"),
            (
                "[build]\ncontext = \"web\"\ndockerfile = \"docker/prod\"",
                "web",
                "docker/prod",
            ),
            (
                "[build]\ndockerfile = \"Dockerfile.prod\"",
                ".",
                "Dockerfile.prod",
            ),
        ] {
            let p = parse(&format!("name = \"a\"\nport = 80\n{written}"))
                .unwrap()
                .plan(&dir, &|_| None)
                .unwrap_or_else(|e| panic!("{written}: {e}"));
            let b = p.services[0].build.as_ref().unwrap();
            assert_eq!(b.context, dir.join(context), "{written}");
            assert_eq!(b.dockerfile, dockerfile, "{written}");
        }
        let e = plan_of(
            "name = \"a\"\ndockerfile = \"x\"\n[build]\ncontext = \".\"",
            &|_| None,
        )
        .err()
        .unwrap();
        assert!(
            e.contains("[build]"),
            "the table and the old keys together: {e}"
        );
    }

    #[test]
    fn image_next_to_build_is_where_the_image_is_pushed() {
        let p = plan_of(
            "name = \"a\"\nport = 80\nbuild = \".\"\nimage = \"ghcr.io/x/a:${BRANCH}\"",
            &lookup_from(&[("BRANCH", "main")]),
        )
        .unwrap();
        let b = p.services[0].build.as_ref().unwrap();
        assert_eq!(b.push_to.as_deref(), Some("ghcr.io/x/a:main"));
        let e = plan_of(
            "name = \"a\"\nbuild = \".\"\nimage = \"ghcr.io/x/a@sha256:abc\"",
            &|_| None,
        )
        .err()
        .unwrap();
        assert!(e.contains("not a digest"), "{e}");
        let e = plan_of("name = \"a\"\ndockerfile = \"x\"\nimage = \"i\"", &|_| None)
            .err()
            .unwrap();
        assert!(e.contains("only go with `build`"), "{e}");
        let e = plan_of("name = \"a\"\nport = 80", &|_| None).err().unwrap();
        assert!(e.contains("nothing to deploy"), "{e}");
    }

    #[test]
    fn the_keys_and_the_build_flag_decide_how_the_image_reaches_the_server() {
        use BuildWhere::{Local, Server};
        let plan = |push: Option<&str>, file: Option<BuildWhere>| BuildPlan {
            context: ".".into(),
            dockerfile: "Dockerfile".into(),
            args: BTreeMap::new(),
            build_where: file,
            push_to: push.map(str::to_owned),
        };
        let to = Some("ghcr.io/x/a");
        // (build plan, --build, mode)
        type Case = (Option<BuildPlan>, Option<BuildWhere>, Result<BuildMode, ()>);
        let cases: [Case; 9] = [
            (None, None, Ok(BuildMode::Pull)),
            (None, Some(Local), Ok(BuildMode::Pull)),
            (Some(plan(None, None)), None, Ok(BuildMode::Server)),
            (
                Some(plan(None, None)),
                Some(Local),
                Ok(BuildMode::LocalUpload),
            ),
            (
                Some(plan(None, Some(Local))),
                Some(Server),
                Ok(BuildMode::Server),
            ),
            (Some(plan(to, None)), None, Ok(BuildMode::LocalPush)),
            (Some(plan(to, None)), Some(Local), Ok(BuildMode::LocalPush)),
            (Some(plan(to, None)), Some(Server), Err(())),
            (Some(plan(to, Some(Server))), None, Err(())),
        ];
        for (b, cli, want) in cases {
            let got = BuildMode::of(b.as_ref(), cli);
            assert_eq!(got.clone().map_err(|_| ()), want, "{b:?} {cli:?}");
            if let Err(m) = got {
                assert!(m.contains("cannot be built on the server"), "{m}");
            }
        }
    }

    #[test]
    fn each_mode_has_one_line_that_says_where_it_builds_and_how_it_ships() {
        let r = "ghcr.io/you/my-app:abc123";
        assert_eq!(
            BuildMode::Pull.line(r),
            "▸ Image: pull ghcr.io/you/my-app:abc123 from the registry"
        );
        assert_eq!(
            BuildMode::Server.line(""),
            "▸ Build: on the server (uploading your folder, the server builds it)"
        );
        assert_eq!(
            BuildMode::LocalUpload.line(""),
            "▸ Build: on this machine → upload to the server (no registry)"
        );
        assert_eq!(
            BuildMode::LocalPush.line(r),
            "▸ Build: on this machine → push to ghcr.io/you/my-app:abc123 → the server pulls it"
        );
        let names: Vec<&str> = [
            BuildMode::Server,
            BuildMode::LocalUpload,
            BuildMode::LocalPush,
            BuildMode::Pull,
        ]
        .iter()
        .map(|m| m.as_str())
        .collect();
        assert_eq!(
            names,
            ["server", "local-upload", "local-push-registry", "pull"]
        );
    }

    #[test]
    fn a_pushed_tag_is_the_written_tag_then_the_id() {
        assert_eq!(
            push_ref("ghcr.io/you/app:main", "abc1234"),
            ("ghcr.io/you/app".to_owned(), "main-abc1234".to_owned())
        );
        assert_eq!(
            push_ref("localhost:5000/app", "20261218T093000Z"),
            (
                "localhost:5000/app".to_owned(),
                "20261218T093000Z".to_owned()
            )
        );
    }

    #[test]
    fn deprecated_keys_still_work_and_each_names_its_replacement() {
        let dir = tmpdir("deprecated");
        std::fs::write(dir.join("names.schema"), "FROM_OLD_SCHEMA=\n").unwrap();
        let f = parse(
            r#"
name = "a"
server = "prod"
build = "web"
dockerfile = "Dockerfile.prod"
build_args = { MODE = "prod" }
build_where = "local"
port = 80
ports = ["7777:7777/udp"]
env = ["OLD_LIST"]
env_names_from = "names.schema"
"#,
        )
        .unwrap();
        let p = f
            .plan(
                &dir,
                &lookup_from(&[("OLD_LIST", "1"), ("FROM_OLD_SCHEMA", "2")]),
            )
            .unwrap();
        let s = &p.services[0];
        let b = s.build.as_ref().unwrap();
        assert_eq!(
            (b.context.clone(), b.dockerfile.as_str()),
            (dir.join("web"), "Dockerfile.prod")
        );
        assert_eq!(b.args["MODE"], "prod");
        assert_eq!(b.build_where, Some(BuildWhere::Local));
        assert_eq!(s.spec.ports, ["7777:7777/udp"]);
        assert_eq!(
            s.env.keys().collect::<Vec<_>>(),
            ["FROM_OLD_SCHEMA", "OLD_LIST"]
        );
        assert_eq!(f.server.as_deref(), Some("prod"));
        let w = f.deprecations().join("\n");
        for replacement in [
            "`crabploy use prod`",
            "`publish = [\"7777:7777/udp\"]`",
            "`forward = [\"OLD_LIST\"]`",
            "move the schema next to crabploy.toml",
            "`crabploy deploy --build local` or CRABPLOY_BUILD=local",
            "context = \"web\", dockerfile = \"Dockerfile.prod\", args = { MODE = \"prod\" }",
        ] {
            assert!(w.contains(replacement), "missing {replacement} in:\n{w}");
        }
        // the one-line form when there are no args; nothing for a clean file; per service
        let one =
            parse("name = \"a\"\nbuild = \"docker\"\ndockerfile = \"web.Dockerfile\"").unwrap();
        assert!(
            one.deprecations()[0].contains("`build = \"docker/web.Dockerfile\"`"),
            "{:?}",
            one.deprecations()
        );
        assert!(parse("name = \"a\"\nbuild = \".\"\npublish = [\"1\"]")
            .unwrap()
            .deprecations()
            .is_empty());
        let svc = parse("name = \"a\"\n[services.game]\nimage = \"i\"\nports = [\"1\"]").unwrap();
        assert!(
            svc.deprecations()[0].starts_with("[services.game] "),
            "{:?}",
            svc.deprecations()
        );
    }

    #[test]
    fn build_args_expand_variables_and_never_reach_the_stored_definition() {
        let p = plan_of(
            "name = \"a\"\n[build]\ncontext = \"web\"\ndockerfile = \"docker/Dockerfile.prod\"\nargs = { NPM_TOKEN = \"${NPM_TOKEN}\", MODE = \"${MODE:-prod}\" }",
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
            "name = \"a\"\n[build]\nargs = { NPM_TOKEN = \"${NPM_TOKEN}\" }",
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
            ("args = { PATH = \"x\" }", "not allowed"),
            ("args = { 1BAD = \"x\" }", "build argument"),
            ("args = { DOCKER_HOST = \"x\" }", "not allowed"),
        ] {
            let text = format!("name = \"a\"\n[build]\n{extra}");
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
