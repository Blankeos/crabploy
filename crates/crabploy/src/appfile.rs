//! `crabploy.toml`: the app definition that lives in the app's repo (spec 1.1), and the env
//! forwarding of `crabploy deploy` (spec 1.4).

use std::collections::BTreeMap;
use std::path::Path;

use crabploy_types::{AppSpec, Strategy};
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

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AppFile {
    pub name: String,
    pub image: String,
    /// Public hostname. Leave it out for an internal app (a database, a worker).
    #[serde(default)]
    pub domain: String,
    #[serde(default = "crabploy_types::default_port")]
    pub port: u16,
    #[serde(default = "crabploy_types::default_health")]
    pub health: String,
    /// Client context name to deploy to (default: the current context).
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
    /// Named volumes, `name:/path[:ro]`.
    #[serde(default)]
    pub volumes: Vec<String>,
    /// `bluegreen` (default) or `recreate`. Apps with volumes default to `recreate`.
    #[serde(default)]
    pub strategy: Option<Strategy>,
}

/// Expand `${VAR}` and `${VAR:-default}`; `$${X}` is a literal `${X}`. Names of variables that
/// are needed but not set (and have no default) are added to `missing`.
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
            let Some(end) = chars[i + 2..].iter().position(|c| *c == '}') else {
                return Err(format!("unterminated ${{ in {input:?}"));
            };
            let body: String = chars[i + 2..i + 2 + end].iter().collect();
            let (name, default) = match body.split_once(":-") {
                Some((n, d)) => (n, Some(d)),
                None => (body.as_str(), None),
            };
            let valid = !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !valid {
                return Err(format!("invalid variable name {name:?} in {input:?}"));
            }
            match lookup(name).filter(|v| !v.is_empty() || default.is_none()) {
                Some(v) => out.push_str(&v),
                None => match default {
                    Some(d) => out.push_str(d),
                    None => {
                        if !missing.contains(&name.to_string()) {
                            missing.push(name.to_owned());
                        }
                    }
                },
            }
            i += 2 + end + 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    Ok(out)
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
        // Shape only. Values may still contain ${VAR}, so the full check runs in `spec()`.
        toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The definition as written, with `${...}` left in place (used for validation of shape).
    pub fn raw_spec(&self) -> AppSpec {
        AppSpec {
            name: self.name.clone(),
            image: self.image.clone(),
            domain: self.domain.clone(),
            port: self.port,
            health: self.health.clone(),
            protected: self.protected,
            command: self.command.clone(),
            entrypoint: self.entrypoint.clone(),
            volumes: self.volumes.clone(),
            strategy: self.strategy.unwrap_or(if self.volumes.is_empty() {
                Strategy::BlueGreen
            } else {
                Strategy::Recreate
            }),
        }
    }

    /// The definition to send: `${VAR}` expanded in image, domain and command/entrypoint.
    /// Returns the names of variables that are needed but not set.
    pub fn spec(&self, lookup: &dyn Fn(&str) -> Option<String>) -> Result<AppSpec, SpecError> {
        let mut missing = Vec::new();
        let mut s = self.raw_spec();
        let mut ex = |t: &str| interpolate(t, lookup, &mut missing).map_err(SpecError::Syntax);
        s.image = ex(&s.image)?;
        s.domain = ex(&s.domain)?;
        for argv in [&mut s.command, &mut s.entrypoint].into_iter().flatten() {
            for a in argv.iter_mut() {
                *a = ex(a)?;
            }
        }
        if !missing.is_empty() {
            return Err(SpecError::Missing(missing));
        }
        s.validate().map_err(SpecError::Syntax)?;
        Ok(s)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum SpecError {
    Syntax(String),
    Missing(Vec<String>),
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

pub struct EnvCollected {
    pub values: BTreeMap<String, String>,
    /// Variables that must be set (listed by name, or referenced as `${VAR}` without a default)
    /// but are not: an error.
    pub missing_required: Vec<String>,
    /// Names that only the schema file listed and are not set: skipped with a note.
    pub missing_optional: Vec<String>,
}

/// Pick the values to send. With `env = ["A", "B"]` the values come from the environment
/// (unset is an error). With an `[env]` table the values are written in the file and may use
/// `${VAR}`. Names from `env_names_from` are added when set and skipped quietly when not.
/// `lookup` is the process environment, injected so tests do not touch it.
pub fn collect_env(
    file: &AppFile,
    base_dir: &Path,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<EnvCollected, String> {
    let mut out = EnvCollected {
        values: BTreeMap::new(),
        missing_required: vec![],
        missing_optional: vec![],
    };
    let mut explicit: Vec<String> = Vec::new();
    match &file.env {
        EnvField::Names(names) => {
            for name in names {
                explicit.push(name.clone());
                match lookup(name) {
                    Some(v) => {
                        out.values.insert(name.clone(), v);
                    }
                    None => out.missing_required.push(name.clone()),
                }
            }
        }
        EnvField::Values(map) => {
            for (name, raw) in map {
                explicit.push(name.clone());
                let v = interpolate(raw, lookup, &mut out.missing_required)
                    .map_err(|e| format!("env {name}: {e}"))?;
                out.values.insert(name.clone(), v);
            }
        }
    }
    if let Some(rel) = &file.env_names_from {
        let path = base_dir.join(rel);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read env_names_from {}: {e}", path.display()))?;
        for name in names_from_schema(&text) {
            if explicit.contains(&name) {
                continue;
            }
            match lookup(&name) {
                Some(v) => {
                    out.values.insert(name, v);
                }
                None => out.missing_optional.push(name),
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<AppFile, String> {
        toml::from_str(s).map_err(|e| e.to_string())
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
        assert!(f.raw_spec().validate().is_ok());
    }

    #[test]
    fn typos_are_errors() {
        assert!(parse("name = \"a\"\nimage = \"i\"\ndomain = \"a.b\"\nprotcted = true").is_err());
        assert!(
            parse("image = \"i\"\ndomain = \"a.b\"").is_err(),
            "name is required"
        );
    }

    fn lookup_from(pairs: &[(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        let m: BTreeMap<&'static str, &'static str> = pairs.iter().copied().collect();
        move |n| m.get(n).map(|v| v.to_string())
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
        let f = parse(
            r#"
name = "db"
image = "postgres:${PG_VERSION:-17}-alpine"
port = 5432
health = "tcp"
protected = true
strategy = "recreate"
volumes = ["data:/var/lib/postgresql/data"]
command = ["postgres", "-c", "wal_level=logical"]
[env]
POSTGRES_PASSWORD = "${DB_PASSWORD}"
POSTGRES_DB = "app"
"#,
        )
        .unwrap();
        let lk = lookup_from(&[("DB_PASSWORD", "s3cret")]);
        let spec = f.spec(&lk).unwrap();
        assert_eq!(spec.image, "postgres:17-alpine");
        assert!(spec.is_internal() && spec.protected);
        assert_eq!(spec.strategy, Strategy::Recreate);
        let env = collect_env(&f, Path::new("."), &lk).unwrap();
        assert_eq!(env.values["POSTGRES_PASSWORD"], "s3cret");
        assert_eq!(env.values["POSTGRES_DB"], "app");
        // without the password set, we are told which variable is missing
        let none = lookup_from(&[]);
        let env = collect_env(&f, Path::new("."), &none).unwrap();
        assert_eq!(env.missing_required, ["DB_PASSWORD"]);
        assert_eq!(
            f.spec(&none).unwrap().image,
            "postgres:17-alpine",
            "defaults need no variable"
        );
    }

    #[test]
    fn domain_auto_is_accepted() {
        let f = parse("name = \"a\"\nimage = \"i\"\ndomain = \"auto\"").unwrap();
        assert!(f.raw_spec().validate().is_ok());
        let spec = f.spec(&|_| None).unwrap();
        assert_eq!(
            spec.domain, "auto",
            "the server resolves it, the client sends it as is"
        );
    }

    #[test]
    fn apps_with_volumes_default_to_recreate() {
        let f = parse("name = \"a\"\nimage = \"i\"\nvolumes = [\"d:/data\"]").unwrap();
        assert_eq!(f.raw_spec().strategy, Strategy::Recreate);
        let g = parse("name = \"a\"\nimage = \"i\"").unwrap();
        assert_eq!(g.raw_spec().strategy, Strategy::BlueGreen);
        let h =
            parse("name = \"a\"\nimage = \"i\"\nvolumes = [\"d:/data\"]\nstrategy = \"bluegreen\"")
                .unwrap();
        assert!(
            h.raw_spec().validate().is_err(),
            "an explicit bluegreen with a volume is refused"
        );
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
        let dir = std::env::temp_dir().join(format!("crabploy-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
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
        let got = collect_env(&f, &dir, &|n| process_env.get(n).map(|v| v.to_string())).unwrap();
        assert_eq!(
            got.values.keys().collect::<Vec<_>>(),
            ["EXPLICIT", "FROM_SCHEMA"],
            "PATH and HOME must not leak"
        );
        assert_eq!(got.missing_required, ["REQUIRED_UNSET"]);
        assert_eq!(got.missing_optional, ["OPTIONAL_UNSET"]);
    }
}
