//! Server envs (ADR 0029): variables kept on the Crabploy server, per app (or per service of a
//! multi-service app), each with a scope. Shared wire types and the small rules both sides use.

use serde::{Deserialize, Serialize};

use crate::AppSpec;

/// When a variable is read.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum EnvScope {
    /// Injected when the container starts. Changing it needs a restart, not a rebuild.
    #[default]
    Runtime,
    /// Passed as a build argument when the server builds the image, so it ends up inside the
    /// image. Changing it needs a new build.
    Build,
}

impl EnvScope {
    pub fn as_str(self) -> &'static str {
        match self {
            EnvScope::Runtime => "runtime",
            EnvScope::Build => "build",
        }
    }
    pub fn parse(s: &str) -> Option<EnvScope> {
        match s {
            "runtime" => Some(EnvScope::Runtime),
            "build" | "static" => Some(EnvScope::Build),
            _ => None,
        }
    }
}

/// Which deployments a variable applies to. There are two environments, as on Vercel:
/// **production** (the app itself) and **preview** (its preview deployments). A variable is for one
/// of them or for `all`. A name can exist once per target; for a deploy, the value for its own
/// target wins over the one for `all`.
#[derive(
    Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash,
)]
#[serde(rename_all = "lowercase")]
pub enum EnvTarget {
    Production,
    Preview,
    #[default]
    All,
}

impl EnvTarget {
    pub const EACH: [EnvTarget; 2] = [EnvTarget::Production, EnvTarget::Preview];

    pub fn as_str(self) -> &'static str {
        match self {
            EnvTarget::Production => "production",
            EnvTarget::Preview => "preview",
            EnvTarget::All => "all",
        }
    }

    /// Short word for tables: `prod`, `preview` or `both`.
    pub fn short(self) -> &'static str {
        match self {
            EnvTarget::Production => "prod",
            EnvTarget::Preview => "preview",
            EnvTarget::All => "both",
        }
    }

    /// For a sentence: `production`, `previews` or `production and previews`.
    pub fn in_words(self) -> &'static str {
        match self {
            EnvTarget::Production => "production",
            EnvTarget::Preview => "previews",
            EnvTarget::All => "production and previews",
        }
    }

    /// `production` (or `prod`), `preview`, `all` (or `both`).
    pub fn parse(s: &str) -> Option<EnvTarget> {
        match s {
            "production" | "prod" => Some(EnvTarget::Production),
            "preview" => Some(EnvTarget::Preview),
            "all" | "both" => Some(EnvTarget::All),
            _ => None,
        }
    }

    /// Does a variable with this target apply to a deploy for `deploy` (`Production` or `Preview`)?
    pub fn applies_to(self, deploy: EnvTarget) -> bool {
        self == EnvTarget::All || self == deploy
    }

    /// The target a deploy of this app definition belongs to: a preview deployment, or production.
    pub fn of_spec(spec: &AppSpec) -> EnvTarget {
        if spec.preview.is_empty() {
            EnvTarget::Production
        } else {
            EnvTarget::Preview
        }
    }

    /// Several `--target` words as one target: both production and preview is `all`.
    pub fn union(words: &[EnvTarget]) -> EnvTarget {
        let prod = words
            .iter()
            .any(|t| matches!(t, EnvTarget::Production | EnvTarget::All));
        let prev = words
            .iter()
            .any(|t| matches!(t, EnvTarget::Preview | EnvTarget::All));
        match (prod, prev) {
            (true, false) => EnvTarget::Production,
            (false, true) => EnvTarget::Preview,
            _ => EnvTarget::All,
        }
    }
}

/// Most variables one app may have, the longest value, and the most all values may add up to.
pub const MAX_ENV_KEYS: usize = 500;
pub const MAX_ENV_VALUE_BYTES: usize = 64 * 1024;
pub const MAX_ENV_TOTAL_BYTES: usize = 512 * 1024;

/// A variable name: letters, digits and `_`, not starting with a digit.
pub fn validate_env_key(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let ok = matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && name.len() <= 128;
    if ok {
        Ok(())
    } else {
        Err(format!(
            "variable name {name:?}: use letters, digits and _, not starting with a digit (at most 128)"
        ))
    }
}

/// The scope a name gets when none is given: frameworks inline `NEXT_PUBLIC_*`, `VITE_*` and
/// `PUBLIC_*` into the client code at build time, so those are `build`.
pub fn default_scope(name: &str) -> EnvScope {
    if ["NEXT_PUBLIC_", "VITE_", "PUBLIC_"]
        .iter()
        .any(|p| name.starts_with(p))
    {
        EnvScope::Build
    } else {
        EnvScope::Runtime
    }
}

