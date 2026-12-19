//! `server.env` next to `server.toml` (ADR 0039, 0042): the server's secrets: the sign-in
//! providers' client credentials and the optional SMTP settings for email, in the same
//! `KEY=value` form an app's `.env` uses and with Better Auth's names. It is the one place they
//! live: the daemon reads it at start and again whenever the file changes, and
//! `sudo crabployd env set|unset` (or its older name `auth`) only edits this file. So a hand edit
//! and the command never disagree.
//!
//! ```text
//! GOOGLE_CLIENT_ID=1234-abc.apps.googleusercontent.com
//! GOOGLE_CLIENT_SECRET=...
//! GITHUB_CLIENT_ID=Ov23li...
//! GITHUB_CLIENT_SECRET=...
//! SMTP_HOST=smtp.example.com
//! SMTP_PORT=587
//! SMTP_USER=...
//! SMTP_PASSWORD=...
//! SMTP_FROM="Crabploy <crabploy@example.com>"
//! ```
//!
//! The file is owned by the service user and readable by it only (mode 600), like `server.toml`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// The keys the file may hold, in the order the commands write them.
pub const KEYS: &[&str] = &[
    "GOOGLE_CLIENT_ID",
    "GOOGLE_CLIENT_SECRET",
    "GITHUB_CLIENT_ID",
    "GITHUB_CLIENT_SECRET",
    "SMTP_HOST",
    "SMTP_PORT",
    "SMTP_TLS",
    "SMTP_USER",
    "SMTP_PASSWORD",
    "SMTP_FROM",
];

/// The keys that are secrets: never printed, and asked for without echo.
pub fn is_secret(key: &str) -> bool {
    key.ends_with("_SECRET") || key.ends_with("_PASSWORD")
}

/// One provider's OAuth client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    pub id: String,
    pub secret: String,
}

/// What `server.env` turns on: the sign-in providers, and email (ADR 0042).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerEnv {
    pub google: Option<Client>,
    pub github: Option<Client>,
    /// SMTP for account emails and alerts; `None`: no email is sent.
    pub smtp: Option<crate::mail::Smtp>,
}

/// `server.env` for a config file: in the same folder.
pub fn path_for(config_path: &Path) -> PathBuf {
    config_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("server.env")
}

/// One value as written: unquoted, or in double quotes (with `\"` and `\\`), or single quotes. A
/// ` # comment` may follow either.
fn unquote(raw: &str) -> Result<String, String> {
    let v = raw.trim();
    let after = |rest: &str| -> Result<(), String> {
        let rest = rest.trim();
        if rest.is_empty() || rest.starts_with('#') {
            Ok(())
        } else {
            Err("text after the closing quote".into())
        }
    };
    if let Some(inner) = v.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = inner.char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '\\' => match chars.next() {
                    Some((_, n @ ('"' | '\\'))) => out.push(n),
                    Some((_, n)) => {
                        out.push('\\');
                        out.push(n);
                    }
                    None => out.push('\\'),
                },
                '"' => {
                    after(&inner[i + 1..])?;
                    return Ok(out);
                }
                c => out.push(c),
            }
        }
        return Err("a quote is not closed".into());
    }
    if let Some(inner) = v.strip_prefix('\'') {
        let Some(end) = inner.find('\'') else {
            return Err("a quote is not closed".into());
        };
        after(&inner[end + 1..])?;
        return Ok(inner[..end].to_owned());
    }
    // an unquoted value ends at a ` #` comment
    Ok(v.split(" #").next().unwrap_or("").trim_end().to_owned())
}

/// How a value is written back: plain when that reads back the same, else double-quoted.
fn quote(v: &str) -> String {
    let plain = !v.is_empty()
        && !v
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '#' | '\\'));
    if plain {
        v.to_owned()
    } else {
        format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// The key of a `KEY=value` line (an optional `export ` first), or `None` for a blank line or a
/// comment.
fn line_key(line: &str) -> Option<(&str, &str)> {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') {
        return None;
    }
    let t = t.strip_prefix("export ").map(str::trim_start).unwrap_or(t);
    let (k, v) = t.split_once('=')?;
    Some((k.trim(), v))
}

