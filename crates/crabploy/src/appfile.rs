//! `crabploy.toml`: the app definition that lives in the app's repo (spec 1.1), and the env
//! forwarding of `crabploy deploy` (spec 1.4).

use std::collections::BTreeMap;
use std::path::Path;

use crabploy_types::AppSpec;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AppFile {
    pub name: String,
    pub image: String,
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
    /// Environment variable names to send, with values taken from the environment.
    #[serde(default)]
    pub env: Vec<String>,
    /// A file (usually `.env.schema`) to read more names from.
    #[serde(default)]
    pub env_names_from: Option<String>,
}

impl AppFile {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "{} not found. Create it with at least: name, image, domain.",
                    path.display()
                )
            } else {
                format!("cannot read {}: {e}", path.display())
            }
        })?;
        let file: AppFile =
            toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        file.spec()
            .validate()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(file)
    }

    pub fn spec(&self) -> AppSpec {
        AppSpec {
            name: self.name.clone(),
            image: self.image.clone(),
            domain: self.domain.clone(),
            port: self.port,
            health: self.health.clone(),
            protected: self.protected,
        }
    }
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
    /// Explicit `env` names that are not set: an error.
    pub missing_required: Vec<String>,
    /// Names that only the schema file listed and are not set: skipped with a note.
    pub missing_optional: Vec<String>,
}

/// Pick the values to send: the names from `env` (must be set) and from the schema file (skipped
/// when unset). `lookup` is the process environment, injected so tests do not touch it.
pub fn collect_env(
    file: &AppFile,
    base_dir: &Path,
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<EnvCollected, String> {
    let mut out = EnvCollected {
        values: BTreeMap::new(),
        missing_required: vec![],
        missing_optional: vec![],
    };
    for name in &file.env {
        match lookup(name) {
            Some(v) => {
                out.values.insert(name.clone(), v);
            }
            None => out.missing_required.push(name.clone()),
        }
    }
    if let Some(rel) = &file.env_names_from {
        let path = base_dir.join(rel);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read env_names_from {}: {e}", path.display()))?;
        for name in names_from_schema(&text) {
            if out.values.contains_key(&name) || file.env.contains(&name) {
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
        assert!(f.spec().validate().is_ok());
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
        let got = collect_env(&f, &dir, |n| process_env.get(n).map(|v| v.to_string())).unwrap();
        assert_eq!(
            got.values.keys().collect::<Vec<_>>(),
            ["EXPLICIT", "FROM_SCHEMA"],
            "PATH and HOME must not leak"
        );
        assert_eq!(got.missing_required, ["REQUIRED_UNSET"]);
        assert_eq!(got.missing_optional, ["OPTIONAL_UNSET"]);
    }
}