/// Does the name look like it holds a secret? Only a guess, used to warn, never to refuse.
pub fn looks_secret(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    ["SECRET", "TOKEN", "PASSWORD", "PASSWD", "KEY"]
        .iter()
        .any(|w| up.contains(w))
}

/// The warning for a secret-looking name in the build scope.
pub fn build_secret_warning(name: &str) -> String {
    format!(
        "{name} is in the build scope, so its value is written into the image: anyone who can pull or inspect the image can read it. Keep secrets in the runtime scope."
    )
}

/// The app whose server envs an app inherits. A preview deployment uses the envs of the app it
/// is a copy of; anything else uses its own. The preview label is in the preview's names
/// (`myapp--pr-4`, or the group `myapp--pr-4` with the service `web`).
pub fn env_source_name(spec: &AppSpec) -> String {
    if !spec.id.is_empty() {
        return crate::app_row_id(&spec.id, &spec.service, "");
    }
    env_display_name(spec)
}

/// The display name of the app whose server envs a spec uses, derived from names alone (what
/// older stores keyed envs by). A preview uses the production service it copies.
pub fn env_display_name(spec: &AppSpec) -> String {
    if spec.preview.is_empty() {
        return spec.name.clone();
    }
    let tag = format!("--{}", spec.preview);
    if spec.group.is_empty() {
        spec.name
            .strip_suffix(&tag)
            .unwrap_or(&spec.name)
            .to_owned()
    } else {
        let base_group = spec
            .group
            .strip_suffix(&tag)
            .unwrap_or(&spec.group)
            .to_owned();
        crate::service_app_name(&base_group, &spec.service)
    }
}

/// One variable to add or change.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvSet {
    pub key: String,
    pub value: String,
    /// Absent means the scope the name defaults to (or keeps, if it exists already for this target).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<EnvScope>,
    /// Which deployments it is for. Absent means `all`.
    #[serde(default, skip_serializing_if = "is_all")]
    pub target: EnvTarget,
}

fn is_all(t: &EnvTarget) -> bool {
    *t == EnvTarget::All
}

/// One variable to remove. `target` is the row to remove; absent means "the only row of that
/// name", and is an error when the name exists for several targets.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvRemove {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<EnvTarget>,
}

/// One variable to rename or to move to another target. Its value stays as it is and never leaves
/// the server; so do its scope and target unless `scope` or `to_target` is given. Refused when `to`
/// already exists for the target it ends up on. `to` may be the same name, to change only the rest.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvRename {
    pub key: String,
    pub to: String,
    /// The row to rename; absent means "the only row of that name", like [`EnvRemove`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<EnvTarget>,
    /// The target it is for from now on. A value for `all` may stand next to one for `production`
    /// or `preview` (which wins there), so only the very same target is a clash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_target: Option<EnvTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<EnvScope>,
}

/// `PUT /v1/apps/{app}/envs`: change several variables in one step, all or nothing. Renames come
/// first, so a `set` in the same request can give the new name a new value.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvChanges {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rename: Vec<EnvRename>,
    #[serde(default)]
    pub set: Vec<EnvSet>,
    #[serde(default)]
    pub remove: Vec<EnvRemove>,
}

/// What is known about one variable. `value` is present only when it was asked for and the role
/// may read it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvInfo {
    pub key: String,
    pub scope: EnvScope,
    pub target: EnvTarget,
    pub updated_by: String,
    /// RFC 3339.
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

/// `GET /v1/apps/{app}/envs`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvListResponse {
    pub ok: bool,
    pub app: String,
    pub envs: Vec<EnvInfo>,
    /// `restart`, `rebuild` or empty: what the running production version needs to pick up the
    /// changes.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub needs: String,
    /// The preview deployments of this app that are behind, with what each needs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previews: Vec<PreviewNeeds>,
    /// Names the app's `.env.schema` marks as required that have no value for a target: the
    /// newest deploy did not send one and there is no server env for it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<MissingEnv>,
}

/// A required name with no value, from declared data only: the `.env.schema` the newest deploy
/// was made with (`AppSpec::required_env`), never a guess from logs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MissingEnv {
    pub key: String,
    /// `production` or `preview`.
    pub target: EnvTarget,
    /// For `preview`: the preview deployments (`pr-4`) that run without it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previews: Vec<String>,
}

/// A preview deployment whose server envs changed since it started.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PreviewNeeds {
    /// The preview's app name (`myapp--pr-4`).
    pub name: String,
    /// Its label (`pr-4`).
    pub preview: String,
    /// `restart` or `rebuild`.
    pub needs: String,
}