/// The values in the file. Unknown keys and lines that are not `KEY=value` are errors, with
/// the line number: a typo must not quietly turn a provider off.
pub fn parse(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line_key(line) else {
            return Err(format!("line {n}: expected KEY=value"));
        };
        if !KEYS.contains(&k) {
            return Err(format!(
                "line {n}: unknown key {k:?} (known: {})",
                KEYS.join(", ")
            ));
        }
        let v = unquote(v).map_err(|e| format!("line {n}: {k}: {e}"))?;
        if out.insert(k.to_owned(), v).is_some() {
            return Err(format!("line {n}: {k} is set twice"));
        }
    }
    Ok(out)
}

/// What a set of values turns on. A provider with only one of its two values is an error: half a
/// client cannot sign anyone in, and saying so beats a button that fails. The same for email:
/// `SMTP_HOST` without `SMTP_FROM` (and the like) is an error, not a quiet "off".
pub fn settings(values: &BTreeMap<String, String>) -> Result<ServerEnv, String> {
    let client = |name: &str| -> Result<Option<Client>, String> {
        let get = |k: &str| {
            values
                .get(&format!("{name}_{k}"))
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        match (get("CLIENT_ID"), get("CLIENT_SECRET")) {
            (Some(id), Some(secret)) => Ok(Some(Client { id, secret })),
            (None, None) => Ok(None),
            (Some(_), None) => Err(format!(
                "{name}_CLIENT_ID is set without {name}_CLIENT_SECRET"
            )),
            (None, Some(_)) => Err(format!(
                "{name}_CLIENT_SECRET is set without {name}_CLIENT_ID"
            )),
        }
    };
    let smtp = crate::mail::settings(|k| {
        values
            .get(k)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    })?;
    Ok(ServerEnv {
        google: client("GOOGLE")?,
        github: client("GITHUB")?,
        smtp,
    })
}

/// The file's values; no file is no values.
pub fn read_values(path: &Path) -> Result<BTreeMap<String, String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// The providers in the file, checked as at start.
pub fn read(path: &Path) -> Result<ServerEnv, String> {
    settings(&read_values(path)?).map_err(|e| format!("{}: {e}", path.display()))
}

/// The file's text after setting (`Some`) or removing (`None`) keys: lines for other keys and
/// comments stay as they were, a changed key keeps its place, a new one goes at the end.
pub fn edit(text: &str, changes: &BTreeMap<String, Option<String>>) -> String {
    let mut out = String::new();
    let mut done = std::collections::BTreeSet::new();
    for line in text.lines() {
        match line_key(line) {
            Some((k, _)) if changes.contains_key(k) => {
                if let Some(Some(v)) = changes.get(k) {
                    if done.insert(k.to_owned()) {
                        out.push_str(&format!("{k}={}\n", quote(v)));
                    }
                }
            }
            _ => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    for k in KEYS {
        if let Some(Some(v)) = changes.get(*k) {
            if !done.contains(*k) {
                out.push_str(&format!("{k}={}\n", quote(v)));
            }
        }
    }
    out
}

/// The header a new file starts with.
pub const HEADER: &str = "\
# Crabploy server secrets (ADR 0039, 0042). Read by crabployd at start and whenever this file
# changes. Edit by hand, or with `sudo crabployd env set KEY=value` / `env unset KEY`. Mode 600.
";

/// Replace the file with `text`, mode 600, through a temporary file in the same folder (a crash
/// never leaves half a file). Run as root, it gives the file to `owner_of`'s owner (the service
/// user that owns `server.toml`), so the daemon can read it.
pub fn write(path: &Path, text: &str, owner_of: Option<&Path>) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = dir.join(format!(".server.env.{}.tmp", crate::util::random_hex(4)));
    let result = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        f.write_all(text.as_bytes())
            .and_then(|_| f.sync_all())
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        if let Some(owner) = owner_of.and_then(|p| std::fs::metadata(p).ok()) {
            if std::fs::metadata(&tmp).map(|m| m.uid()).ok() != Some(owner.uid()) {
                std::os::unix::fs::chown(&tmp, Some(owner.uid()), Some(owner.gid())).map_err(
                    |e| format!("cannot give {} to the service user: {e}", path.display()),
                )?;
            }
        }
        std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Credentials set with the previous build (`crabployd auth google set`, ADR 0032) were kept in
/// the database. Move them into `server.env` (unless the file already names Google), then
/// forget the database copy. `Ok(false)`: there was nothing to move.
pub fn move_from_store(
    store: &crate::store::Store,
    path: &Path,
    owner_of: Option<&Path>,
) -> Result<bool, String> {
    let Some(old) = store.oidc_get().map_err(|e| e.to_string())? else {
        return Ok(false);
    };
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => HEADER.to_owned(),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let values = parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if !values.contains_key("GOOGLE_CLIENT_ID") && !values.contains_key("GOOGLE_CLIENT_SECRET") {
        let changes = BTreeMap::from([
            ("GOOGLE_CLIENT_ID".to_owned(), Some(old.client_id)),
            ("GOOGLE_CLIENT_SECRET".to_owned(), Some(old.client_secret)),
        ]);
        write(path, &edit(&text, &changes), owner_of)?;
    }
    store.oidc_remove().map_err(|e| e.to_string())?;
    Ok(true)
}

/// The daemon's view of the file: read again when it changed (its time or size), so a hand edit
/// or `auth set` takes effect without a restart. A file that stops being valid keeps the last
/// good providers, and the problem is logged once.
pub struct Live {
    path: Option<PathBuf>,
    seen: Mutex<Seen>,
}

#[derive(Default)]
struct Seen {
    stamp: Option<(SystemTime, u64)>,
    current: Arc<ServerEnv>,
    /// Bumps on every change, so caches built from the credentials know to start again.
    generation: u64,
    complained: Option<String>,
}

impl Live {
    /// `None`: no file (tests that set nothing): no provider.
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            path,
            seen: Mutex::new(Seen::default()),
        }
    }

    /// The path, for messages.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The providers now, and the generation they belong to.
    pub fn current(&self) -> (Arc<ServerEnv>, u64) {
        let Some(path) = &self.path else {
            return (Arc::default(), 0);
        };
        let stamp = std::fs::metadata(path)
            .ok()
            .map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));
        let mut seen = self.seen.lock().expect("server.env lock");
        if seen.generation == 0 || seen.stamp != stamp {
            seen.stamp = stamp;
            match read(path) {
                Ok(s) => {
                    seen.current = Arc::new(s);
                    seen.generation += 1;
                    seen.complained = None;
                }
                Err(e) => {
                    if seen.complained.as_deref() != Some(&e) {
                        eprintln!("crabployd: {e}; keeping the settings read before");
                        seen.complained = Some(e);
                    }
                    if seen.generation == 0 {
                        seen.generation = 1;
                    }
                }
            }
        }
        (seen.current.clone(), seen.generation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn reads_env_style_lines_with_comments_quotes_and_export() {
        let text = "# sign-in\n\nexport GOOGLE_CLIENT_ID=abc.apps.googleusercontent.com\nGOOGLE_CLIENT_SECRET=\"s3 \\\"cret\" \nGITHUB_CLIENT_ID='Ov23li' # the OAuth app\nGITHUB_CLIENT_SECRET=gh # note\n";
        assert_eq!(
            parse(text).unwrap(),
            values(&[
                ("GOOGLE_CLIENT_ID", "abc.apps.googleusercontent.com"),
                ("GOOGLE_CLIENT_SECRET", "s3 \"cret"),
                ("GITHUB_CLIENT_ID", "Ov23li"),
                ("GITHUB_CLIENT_SECRET", "gh"),
            ])
        );
    }

    #[test]
    fn a_typo_a_stray_line_or_half_a_client_is_an_error_naming_it() {
        let e = parse("GOOGLE_CLIENT_ID=a\nGOGLE_CLIENT_SECRET=b\n").unwrap_err();
        assert!(
            e.contains("line 2") && e.contains("GOGLE_CLIENT_SECRET"),
            "{e}"
        );
        assert!(parse("just words\n").unwrap_err().contains("line 1"));
        assert!(parse("GITHUB_CLIENT_ID=a\nGITHUB_CLIENT_ID=b\n")
            .unwrap_err()
            .contains("twice"));
        let e = settings(&values(&[("GITHUB_CLIENT_ID", "a")])).unwrap_err();
        assert!(e.contains("GITHUB_CLIENT_SECRET"), "{e}");
        let e = settings(&values(&[("GOOGLE_CLIENT_SECRET", "s")])).unwrap_err();
        assert!(e.contains("GOOGLE_CLIENT_ID"), "{e}");
        // an empty value counts as not set
        assert_eq!(
            settings(&values(&[
                ("GITHUB_CLIENT_ID", ""),
                ("GITHUB_CLIENT_SECRET", "")
            ]))
            .unwrap(),
            ServerEnv::default()
        );
    }

    #[test]
    fn editing_keeps_comments_and_other_keys_and_reads_back_the_same() {
        let text = "# mine\nGOOGLE_CLIENT_ID=old\nGOOGLE_CLIENT_SECRET=s\n";
        let changes = BTreeMap::from([
            ("GOOGLE_CLIENT_ID".to_owned(), Some("new".to_owned())),
            ("GOOGLE_CLIENT_SECRET".to_owned(), None),
            ("GITHUB_CLIENT_ID".to_owned(), Some("a b#c".to_owned())),
        ]);
        let out = edit(text, &changes);
        assert!(out.starts_with("# mine\nGOOGLE_CLIENT_ID=new\n"), "{out}");
        assert_eq!(
            parse(&out).unwrap(),
            values(&[("GOOGLE_CLIENT_ID", "new"), ("GITHUB_CLIENT_ID", "a b#c")])
        );
    }

    #[test]
    fn google_settings_an_older_build_kept_in_the_database_move_into_the_file_once() {
        use std::os::unix::fs::PermissionsExt;
        let store = crate::store::Store::open_memory().unwrap();
        let old = |id: &str| crate::store::OidcSettings {
            provider: "google".into(),
            issuer: crate::oidc::GOOGLE_ISSUER.into(),
            client_id: id.into(),
            client_secret: format!("secret-of-{id}"),
            updated_at: 1,
        };
        store.oidc_set(&old("id-1")).unwrap();
        let dir = std::env::temp_dir().join(format!("crabploy-env-{}", crate::util::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("server.env");
        std::fs::write(
            &path,
            "# mine\nGITHUB_CLIENT_ID=gh\nGITHUB_CLIENT_SECRET=ghs\n",
        )
        .unwrap();

        assert!(move_from_store(&store, &path, None).unwrap());
        let on = read(&path).unwrap();
        assert_eq!(
            on.google,
            Some(Client {
                id: "id-1".into(),
                secret: "secret-of-id-1".into()
            })
        );
        assert_eq!(
            on.github.map(|c| c.id).as_deref(),
            Some("gh"),
            "the rest of the file stays"
        );
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("# mine\n"));
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(
            store.oidc_get().unwrap().is_none(),
            "the database copy is gone"
        );
        assert!(
            !move_from_store(&store, &path, None).unwrap(),
            "nothing left to move"
        );

        // a file that already names Google wins; the database copy is dropped all the same
        store.oidc_set(&old("id-2")).unwrap();
        assert!(move_from_store(&store, &path, None).unwrap());
        assert_eq!(
            read(&path).unwrap().google.map(|c| c.id).as_deref(),
            Some("id-1")
        );
        assert!(store.oidc_get().unwrap().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_daemon_sees_a_change_to_the_file_and_keeps_the_last_good_one_on_a_bad_edit() {
        let dir = std::env::temp_dir().join(format!("crabploy-env-{}", crate::util::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("server.env");
        let live = Live::new(Some(path.clone()));
        assert_eq!(
            *live.current().0,
            ServerEnv::default(),
            "no file: nothing on"
        );
        write(&path, "GITHUB_CLIENT_ID=a\nGITHUB_CLIENT_SECRET=b\n", None).unwrap();
        let (on, g1) = live.current();
        assert_eq!(on.github.as_ref().map(|c| c.id.as_str()), Some("a"));
        // a half-finished hand edit: the last good settings stay
        std::fs::write(
            &path,
            "GITHUB_CLIENT_ID=a\nGITHUB_CLIENT_SECRET=b\nGOOGLE_CLIENT_ID=x\n",
        )
        .unwrap();
        let (still, _) = live.current();
        assert_eq!(still.github.as_ref().map(|c| c.secret.as_str()), Some("b"));
        assert!(still.google.is_none());
        std::fs::write(&path, "GITHUB_CLIENT_ID=a2\nGITHUB_CLIENT_SECRET=b2\n").unwrap();
        let (now, g2) = live.current();
        assert_eq!(now.github.as_ref().map(|c| c.id.as_str()), Some("a2"));
        assert!(g2 > g1, "a change starts a new generation");
        use std::os::unix::fs::PermissionsExt;
        write(&path, "", None).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