/// The answer to a change.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvChangeResponse {
    pub ok: bool,
    pub app: String,
    pub set: Vec<String>,
    pub removed: Vec<String>,
    /// `OLD to NEW`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub renamed: Vec<String>,
    /// `KEY from production to all`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moved: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub needs: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previews: Vec<PreviewNeeds>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// `GET /v1/apps/{app}/envs/{key}` (a role that may read values).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvValue {
    pub ok: bool,
    pub key: String,
    pub scope: EnvScope,
    pub target: EnvTarget,
    pub value: String,
}

/// Show a value without giving it away: the length and the first characters of a long one are
/// not shown either.
pub fn masked(value: &str) -> String {
    if value.is_empty() {
        "(empty)".into()
    } else {
        format!("******** ({} chars)", value.chars().count())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(json: &str) -> AppSpec {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn names_scopes_and_secret_guesses() {
        for ok in ["DATABASE_URL", "_x", "A1"] {
            assert!(validate_env_key(ok).is_ok(), "{ok}");
        }
        for bad in ["", "1A", "A-B", "A B", "A=B"] {
            assert!(validate_env_key(bad).is_err(), "{bad}");
        }
        assert_eq!(default_scope("NEXT_PUBLIC_API"), EnvScope::Build);
        assert_eq!(default_scope("VITE_X"), EnvScope::Build);
        assert_eq!(default_scope("PUBLIC_URL"), EnvScope::Build);
        assert_eq!(default_scope("DATABASE_URL"), EnvScope::Runtime);
        assert_eq!(default_scope("MY_PUBLIC_THING"), EnvScope::Runtime);
        for s in [
            "API_KEY",
            "stripe_secret",
            "GH_TOKEN",
            "DB_PASSWORD",
            "KEYCLOAK_URL",
        ] {
            assert!(looks_secret(s), "{s}");
        }
        for s in ["PORT", "NEXT_PUBLIC_SITE_NAME", "NODE_ENV"] {
            assert!(!looks_secret(s), "{s}");
        }
        assert_eq!(EnvScope::parse("static"), Some(EnvScope::Build));
        assert_eq!(EnvScope::parse("nope"), None);
    }

    #[test]
    fn targets_parse_union_and_apply() {
        assert_eq!(EnvTarget::parse("prod"), Some(EnvTarget::Production));
        assert_eq!(EnvTarget::parse("both"), Some(EnvTarget::All));
        assert_eq!(EnvTarget::parse("staging"), None);
        use EnvTarget::*;
        assert_eq!(EnvTarget::union(&[Production]), Production);
        assert_eq!(EnvTarget::union(&[Preview]), Preview);
        assert_eq!(EnvTarget::union(&[Production, Preview]), All);
        assert_eq!(EnvTarget::union(&[All, Preview]), All);
        assert_eq!(EnvTarget::union(&[]), All);
        assert!(All.applies_to(Production) && All.applies_to(Preview));
        assert!(Production.applies_to(Production) && !Production.applies_to(Preview));
        assert!(Preview.applies_to(Preview) && !Preview.applies_to(Production));
        let plain = spec(r#"{"name":"shop","image":"x"}"#);
        let preview = spec(r#"{"name":"shop--pr-4","image":"x","preview":"pr-4"}"#);
        assert_eq!(EnvTarget::of_spec(&plain), Production);
        assert_eq!(EnvTarget::of_spec(&preview), Preview);
        // a set with no target is for all, and says so only when it is not
        let s: EnvSet = serde_json::from_str(r#"{"key":"A","value":"1"}"#).unwrap();
        assert_eq!(s.target, All);
        assert!(!serde_json::to_string(&s).unwrap().contains("target"));
    }

    #[test]
    fn a_preview_inherits_the_envs_of_the_app_it_copies() {
        let plain = spec(r#"{"name":"shop","image":"x"}"#);
        assert_eq!(env_source_name(&plain), "shop");
        let preview = spec(r#"{"name":"shop--pr-4","image":"x","preview":"pr-4"}"#);
        assert_eq!(env_source_name(&preview), "shop");
        let svc = spec(
            r#"{"name":"shop--pr-4-web","image":"x","preview":"pr-4","group":"shop--pr-4","service":"web"}"#,
        );
        assert_eq!(
            env_source_name(&svc),
            crate::service_app_name("shop", "web")
        );
        let real_svc = spec(r#"{"name":"shop-web","image":"x","group":"shop","service":"web"}"#);
        assert_eq!(env_source_name(&real_svc), "shop-web");
    }

    #[test]
    fn masking_shows_neither_the_value_nor_its_start() {
        let m = masked("hunter2-secret");
        assert!(!m.contains("hunter") && m.contains("14"), "{m}");
        assert_eq!(masked(""), "(empty)");
    }
}
